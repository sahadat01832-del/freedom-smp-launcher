//! In-process AI NPC manager for `pumpkin-voice-relay`.
//!
//! Architecture (0% idle CPU when AI is OFF, zero TPS impact on `pumpkin-server`):
//! - Dedicated lightweight thread with a `current_thread` Tokio runtime.
//! - Hot-reloads `data/ai_agents.json` (or legacy `npc_ai.json`) every ~3s.
//! - Layer 1: Gemini Live audio (lazy WS session, only while nearby players speak)
//!   + Live function-calling actions.
//! - Layer 2: text/thinking providers (Gemini / OpenAI / OpenAI-compatible) with
//!   multi-key + multi-provider failover, optional web search cache and blueprint
//!   planning, triggered by ON_CHAT / ON_HURT / build requests.
//! - Layer 3: local Rust motor in `pumpkin-server` (`npc_hook.rs`), driven by
//!   compact UDP commands from this manager.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use pumpkin_voice_core::codec::AdpcmState;
use pumpkin_voice_core::protocol::encode_audio_down;
use pumpkin_voice_core::spatial::{compute_spatial, PlayerPos};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::npc_audio::{PlaybackQueue, VadDetector};
use crate::npc_config::{
    ConfigWatcher, NpcAiConfig, NpcEntry, ProviderConfig, disable_config_file, mask_key_slot,
    now_epoch, sibling_path, write_status_atomic,
};
use crate::npc_gemini::{SessionCmd, SessionEvent, probe_live_connect, spawn_gemini_session};
use crate::npc_text::{BrainReply, brain_reply, grounded_web_search, plan_blueprint};

const INBOUND_CHANNEL_CAP: usize = 96;
const FRAME_INTERVAL_MS: u64 = 20;
const RELOAD_POLL_SECS: u64 = 3;
const PREBUFFER_MAX_SAMPLES: usize = 16_000 * 3; // 3.0s cold-wake speech buffer
const ERROR_BACKOFF: Duration = Duration::from_secs(5);
const KEY_COOLDOWN_SECS: u64 = 30 * 60; // 30m per-key cooldown on 1008/401/403/billing
const RATE_LIMIT_COOLDOWN_SECS: u64 = 60; // short backoff on 429/quota/1011
const KEY_ERROR_LATENCY_PENALTY_MS: f64 = 5000.0; // demote flaky keys behind healthy ones
const SPEAKER_HOLD_MS: u64 = 350; // brief turn hold so other players are heard cleanly right away
const PORTAL_RETURN_GREET_COOLDOWN: Duration = Duration::from_secs(60);
const HURT_COALESCE_WINDOW: Duration = Duration::from_millis(0);
const LOOK_AT_MIN_INTERVAL: Duration = Duration::from_millis(500);
const ANIMATE_MIN_INTERVAL: Duration = Duration::from_millis(700);
const PUMP_HOOK_CHANNEL_CAP: usize = 64;

#[derive(Clone, Debug)]
pub struct ListenerSnapshot {
    pub room: String,
    pub addr: SocketAddr,
    pub pos: PlayerPos,
    pub has_pos: bool,
}

#[derive(Clone, Debug)]
struct NpcSpatialTarget {
    id: String,
    room: String,
    pos: PlayerPos,
    radius_sq: f32,
}

#[derive(Debug)]
struct InboundAudio {
    npc_id: String,
    speaker_name: String,
    speaker_pos: PlayerPos,
    audio: Vec<u8>,
    is_opus: bool,
}

struct ReactionMsg {
    npc_id: String,
    result: Result<(BrainReply, String), String>,
}

/// Non-blocking handle held by the synchronous PV01 UDP relay loop.
#[derive(Clone)]
pub struct NpcAiHandle {
    any_enabled: Arc<AtomicBool>,
    targets: Arc<RwLock<Vec<NpcSpatialTarget>>>,
    listeners: Arc<RwLock<Vec<ListenerSnapshot>>>,
    inbound_tx: mpsc::Sender<InboundAudio>,
}

impl NpcAiHandle {
    pub fn disabled() -> Self {
        let (tx, _rx) = mpsc::channel(1);
        Self {
            any_enabled: Arc::new(AtomicBool::new(false)),
            targets: Arc::new(RwLock::new(Vec::new())),
            listeners: Arc::new(RwLock::new(Vec::new())),
            inbound_tx: tx,
        }
    }

    pub fn spawn(config_path: PathBuf, udp_socket: UdpSocket) -> Self {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();

        let any_enabled = Arc::new(AtomicBool::new(false));
        let targets = Arc::new(RwLock::new(Vec::new()));
        let listeners = Arc::new(RwLock::new(Vec::new()));
        let (inbound_tx, inbound_rx) = mpsc::channel(INBOUND_CHANNEL_CAP);

        let worker_enabled = Arc::clone(&any_enabled);
        let worker_targets = Arc::clone(&targets);
        let worker_listeners = Arc::clone(&listeners);

        let spawn_res = thread::Builder::new()
            .name("pv-npc-ai".to_string())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        eprintln!("[NPC_AI] ERROR failed to start async runtime: {e}");
                        return;
                    }
                };
                rt.block_on(run_npc_manager(
                    config_path,
                    udp_socket,
                    worker_enabled,
                    worker_targets,
                    worker_listeners,
                    inbound_rx,
                ));
            });

        if let Err(e) = spawn_res {
            eprintln!("[NPC_AI] ERROR failed to spawn worker thread: {e}");
        }

        Self {
            any_enabled,
            targets,
            listeners,
            inbound_tx,
        }
    }

    pub fn update_listeners(&self, snapshot: Vec<ListenerSnapshot>) {
        if let Ok(mut guard) = self.listeners.write() {
            *guard = snapshot;
        }
    }

    pub fn try_feed_audio(
        &self,
        speaker_name: &str,
        room: &str,
        speaker_pos: PlayerPos,
        audio: &[u8],
        is_opus: bool,
    ) {
        if !self.any_enabled.load(Ordering::Relaxed) || audio.is_empty() {
            return;
        }
        let target_id = {
            let Ok(guard) = self.targets.read() else {
                return;
            };
            let mut best: Option<(f32, &str)> = None;
            for t in guard.iter() {
                if t.room != room || t.pos.dim != speaker_pos.dim {
                    continue;
                }
                let dx = speaker_pos.x - t.pos.x;
                let dy = speaker_pos.y - t.pos.y;
                let dz = speaker_pos.z - t.pos.z;
                let dsq = dx * dx + dy * dy + dz * dz;
                if dsq <= t.radius_sq && best.map(|(b, _)| dsq < b).unwrap_or(true) {
                    best = Some((dsq, t.id.as_str()));
                }
            }
            best.map(|(_, id)| id.to_string())
        };
        if let Some(npc_id) = target_id {
            let _ = self.inbound_tx.try_send(InboundAudio {
                npc_id,
                speaker_name: speaker_name.to_string(),
                speaker_pos,
                audio: audio.to_vec(),
                is_opus,
            });
        }
    }
}

/// Shared snapshot read by the dedicated 20 ms drift-corrected audio pump thread.
/// Keeps the audio pump lock-light and free of disk I/O or async hook awaits.
struct AudioPumpAgent {
    name: String,
    tag: String,
    room: String,
    pos: PlayerPos,
    range: pumpkin_voice_core::spatial::VoiceRange,
    hook_enabled: bool,
    playback: Arc<Mutex<PlaybackQueue>>,
    last_anim_hook: Option<Instant>,
}

/// Fix A: Gemini Live closes quiet sockets after ~55-60s with
/// `1008: Session closed due to client inactivity`. That is a clean idle
/// sleep, NOT a dead key — never cooldown it. Auth/billing-flavoured closes
/// that merely share the 1008 code still cooldown via the fallthrough below.
pub(crate) fn is_inactivity_close(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    let auth_flavoured = r.contains("billing")
        || r.contains("auth")
        || r.contains("credential")
        || r.contains("free tier")
        || r.contains("permission")
        || r.contains("api key");
    (r.contains("inactivity") || r.contains("idle") || r.contains("session closed"))
        && !auth_flavoured
}

pub(crate) fn is_rate_limit_error(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    r.contains("429")
        || r.contains("resource_exhausted")
        || r.contains("resource exhausted")
        || r.contains("quota")
}

pub(crate) fn is_key_cooldown_error(reason: &str) -> bool {
    if is_inactivity_close(reason) {
        return false;
    }
    let r = reason.to_ascii_lowercase();
    r.contains("1008")
        || r.contains("billing")
        || r.contains("http 401")
        || r.contains("http 403")
        || r.contains("401 unauthorized")
        || r.contains("403 forbidden")
        || r.contains("permission")
        || r.contains("api key not valid")
        || r.contains("key invalid")
}

fn key_cooldown_id(vendor: &str, key: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in vendor.bytes().chain(std::iter::once(b':')).chain(key.bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[derive(Default)]
pub(crate) struct KeyHealth {
    cooldowns: HashMap<String, Instant>,
    /// Rolling EMA of connect/response latency per (vendor, key) slot.
    /// Raw keys are never stored — only the FNV slot id (same as cooldowns).
    latency_ema_ms: HashMap<String, f64>,
}

impl KeyHealth {
    pub(crate) fn mark_cooldown(&mut self, vendor: &str, key: &str, duration: Duration) {
        self.cooldowns
            .insert(key_cooldown_id(vendor, key), Instant::now() + duration);
    }

    pub(crate) fn is_cooling_down(&self, vendor: &str, key: &str, now: Instant) -> bool {
        self.cooldowns
            .get(&key_cooldown_id(vendor, key))
            .map(|until| now < *until)
            .unwrap_or(false)
    }

    pub(crate) fn prune(&mut self, now: Instant) {
        self.cooldowns.retain(|_, until| now < *until);
    }

    pub(crate) fn cooling_count(&self, now: Instant) -> usize {
        self.cooldowns.values().filter(|until| now < **until).count()
    }

    pub(crate) fn record_latency(&mut self, vendor: &str, key: &str, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        let id = key_cooldown_id(vendor, key);
        let entry = self.latency_ema_ms.entry(id).or_insert(ms);
        *entry = *entry * 0.7 + ms * 0.3;
    }

    pub(crate) fn latency_ms(&self, vendor: &str, key: &str) -> Option<f64> {
        self.latency_ema_ms.get(&key_cooldown_id(vendor, key)).copied()
    }
}

fn cooling_count_of(health: &Arc<Mutex<KeyHealth>>) -> usize {
    health
        .lock()
        .map(|g| g.cooling_count(Instant::now()))
        .unwrap_or(0)
}

fn hurt_ready_to_flush(first_seen: Instant, now: Instant) -> bool {
    now.duration_since(first_seen) >= HURT_COALESCE_WINDOW
}

fn pick_healthy_live_slot(
    slots: &[(ProviderConfig, String)],
    start_slot: usize,
    health: &KeyHealth,
    now: Instant,
) -> Option<(usize, ProviderConfig, String)> {
    if slots.is_empty() {
        return None;
    }
    // Objective 1: among healthy slots pick the lowest EMA latency (ping).
    // Unknown-latency slots rank last; ties keep round-robin offset order so
    // a cold start (no samples yet) still rotates from `start_slot`.
    let mut best: Option<(usize, ProviderConfig, String, f64)> = None;
    for offset in 0..slots.len() {
        let idx = (start_slot + offset) % slots.len();
        let (p, k) = &slots[idx];
        if health.is_cooling_down(p.effective_vendor(), k, now) {
            continue;
        }
        let latency = health
            .latency_ms(p.effective_vendor(), k)
            .unwrap_or(f64::INFINITY);
        let better = match &best {
            None => true,
            Some((_, _, _, best_latency)) => latency < *best_latency,
        };
        if better {
            best = Some((idx, p.clone(), k.clone(), latency));
        }
    }
    best.map(|(idx, p, k, _)| (idx, p, k))
}

fn spawn_audio_pump_thread(
    udp_socket: UdpSocket,
    listeners: Arc<RwLock<Vec<ListenerSnapshot>>>,
    pump_agents: Arc<RwLock<Vec<AudioPumpAgent>>>,
    hook_tx: mpsc::Sender<Value>,
) {
    let _ = thread::Builder::new()
        .name("pv-npc-pump".to_string())
        .spawn(move || {
            let interval = Duration::from_millis(FRAME_INTERVAL_MS);
            let mut next_deadline = Instant::now() + interval;
            let mut send_buf = Vec::with_capacity(512);
            loop {
                let now = Instant::now();
                if now < next_deadline {
                    thread::sleep(next_deadline - now);
                } else if now.duration_since(next_deadline) > interval * 3 {
                    // Reset only after severe scheduler stall to avoid burst catch-up.
                    next_deadline = now;
                }
                next_deadline += interval;

                let Ok(mut agents) = pump_agents.write() else {
                    continue;
                };
                if agents.is_empty() {
                    continue;
                }
                for ag in agents.iter_mut() {
                    let next_frame = match ag.playback.lock() {
                        Ok(mut q) => q.pop_frame(),
                        Err(_) => None,
                    };
                    let Some((seq, adpcm)) = next_frame else {
                        continue;
                    };
                    if let Ok(guard) = listeners.read() {
                        for l in guard.iter() {
                            if l.room != ag.room || !l.has_pos {
                                continue;
                            }
                            let (gain, pan, dist) = compute_spatial(ag.pos, l.pos, ag.range);
                            if gain <= 0.005 {
                                continue;
                            }
                            encode_audio_down(&mut send_buf, seq, gain, pan, dist, 0, &ag.name, &adpcm);
                            let _ = udp_socket.send_to(&send_buf, l.addr);
                        }
                    }
                    if ag.hook_enabled {
                        let allow = ag
                            .last_anim_hook
                            .map(|t| t.elapsed() >= ANIMATE_MIN_INTERVAL)
                            .unwrap_or(true);
                        if allow {
                            ag.last_anim_hook = Some(Instant::now());
                            let _ = hook_tx.try_send(build_swing_hand_hook_payload(&ag.tag));
                        }
                    }
                }
            }
        });
}

struct NpcRuntime {
    cfg: NpcEntry,
    current_pos: PlayerPos,
    /// Per-player VAD detectors so one silent player's frames NEVER cut off
    /// another speaking player or emit premature `AudioStreamEnd`.
    per_player_vad: HashMap<String, (VadDetector, Instant)>,
    /// Currently active voice speaker (name, last active voice frame time).
    active_voice_speaker: Option<(String, Instant)>,
    /// Last speaker announced to the open Gemini Live session.
    announced_voice_speaker: Option<String>,
    /// Per-player cooldown for returning `ON_PORTAL_ARRIVE` greetings so respawns
    /// don't flood or interrupt active voice conversations.
    last_portal_greet: HashMap<String, Instant>,
    playback: Arc<Mutex<PlaybackQueue>>,
    cmd_tx: Option<mpsc::Sender<SessionCmd>>,
    session_ready: bool,
    prebuffer: VecDeque<i16>,
    last_activity: Instant,
    last_look_hook: Option<Instant>,
    backoff_until: Option<Instant>,
    decode_buf: Vec<i16>,
    #[cfg(feature = "opus")]
    opus_dec: Option<pumpkin_voice_core::codec::opus::OpusVoiceDecoder>,
    live_slot: usize,
    active_key: Option<(String, String)>,
    active_provider: Option<String>,
    connect_started: Option<Instant>,
    /// ON_HURT coalescing: (latest description, first-hit time, hit count).
    pending_hurt: Option<(String, Instant, u32)>,
    /// Fix D: accumulated `outputTranscription` for the current spoken turn.
    transcript_buf: String,
    /// Queued Live turn (e.g. portal welcome) flushed as soon as `SessionEvent::Ready` arrives.
    pending_live_turn: Option<String>,
    /// Most recent player who spoke/chatted/interacted (auto-fills `follow`/`attack`/`look_at`).
    last_speaker: Option<(String, Instant)>,
    /// True after forwarding live mic audio; falling edge emits `AudioStreamEnd`.
    had_live_voice_tx: bool,
    /// Timestamp of the end of the latest user turn, for real `first_audio` latency logging.
    last_turn_end_at: Option<Instant>,
    /// Throttles non-essential `ON_HAND_CONTACT` turns so melee swings don't block voice replies.
    last_contact_turn: Option<Instant>,
    /// Prevents rapid back-to-back melee hits from piling up `ON_HURT` Live turns (first hit stays instant).
    last_hurt_dispatch: Option<Instant>,
}

impl NpcRuntime {
    fn new(cfg: NpcEntry) -> Self {
        let current_pos = cfg.position.to_player_pos();
        Self {
            cfg,
            current_pos,
            per_player_vad: HashMap::new(),
            active_voice_speaker: None,
            announced_voice_speaker: None,
            last_portal_greet: HashMap::new(),
            playback: Arc::new(Mutex::new(PlaybackQueue::new())),
            cmd_tx: None,
            session_ready: false,
            prebuffer: VecDeque::with_capacity(PREBUFFER_MAX_SAMPLES),
            last_activity: Instant::now(),
            last_look_hook: None,
            backoff_until: None,
            decode_buf: Vec::with_capacity(320),
            #[cfg(feature = "opus")]
            opus_dec: pumpkin_voice_core::codec::opus::OpusVoiceDecoder::new(16_000).ok(),
            live_slot: 0,
            active_key: None,
            active_provider: None,
            connect_started: None,
            pending_hurt: None,
            transcript_buf: String::new(),
            pending_live_turn: None,
            last_speaker: None,
            had_live_voice_tx: false,
            last_turn_end_at: None,
            last_contact_turn: None,
            last_hurt_dispatch: None,
        }
    }

    fn note_speaker(&mut self, name: &str, now: Instant, force: bool) {
        let clean = name.trim();
        if clean.is_empty() {
            return;
        }
        let lock_expired = self
            .last_speaker
            .as_ref()
            .map(|(prev, ts)| {
                prev.eq_ignore_ascii_case(clean)
                    || now.duration_since(*ts) >= Duration::from_millis(SPEAKER_HOLD_MS)
            })
            .unwrap_or(true);
        if force || lock_expired {
            self.last_speaker = Some((clean.to_string(), now));
        }
    }

    fn last_speaker_name(&self) -> Option<&str> {
        self.last_speaker.as_ref().map(|(n, _)| n.as_str())
    }

    fn update_cfg(&mut self, cfg: NpcEntry) {
        let vt = cfg.effective_vad_threshold();
        let bt = cfg.effective_barge_in_threshold();
        for (vad, _) in self.per_player_vad.values_mut() {
            vad.update_thresholds(vt, bt);
        }
        self.cfg = cfg;
    }

    fn analyze_player_audio(&mut self, speaker: &str, pcm: &[i16], npc_speaking: bool, now: Instant) -> (bool, bool) {
        let key = speaker.trim().to_ascii_lowercase();
        let vt = self.cfg.effective_vad_threshold();
        let bt = self.cfg.effective_barge_in_threshold();
        // Prune stale idle VAD states occasionally to keep memory bounded.
        if self.per_player_vad.len() > 24 {
            self.per_player_vad
                .retain(|_, (_, ts)| now.duration_since(*ts) < Duration::from_secs(60));
        }
        let entry = self
            .per_player_vad
            .entry(key)
            .or_insert_with(|| (VadDetector::new(vt, bt), now));
        entry.1 = now;
        entry.0.analyze(pcm, npc_speaking)
    }

    fn push_decode_to_prebuffer(&mut self) {
        for &s in &self.decode_buf {
            if self.prebuffer.len() >= PREBUFFER_MAX_SAMPLES {
                self.prebuffer.pop_front();
            }
            self.prebuffer.push_back(s);
        }
    }

    fn take_prebuffer(&mut self) -> Vec<i16> {
        self.prebuffer.drain(..).collect()
    }

    fn is_speaking(&self) -> bool {
        self.playback
            .lock()
            .map(|q| !q.is_empty())
            .unwrap_or(false)
    }

    fn close_session(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.try_send(SessionCmd::Close);
        }
        self.session_ready = false;
        self.connect_started = None;
        self.pending_hurt = None;
        self.active_voice_speaker = None;
        self.announced_voice_speaker = None;
        self.last_turn_end_at = None;
        self.transcript_buf.clear();
        self.prebuffer.clear();
        if let Ok(mut q) = self.playback.lock() {
            q.interrupt_and_flush();
        }
    }
}

fn build_look_at_hook_payload(tag: &str, player: &str, pos: PlayerPos) -> Value {
    json!({
        "cmd": "look_at",
        "tag": tag,
        "player": player,
        "x": pos.x,
        "y": pos.y + 1.62,
        "z": pos.z
    })
}

fn build_swing_hand_hook_payload(tag: &str) -> Value {
    json!({
        "cmd": "swing_hand",
        "tag": tag,
        "hand": "main"
    })
}

async fn send_pumpkin_hook(
    hook_sock: Option<&tokio::net::UdpSocket>,
    addr: Option<SocketAddr>,
    payload: &Value,
) {
    let (Some(sock), Some(dst)) = (hook_sock, addr) else {
        return;
    };
    if let Ok(bytes) = serde_json::to_vec(payload) {
        if let Err(e) = sock.send_to(&bytes, dst).await {
            eprintln!("[NPC_AI] WARN udp send_to {dst} failed: {e}");
        }
    }
}

fn parse_hook_addr(raw: &str) -> Option<SocketAddr> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .parse::<SocketAddr>()
        .ok()
        .filter(|a| a.ip().is_loopback())
}

fn live_slots(cfg: &NpcAiConfig) -> Vec<(ProviderConfig, String)> {
    let mut out = Vec::new();
    for provider in cfg.live_providers() {
        if provider.effective_vendor() != "gemini" {
            continue;
        }
        for key in cfg.resolve_provider_keys(&provider) {
            out.push((provider.clone(), key));
        }
    }
    out
}

fn sync_shared_positions(
    runtimes: &HashMap<String, NpcRuntime>,
    targets: &RwLock<Vec<NpcSpatialTarget>>,
    pump_agents: &RwLock<Vec<AudioPumpAgent>>,
) {
    let mut new_targets = Vec::with_capacity(runtimes.len());
    let mut new_pump = Vec::with_capacity(runtimes.len());
    for (id, rt) in runtimes {
        let r = rt.cfg.effective_radius();
        new_targets.push(NpcSpatialTarget {
            id: id.clone(),
            room: rt.cfg.room.clone(),
            pos: rt.current_pos,
            radius_sq: r * r,
        });
        new_pump.push(AudioPumpAgent {
            name: rt.cfg.name.clone(),
            tag: rt.cfg.effective_tag().to_string(),
            room: rt.cfg.room.clone(),
            pos: rt.current_pos,
            range: rt.cfg.voice_range(),
            hook_enabled: rt.cfg.pumpkin_hook_enabled,
            playback: Arc::clone(&rt.playback),
            last_anim_hook: None,
        });
    }
    if let Ok(mut guard) = targets.write() {
        *guard = new_targets;
    }
    if let Ok(mut guard) = pump_agents.write() {
        *guard = new_pump;
    }
}

fn update_live_pos(
    npc_id: &str,
    npc_tag: &str,
    pos: PlayerPos,
    targets: &RwLock<Vec<NpcSpatialTarget>>,
    pump_agents: &RwLock<Vec<AudioPumpAgent>>,
) {
    if let Ok(mut guard) = targets.write() {
        if let Some(t) = guard.iter_mut().find(|t| t.id == npc_id) {
            t.pos = pos;
        }
    }
    if let Ok(mut guard) = pump_agents.write() {
        if let Some(a) = guard.iter_mut().find(|a| a.tag == npc_tag) {
            a.pos = pos;
        }
    }
}

fn apply_config_to_runtimes(
    cfg: &NpcAiConfig,
    runtimes: &mut HashMap<String, NpcRuntime>,
    any_enabled: &AtomicBool,
    targets: &RwLock<Vec<NpcSpatialTarget>>,
    pump_agents: &RwLock<Vec<AudioPumpAgent>>,
) {
    let active = cfg.active_npcs();
    let mut keep = HashSet::with_capacity(active.len());

    for entry in active {
        let id = entry.id.trim().to_string();
        keep.insert(id.clone());
        if let Some(rt) = runtimes.get_mut(&id) {
            rt.update_cfg(entry);
        } else {
            runtimes.insert(id, NpcRuntime::new(entry));
        }
    }

    let removed: Vec<String> = runtimes
        .keys()
        .filter(|id| !keep.contains(*id))
        .cloned()
        .collect();
    for id in removed {
        if let Some(mut rt) = runtimes.remove(&id) {
            rt.close_session();
        }
    }

    sync_shared_positions(runtimes, targets, pump_agents);
    any_enabled.store(!runtimes.is_empty(), Ordering::Relaxed);
}

fn build_status_json(
    cfg: &NpcAiConfig,
    runtimes: &HashMap<String, NpcRuntime>,
    last_error: &str,
    cooling_down_keys: usize,
    health: &KeyHealth,
) -> Value {
    let live_ready = runtimes
        .values()
        .find(|r| r.session_ready && r.cmd_tx.is_some());
    let active_provider = live_ready
        .and_then(|r| r.active_provider.clone())
        .or_else(|| {
            cfg.live_providers()
                .first()
                .map(ProviderConfig::label)
        })
        .or_else(|| cfg.text_providers().first().map(ProviderConfig::label))
        .unwrap_or_else(|| "none".to_string());
    let active_mode = if live_ready.is_some() {
        "live_audio"
    } else if !cfg.text_providers().is_empty() {
        "text_only"
    } else {
        "none"
    };
    let now = Instant::now();
    let slots_json: Vec<Value> = live_slots(cfg)
        .iter()
        .enumerate()
        .map(|(idx, (provider, key))| {
            json!({
                "slot": idx,
                "provider": provider.label(),
                "model": provider.effective_model(),
                "avg_latency_ms": health
                    .latency_ms(provider.effective_vendor(), key)
                    .map(|ms| ms.round() as u64),
                "cooling_down": health.is_cooling_down(provider.effective_vendor(), key, now),
                "key": mask_key_slot(idx, key),
            })
        })
        .collect();
    json!({
        "updated_at": now_epoch(),
        "enabled": cfg.is_effectively_enabled(),
        "auto_off_at_epoch": cfg.auto_off_at_epoch,
        "agents_online": runtimes.len(),
        "active_provider": active_provider,
        "active_mode": active_mode,
        "active_slot": live_ready.map(|r| r.live_slot),
        "slots": slots_json,
        "last_error": last_error,
        "cooling_down_keys": cooling_down_keys,
        "live_ready": live_ready.is_some(),
        "web_search_enabled": cfg.web_search_enabled,
        "providers": cfg.effective_providers().iter().map(|p| json!({
            "priority": p.priority,
            "mode": p.effective_mode(),
            "vendor": p.effective_vendor(),
            "model": p.effective_model(),
            "key_source": cfg.provider_key_source_label(p),
            "keys": cfg.resolve_provider_keys(p).len(),
            "enabled": p.enabled
        })).collect::<Vec<_>>()
    })
}

async fn push_reply_payloads(
    hook_sock: Option<&tokio::net::UdpSocket>,
    hook_addr: Option<SocketAddr>,
    agent: &NpcEntry,
    reply: &BrainReply,
) {
    let tag = agent.effective_tag();
    if !reply.say.trim().is_empty() {
        send_pumpkin_hook(
            hook_sock,
            hook_addr,
            &json!({
                "cmd": "say",
                "tag": tag,
                "name": agent.name,
                "message": reply.say.trim()
            }),
        )
        .await;
    }
    if agent.free_will_actions {
        if let Some(bp) = &reply.blueprint {
            let mut payload = json!({
                "cmd": "build_blueprint",
                "tag": tag,
                "name": agent.name,
                "origin": {
                    "x": agent.position.x, "y": agent.position.y, "z": agent.position.z, "dim": agent.position.dim
                }
            });
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("blueprint".into(), bp.clone());
            }
            send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
        }
    }
    if !agent.free_will_actions {
        return;
    }
    for action in &reply.actions {
        let Some(cmd) = action.get("cmd").and_then(Value::as_str) else {
            continue;
        };
        let cmd = cmd.trim().to_ascii_lowercase();
        if cmd == "web_search" {
            continue; // executed inside brain_reply, never forwarded raw
        }
        let allowed = matches!(
            cmd.as_str(),
            "gesture"
                | "swing_hand"
                | "equip_hand"
                | "accept_item"
                | "drop_item"
                | "touch_block"
                | "jump"
                | "sneak"
                | "stand"
                | "follow"
                | "retreat"
                | "look_at"
                | "stop"
                | "attack"
                | "status"
                | "move_to"
                | "mine_block"
                | "place_block"
                | "craft_item"
                | "eat_or_use"
                | "scan_nearby"
                | "chop_tree"
                | "mine_nearest"
                | "farm"
                | "cook_item"
                | "smelt_item"
                | "build_blueprint"
                | "respawn"
        );
        if !allowed {
            continue;
        }
        let mut payload = action.clone();
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("cmd".into(), json!(cmd));
            obj.insert("tag".into(), json!(tag));
            obj.insert("name".into(), json!(agent.name));
            if cmd == "move_to" || cmd == "mine_block" || cmd == "place_block" {
                obj.entry("speed").or_insert(json!(0.28));
            }
        }
        send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
        if cmd == "move_to" || cmd == "mine_block" || cmd == "place_block" {
            break;
        }
    }
}

fn resolve_action_player(cmd: &str, payload: &mut Value, last_speaker: Option<&str>) {
    if !matches!(cmd, "follow" | "attack" | "look_at" | "accept_item") {
        return;
    }
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    let raw = obj
        .get("player")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let lower = raw.to_ascii_lowercase();
    let needs_fallback = raw.is_empty()
        || matches!(
            lower.as_str(),
            "me" | "you" | "user" | "player" | "speaker" | "him" | "her" | "them" | "nearby" | "someone" | "this player" | "the player"
        );
    if needs_fallback {
        if let Some(sp) = last_speaker.map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("player".into(), json!(sp));
        }
    }
}

fn normalize_live_action(
    raw_cmd: &str,
    args: &Value,
    agent: &NpcEntry,
    last_speaker: Option<&str>,
) -> (String, Value) {
    let mut cmd = raw_cmd.trim().to_ascii_lowercase();
    let mut payload = args.clone();
    if !payload.is_object() {
        payload = json!({});
    }
    match cmd.as_str() {
        "guard" | "block" => {
            cmd = "gesture".to_string();
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("gesture".into(), json!("guard"));
            }
        }
        "defend" | "protect" | "kill_mobs" | "kill_mob" | "fight_mobs" | "hunt" | "clear_mobs" => {
            cmd = "attack".to_string();
            if let Some(obj) = payload.as_object_mut() {
                let raw_t = obj
                    .get("player")
                    .or_else(|| obj.get("target"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let target = if raw_t.is_empty()
                    || raw_t.eq_ignore_ascii_case("me")
                    || raw_t.eq_ignore_ascii_case("us")
                {
                    "mob"
                } else {
                    raw_t
                };
                obj.insert("player".into(), json!(target));
            }
        }
        "go_home" | "go_spawn" | "return_home" | "return_spawn" | "home" => {
            cmd = "move_to".to_string();
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("x".into(), json!(agent.position.x));
                obj.insert("y".into(), json!(agent.position.y));
                obj.insert("z".into(), json!(agent.position.z));
            }
        }
        "smelt_item" | "cook" | "smelt" => {
            cmd = "cook_item".to_string();
        }
        "chop" | "cut_tree" | "get_wood" | "break_wood" | "cut_wood" | "mine_wood" | "gather_wood" | "wood" => {
            cmd = "chop_tree".to_string();
        }
        "build" | "build_house" | "build_shelter" | "build_wall" | "build_tower" | "build_bridge" | "build_blueprint" => {
            let default_kind = match cmd.as_str() {
                "build_wall" => "wall",
                "build_tower" => "tower",
                "build_bridge" => "bridge",
                _ => "house",
            };
            cmd = "build_blueprint".to_string();
            if let Some(obj) = payload.as_object_mut() {
                if !obj.get("blueprint").is_some_and(Value::is_object) {
                    let kind = obj
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or(default_kind);
                    let mat = obj
                        .get("block")
                        .or_else(|| obj.get("item"))
                        .and_then(Value::as_str)
                        .unwrap_or("oak_planks");
                    let size = match kind {
                        "wall" => json!([7, 4, 3]),
                        "tower" => json!([3, 7, 3]),
                        "bridge" => json!([3, 3, 8]),
                        _ => json!([5, 4, 5]),
                    };
                    obj.insert(
                        "blueprint".into(),
                        json!({
                            "kind": kind,
                            "size": size,
                            "materials": { mat: 64, "oak_log": 12 }
                        }),
                    );
                }
            }
        }
        "harvest" => {
            cmd = "farm".to_string();
        }
        "look_around" | "scan" => {
            cmd = "scan_nearby".to_string();
        }
        "move_to" => {
            let valid_xyz = payload.get("x").and_then(Value::as_f64).is_some_and(f64::is_finite)
                && payload.get("y").and_then(Value::as_f64).is_some_and(f64::is_finite)
                && payload.get("z").and_then(Value::as_f64).is_some_and(f64::is_finite);
            if !valid_xyz {
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("x".into(), json!(agent.position.x));
                    obj.insert("y".into(), json!(agent.position.y));
                    obj.insert("z".into(), json!(agent.position.z));
                }
            }
        }
        _ => {}
    }
    resolve_action_player(&cmd, &mut payload, last_speaker);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("cmd".into(), json!(cmd));
        obj.insert("tag".into(), json!(agent.effective_tag()));
        obj.insert("name".into(), json!(agent.name));
    }
    (cmd, payload)
}

async fn query_pumpkin_hook(addr: Option<SocketAddr>, payload: &Value) -> String {
    let Some(dst) = addr else {
        return "hook unavailable".to_string();
    };
    let Ok(sock) = tokio::net::UdpSocket::bind("127.0.0.1:0").await else {
        return "udp bind failed".to_string();
    };
    let Ok(bytes) = serde_json::to_vec(payload) else {
        return "encode failed".to_string();
    };
    if sock.send_to(&bytes, dst).await.is_err() {
        return "send failed".to_string();
    }
    let mut buf = [0u8; 4096];
    match tokio::time::timeout(Duration::from_millis(1800), sock.recv_from(&mut buf)).await {
        Ok(Ok((n, _))) => String::from_utf8_lossy(&buf[..n]).to_string(),
        _ => "no response from server (server may be busy)".to_string(),
    }
}

async fn execute_live_action(
    hook_sock: Option<&tokio::net::UdpSocket>,
    hook_addr: Option<SocketAddr>,
    agent: &NpcEntry,
    args: &Value,
    last_speaker: Option<&str>,
) -> Option<String> {
    let raw_cmd = args.get("cmd").and_then(Value::as_str)?;
    let check_cmd = raw_cmd.trim().to_ascii_lowercase();
    if !agent.free_will_actions
        && !matches!(check_cmd.as_str(), "look_at" | "status" | "stop" | "scan_nearby")
    {
        return Some("disabled".to_string());
    }
    let (cmd, mut payload) = normalize_live_action(raw_cmd, args, agent, last_speaker);
    let target_p = payload.get("player").and_then(Value::as_str).unwrap_or("");
    let gesture = payload.get("gesture").and_then(Value::as_str).unwrap_or("");
    if cmd == "move_to" {
        let x = payload.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = payload.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let z = payload.get("z").and_then(Value::as_f64).unwrap_or(0.0);
        eprintln!("[NPC_AI] [{}] action cmd=move_to ({x:.1},{y:.1},{z:.1})", agent.id);
    } else {
        eprintln!(
            "[NPC_AI] [{}] action cmd={cmd}{}{}{}{}",
            agent.id,
            if target_p.is_empty() { "" } else { " player=" },
            target_p,
            if gesture.is_empty() { "" } else { " gesture=" },
            gesture
        );
    }
    if matches!(
        cmd.as_str(),
        "scan_nearby"
            | "status"
            | "chop_tree"
            | "mine_nearest"
            | "farm"
            | "cook_item"
            | "craft_item"
            | "attack"
            | "follow"
            | "build_blueprint"
    ) {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("ack".into(), json!(true));
        }
        return Some(query_pumpkin_hook(hook_addr, &payload).await);
    }
    send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
    None
}

fn find_agent_by_event<'a>(
    cfg: &'a NpcAiConfig,
    ev: &Value,
) -> Option<&'a NpcEntry> {
    let tag = ev.get("tag").and_then(Value::as_str).unwrap_or("");
    let tags: Vec<&str> = ev
        .get("tags")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let name = ev
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    cfg.agents.iter().find(|a| {
        let at = a.effective_tag();
        at == tag
            || tags.iter().any(|t| *t == at)
            || (!name.is_empty() && a.name.to_ascii_lowercase() == name)
    })
}

async fn process_event(
    ev: &Value,
    cfg: &NpcAiConfig,
    runtimes: &mut HashMap<String, NpcRuntime>,
    targets: &RwLock<Vec<NpcSpatialTarget>>,
    pump_agents: &RwLock<Vec<AudioPumpAgent>>,
    hook_sock: Option<&tokio::net::UdpSocket>,
    hook_addr: Option<SocketAddr>,
    reaction_tx: &mpsc::Sender<ReactionMsg>,
    event_tx: &mpsc::Sender<(String, SessionEvent)>,
    cache_path: &Path,
    health: &Arc<Mutex<KeyHealth>>,
) -> (String, bool) {
    // Log server ACK replies when ok==false so hook failures are never silent.
    if let Some(cmd) = ev.get("cmd").and_then(Value::as_str) {
        if ev.get("ok").and_then(Value::as_bool) == Some(false) {
            let err = ev.get("error").and_then(Value::as_str).unwrap_or("unknown");
            return (format!("hook ACK cmd={cmd} failed: {err}"), false);
        }
        return (String::new(), false);
    }
    let ev_type = ev
        .get("type")
        .or_else(|| ev.get("event"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if ev_type.is_empty() {
        return (String::new(), false);
    }
    let ev_tag = ev.get("tag").and_then(Value::as_str).unwrap_or("");
    let ev_name = ev.get("name").and_then(Value::as_str).unwrap_or("");
    let agent = match find_agent_by_event(cfg, ev) {
        Some(a) if a.enabled => a.clone(),
        Some(a) => {
            return (
                format!("event {ev_type} ignored: agent '{}' disabled", a.id),
                false,
            );
        }
        None => {
            return (
                format!("event {ev_type} ignored: no matching agent (tag={ev_tag:?} name={ev_name:?})"),
                false,
            );
        }
    };
    let npc_id = agent.id.clone();
    let Some(rt) = runtimes.get_mut(&npc_id) else {
        return (
            format!("event {ev_type} ignored: runtime '{npc_id}' not active (enabled={})", cfg.is_effectively_enabled()),
            false,
        );
    };
    match ev_type {
        "ON_POS" => {
            let x = ev.get("x").and_then(Value::as_f64).unwrap_or(f64::from(rt.current_pos.x)) as f32;
            let y = ev.get("y").and_then(Value::as_f64).unwrap_or(f64::from(rt.current_pos.y)) as f32;
            let z = ev.get("z").and_then(Value::as_f64).unwrap_or(f64::from(rt.current_pos.z)) as f32;
            let yaw = ev.get("yaw").and_then(Value::as_f64).unwrap_or(f64::from(rt.current_pos.yaw_deg)) as f32;
            let dim = ev.get("dim").and_then(Value::as_u64).unwrap_or(u64::from(rt.current_pos.dim)) as u8;
            if x.is_finite() && y.is_finite() && z.is_finite() {
                let pos = PlayerPos { x, y, z, yaw_deg: yaw, dim };
                rt.current_pos = pos;
                update_live_pos(&npc_id, rt.cfg.effective_tag(), pos, targets, pump_agents);
            }
            (String::new(), false)
        }
        "ON_PORTAL_ARRIVE" => {
            let player = ev.get("player").and_then(Value::as_str).unwrap_or("Player");
            let first = ev.get("first_visit").and_then(Value::as_bool).unwrap_or(false);
            let now_p = Instant::now();
            let pkey = player.trim().to_ascii_lowercase();
            // Don't interrupt active voice chats or spam returning players who just teleported/respawned.
            if !first {
                let on_cd = rt
                    .last_portal_greet
                    .get(&pkey)
                    .is_some_and(|t| now_p.duration_since(*t) < PORTAL_RETURN_GREET_COOLDOWN);
                if on_cd || rt.is_speaking() {
                    return (
                        format!("[{npc_id}] event ON_PORTAL_ARRIVE ({player}, first=false) suppressed (cooldown/speaking)"),
                        false,
                    );
                }
            }
            rt.last_portal_greet.insert(pkey, now_p);
            rt.last_activity = now_p;
            let desc = if first {
                format!(
                    "Body event ON_PORTAL_ARRIVE: new player {player} just stepped out of the Sky Spawn portal for the FIRST time! Greet {player} warmly in 1 short cheerful spoken sentence and wave (gesture=wave)."
                )
            } else {
                format!(
                    "Body event ON_PORTAL_ARRIVE: returning player {player} just arrived through the Sky Spawn portal! Welcome {player} back in 1 short friendly spoken sentence and wave (gesture=wave)."
                )
            };
            // Always send a quick wave immediately even while Live wakes up.
            send_pumpkin_hook(
                hook_sock,
                hook_addr,
                &json!({"cmd":"gesture","tag":agent.effective_tag(),"gesture":"wave"}),
            )
            .await;
            if rt.session_ready {
                if let Some(tx) = &rt.cmd_tx {
                    let _ = tx.try_send(SessionCmd::TextTurn(desc));
                    return (
                        format!("[{npc_id}] event ON_PORTAL_ARRIVE ({player}, first={first}) -> live voice greeting sent"),
                        false,
                    );
                }
            }
            // Wake Gemini Live Audio so the welcome is spoken out loud, not just text!
            let slots = live_slots(cfg);
            if !slots.is_empty() {
                rt.pending_live_turn = Some(desc.clone());
                let wake_now = rt.cmd_tx.is_none();
                if wake_now {
                    let now = Instant::now();
                    let picked = {
                        let mut g = health.lock().unwrap_or_else(|p| p.into_inner());
                        g.prune(now);
                        pick_healthy_live_slot(&slots, rt.live_slot, &g, now)
                    };
                    if let Some((slot, provider, key)) = picked {
                        rt.live_slot = slot;
                        rt.active_key = Some((provider.effective_vendor().to_string(), key.clone()));
                        rt.active_provider = Some(provider.label());
                        rt.session_ready = false;
                        rt.connect_started = Some(now);
                        let tx = spawn_gemini_session(
                            rt.cfg.id.clone(),
                            provider,
                            rt.cfg.clone(),
                            key,
                            cfg.web_search_enabled,
                            Arc::clone(&rt.playback),
                            event_tx.clone(),
                        );
                        rt.cmd_tx = Some(tx);
                        return (
                            format!("[{npc_id}] event ON_PORTAL_ARRIVE ({player}, first={first}) -> waking Gemini Live voice (slot#{slot})"),
                            false,
                        );
                    }
                } else {
                    return (
                        format!("[{npc_id}] event ON_PORTAL_ARRIVE ({player}, first={first}) -> queued for connecting Live session"),
                        false,
                    );
                }
            }
            // Fallback to text brain only if no healthy Live Audio slot exists.
            if cfg.text_providers().is_empty() {
                return (
                    format!("[{npc_id}] event ON_PORTAL_ARRIVE ({player}) dropped: no live or text provider"),
                    false,
                );
            }
            let tx = reaction_tx.clone();
            let cfg_c = cfg.clone();
            let agent_c = agent.clone();
            let cache = cache_path.to_path_buf();
            let id_c = npc_id.clone();
            let health_c = Arc::clone(health);
            tokio::spawn(async move {
                let res = brain_reply(&cfg_c, &agent_c, &desc, None, &cache, Some(health_c)).await;
                let _ = tx.send(ReactionMsg { npc_id: id_c, result: res }).await;
            });
            (
                format!("[{npc_id}] event ON_PORTAL_ARRIVE ({player}, first={first}) -> text fallback dispatched"),
                false,
            )
        }
        "ON_PLAYER_INTERACT" => {
            let player = ev.get("player").and_then(Value::as_str).unwrap_or("Player");
            rt.last_activity = Instant::now();
            rt.note_speaker(player, Instant::now(), true);
            let item = ev.get("hand_item").and_then(Value::as_str).unwrap_or("empty hand");
            let count = ev.get("item_count").and_then(Value::as_u64).unwrap_or(0);
            let dist = ev.get("distance").and_then(Value::as_f64).unwrap_or(0.0);
            let desc = format!(
                "Body event ON_PLAYER_INTERACT: player {player} right-clicked/interacted with you from {dist:.1}m holding {item} (x{count}). React warmly and naturally (e.g. wave, nod, high_five, accept_item, or speak)."
            );
            if rt.session_ready {
                if let Some(tx) = &rt.cmd_tx {
                    let _ = tx.try_send(SessionCmd::TextTurn(desc));
                    return (
                        format!("[{npc_id}] event ON_PLAYER_INTERACT by {player} ({item} x{count}) -> live turn sent"),
                        false,
                    );
                }
            }
            if cfg.text_providers().is_empty() {
                return (
                    format!("[{npc_id}] event ON_PLAYER_INTERACT dropped: no text_only provider configured"),
                    false,
                );
            }
            let tx = reaction_tx.clone();
            let cfg_c = cfg.clone();
            let agent_c = agent.clone();
            let cache = cache_path.to_path_buf();
            let id_c = npc_id.clone();
            let health_c = Arc::clone(health);
            tokio::spawn(async move {
                let res = brain_reply(&cfg_c, &agent_c, &desc, None, &cache, Some(health_c)).await;
                let _ = tx.send(ReactionMsg { npc_id: id_c, result: res }).await;
            });
            (
                format!("[{npc_id}] event ON_PLAYER_INTERACT by {player} ({item} x{count}) -> text brain dispatched"),
                true,
            )
        }
        "ON_HAND_CONTACT" => {
            rt.last_activity = Instant::now();
            let kind = ev.get("kind").and_then(Value::as_str).unwrap_or("touch");
            let target = ev.get("target_or_block").and_then(Value::as_str).unwrap_or("something");
            let hand_item = ev.get("hand_item").and_then(Value::as_str).unwrap_or("bare hand");
            let result = ev.get("result").and_then(Value::as_str).unwrap_or("ok");
            let desc = format!(
                "Body event ON_HAND_CONTACT: kind={kind}, target={target}, hand_item={hand_item}, result={result}. Acknowledge briefly only if interesting or relevant."
            );
            if rt.session_ready && !rt.is_speaking() && kind != "attack" {
                let allow = rt
                    .last_contact_turn
                    .map(|t| t.elapsed() >= Duration::from_secs(5))
                    .unwrap_or(true);
                if allow {
                    if let Some(tx) = &rt.cmd_tx {
                        rt.last_contact_turn = Some(Instant::now());
                        let _ = tx.try_send(SessionCmd::TextTurn(desc));
                    }
                }
            }
            (
                format!("[{npc_id}] event ON_HAND_CONTACT kind={kind} target={target} ({result})"),
                false,
            )
        }
        "ON_DEATH" => {
            // Keep the Live audio session alive across respawns so Chisa
            // never goes deaf or stalls on a 1.5s cold reconnect mid-conversation.
            rt.last_activity = Instant::now();
            let model_tag = format!("glb_{}", agent.effective_model_3d());
            send_pumpkin_hook(
                hook_sock,
                hook_addr,
                &json!({
                    "cmd": "respawn",
                    "tag": agent.effective_tag(),
                    "name": agent.name,
                    "model_tag": model_tag,
                    "x": agent.position.x,
                    "y": agent.position.y,
                    "z": agent.position.z,
                    "dim": agent.position.dim,
                    "invulnerable": agent.invulnerable,
                    "movable": agent.free_will_actions
                }),
            )
            .await;
            (format!("[{npc_id}] event ON_DEATH -> respawn requested"), false)
        }
        "ON_HURT" => {
            let rem_hp_val = ev.get("remaining_hp").and_then(Value::as_f64);
            if rem_hp_val.is_some_and(|v| v <= 0.0) {
                return (String::new(), false);
            }
            rt.last_activity = Instant::now();
            let attacker = ev.get("attacker").and_then(Value::as_str).unwrap_or("someone");
            let weapon = ev.get("weapon").and_then(Value::as_str).unwrap_or("bare hand");
            let damage = ev.get("damage").and_then(Value::as_f64).unwrap_or(0.0);
            let hp = ev
                .get("remaining_hp")
                .and_then(Value::as_f64)
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "?".to_string());
            let dir = ev.get("direction").and_then(Value::as_str).unwrap_or("nearby");
            let mainhand = ev.get("mainhand").and_then(Value::as_str).unwrap_or("empty");
            let offhand = ev.get("offhand").and_then(Value::as_str).unwrap_or("empty");
            let can_fight = ev.get("can_fight_back").and_then(Value::as_bool).unwrap_or(agent.free_will_actions);
            let desc = format!(
                "Body event ON_HURT: player {attacker} hit you with {weapon} for {damage:.1} damage ({dir}). Remaining HP={hp}. Holding mainhand={mainhand}, offhand={offhand}, can_fight_back={can_fight}. React freely in your own words and decide whether to guard, retreat, fight back, or forgive."
            );
            // Objective 1: 1.5s coalescing — rapid hits merge into ONE crisp
            // turn (latest state wins) instead of flooding/cancelling replies.
            // The manager loop flushes via the hurt tick below.
            match &mut rt.pending_hurt {
                Some((pending_desc, first_seen, hits)) => {
                    *pending_desc = desc;
                    *hits = hits.saturating_add(1);
                    let n = *hits;
                    let _ = first_seen;
                    (
                        format!("[{npc_id}] event ON_HURT by {attacker} coalesced (hit #{n}, hp={hp})"),
                        false,
                    )
                }
                None => {
                    rt.pending_hurt = Some((desc, Instant::now(), 1));
                    (
                        format!("[{npc_id}] event ON_HURT by {attacker} ({damage:.1} dmg, hp={hp}) queued (immediate)"),
                        false,
                    )
                }
            }
        }
        "ON_CHAT" => {
            let player = ev.get("player").and_then(Value::as_str).unwrap_or("Player");
            let message = ev.get("message").and_then(Value::as_str).unwrap_or("").trim();
            if message.is_empty() || player.eq_ignore_ascii_case(&agent.name) {
                return (String::new(), false);
            }
            let lc = message.to_ascii_lowercase();
            let addressed = lc.contains(&agent.name.to_ascii_lowercase())
                || lc.contains(&agent.id.to_ascii_lowercase())
                || lc.contains("chisa")
                || lc.contains("@chisa")
                || message.contains("চিসা")
                || lc.starts_with("!ai");
            if !addressed {
                return (String::new(), false);
            }
            let px = ev.get("x").and_then(Value::as_f64).unwrap_or(f64::from(rt.current_pos.x));
            let py = ev.get("y").and_then(Value::as_f64).unwrap_or(f64::from(rt.current_pos.y));
            let pz = ev.get("z").and_then(Value::as_f64).unwrap_or(f64::from(rt.current_pos.z));
            let dx = px - f64::from(rt.current_pos.x);
            let dy = py - f64::from(rt.current_pos.y);
            let dz = pz - f64::from(rt.current_pos.z);
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            let radius = f64::from(agent.effective_radius());
            let live_ready = rt.session_ready && rt.cmd_tx.is_some();
            rt.last_activity = Instant::now();
            rt.note_speaker(player, Instant::now(), true);
            let wants_build = crate::npc_text::asks_for_blueprint(message);
            let searchable = cfg.web_search_enabled
                && crate::npc_text::is_question_for_search(message);
            let desc = if dist > radius * 2.0 {
                format!(
                    "Player {player} called you in chat from {dist:.0} blocks away at ({px:.0}, {py:.0}, {pz:.0}): \"{message}\". Reply in your own words (and if they want you nearby, you can follow or move_to them)."
                )
            } else {
                format!(
                    "Nearby player {player} said in chat: \"{message}\". Reply in your own words and choose any actions you freely want."
                )
            };
            if wants_build && !cfg.text_providers().is_empty() {
                let tx = reaction_tx.clone();
                let cfg_c = cfg.clone();
                let agent_c = agent.clone();
                let msg_c = message.to_string();
                let id_c = npc_id.clone();
                let health_c = Arc::clone(health);
                tokio::spawn(async move {
                    let res = plan_blueprint(&cfg_c, &agent_c, &msg_c, Some(health_c)).await;
                    let _ = tx.send(ReactionMsg { npc_id: id_c, result: res }).await;
                });
                return (
                    format!("[{npc_id}] event ON_CHAT from {player} -> blueprint planner dispatched"),
                    true,
                );
            }
            if live_ready {
                if let Some(tx_cmd) = &rt.cmd_tx {
                    let _ = tx_cmd.try_send(SessionCmd::TextTurn(desc));
                    return (
                        format!("[{npc_id}] event ON_CHAT from {player} (dist={dist:.1}m) -> live turn sent"),
                        false,
                    );
                }
            }
            // Wake Gemini Live Audio when directly addressed in chat so she speaks & acts immediately!
            let slots = live_slots(cfg);
            if !slots.is_empty() {
                rt.pending_live_turn = Some(desc.clone());
                if rt.cmd_tx.is_none() {
                    let now = Instant::now();
                    let picked = {
                        let mut g = health.lock().unwrap_or_else(|p| p.into_inner());
                        g.prune(now);
                        pick_healthy_live_slot(&slots, rt.live_slot, &g, now)
                    };
                    if let Some((slot, provider, key)) = picked {
                        rt.live_slot = slot;
                        rt.active_key = Some((provider.effective_vendor().to_string(), key.clone()));
                        rt.active_provider = Some(provider.label());
                        rt.session_ready = false;
                        rt.connect_started = Some(now);
                        let tx = spawn_gemini_session(
                            rt.cfg.id.clone(),
                            provider,
                            rt.cfg.clone(),
                            key,
                            cfg.web_search_enabled,
                            Arc::clone(&rt.playback),
                            event_tx.clone(),
                        );
                        rt.cmd_tx = Some(tx);
                        return (
                            format!("[{npc_id}] event ON_CHAT from {player} (dist={dist:.1}m) -> waking Gemini Live voice (slot#{slot})"),
                            false,
                        );
                    }
                } else {
                    return (
                        format!("[{npc_id}] event ON_CHAT from {player} -> queued for connecting Live session"),
                        false,
                    );
                }
            }
            if cfg.text_providers().is_empty() {
                return (
                    format!("[{npc_id}] event ON_CHAT from {player} dropped: no text_only provider configured"),
                    false,
                );
            }
            let tx = reaction_tx.clone();
            let cfg_c = cfg.clone();
            let agent_c = agent.clone();
            let cache = cache_path.to_path_buf();
            let id_c = npc_id.clone();
            let search_q = searchable.then(|| message.to_string());
            let health_c = Arc::clone(health);
            tokio::spawn(async move {
                let res = brain_reply(&cfg_c, &agent_c, &desc, search_q.as_deref(), &cache, Some(health_c)).await;
                let _ = tx.send(ReactionMsg { npc_id: id_c, result: res }).await;
            });
            (
                format!("[{npc_id}] event ON_CHAT from {player} -> text brain dispatched"),
                true,
            )
        }
        other => (format!("[{npc_id}] event {other} ignored (unknown type)"), false),
    }
}

/// Objective 1 startup/reload probe: measure every Live slot's
/// connect->setupComplete latency in the background (no audio sent) so the
/// fastest healthy key is known before the first player speaks. Auth/billing
/// failures go on cooldown; 429 on short backoff; inactivity never does.
fn spawn_live_key_probe(cfg: NpcAiConfig, health: Arc<Mutex<KeyHealth>>) {
    if !cfg.is_effectively_enabled() {
        return;
    }
    let Some(npc) = cfg.active_npcs().into_iter().next() else {
        return;
    };
    let slots = live_slots(&cfg);
    if slots.is_empty() {
        return;
    }
    tokio::spawn(async move {
        for (idx, (provider, key)) in slots.into_iter().enumerate() {
            match probe_live_connect(&provider, &npc, &key).await {
                Ok(ms) => {
                    if let Ok(mut g) = health.lock() {
                        g.record_latency(provider.effective_vendor(), &key, ms);
                    }
                    eprintln!(
                        "[NPC_AI] probe {} {:.0}ms",
                        mask_key_slot(idx, &key),
                        ms
                    );
                }
                Err(reason) => {
                    if let Ok(mut g) = health.lock() {
                        if is_key_cooldown_error(&reason) {
                            g.mark_cooldown(
                                provider.effective_vendor(),
                                &key,
                                Duration::from_secs(KEY_COOLDOWN_SECS),
                            );
                        } else if is_rate_limit_error(&reason) {
                            g.mark_cooldown(
                                provider.effective_vendor(),
                                &key,
                                Duration::from_secs(RATE_LIMIT_COOLDOWN_SECS),
                            );
                        }
                    }
                    eprintln!(
                        "[NPC_AI] probe {} failed: {reason}",
                        mask_key_slot(idx, &key)
                    );
                }
            }
        }
    });
}

async fn run_npc_manager(
    config_path: PathBuf,
    udp_socket: UdpSocket,
    any_enabled: Arc<AtomicBool>,
    targets: Arc<RwLock<Vec<NpcSpatialTarget>>>,
    listeners: Arc<RwLock<Vec<ListenerSnapshot>>>,
    mut inbound_rx: mpsc::Receiver<InboundAudio>,
) {
    // CRITICAL: use ONE shared loopback UDP socket for BOTH subscribe/commands
    // and receiving ON_HURT/ON_DEATH/ON_CHAT events from pumpkin-server.
    let event_sock = match tokio::net::UdpSocket::bind("127.0.0.1:0").await {
        Ok(s) => {
            if let Ok(local) = s.local_addr() {
                eprintln!("[NPC_AI] bound shared hook/event udp://{local}");
            }
            Some(s)
        }
        Err(e) => {
            eprintln!("[NPC_AI] ERROR failed to bind shared hook/event UDP socket: {e}");
            None
        }
    };
    let hook_sock = event_sock.as_ref();
    let status_path = sibling_path(&config_path, "ai_status.json");
    let cache_path = sibling_path(&config_path, "ai_wiki_cache.json");
    // Dedicated drift-corrected 20 ms UDP audio pump thread (never blocks on hooks/disk I/O).
    let pump_agents: Arc<RwLock<Vec<AudioPumpAgent>>> = Arc::new(RwLock::new(Vec::new()));
    let (pump_hook_tx, mut pump_hook_rx) = mpsc::channel::<Value>(PUMP_HOOK_CHANNEL_CAP);
    spawn_audio_pump_thread(
        udp_socket,
        Arc::clone(&listeners),
        Arc::clone(&pump_agents),
        pump_hook_tx,
    );

    let mut watcher = ConfigWatcher::new(config_path.clone());
    let mut runtimes: HashMap<String, NpcRuntime> = HashMap::new();
    let key_health: Arc<Mutex<KeyHealth>> = Arc::new(Mutex::new(KeyHealth::default()));
    let mut warned_missing_key = false;
    let (event_tx, mut event_rx) = mpsc::channel::<(String, SessionEvent)>(128);
    let (reaction_tx, mut reaction_rx) = mpsc::channel::<ReactionMsg>(16);
    let mut last_error = String::new();
    let mut last_status_text = String::new();
    let mut auto_off_done = false;
    let mut subscribed = false;
    let mut ev_buf = [0u8; 4096];

    let write_status = |cfg: &NpcAiConfig,
                        runtimes: &HashMap<String, NpcRuntime>,
                        last_error: &str,
                        cooling: usize,
                        last_text: &mut String| {
        let val = {
            let guard = key_health.lock().unwrap_or_else(|p| p.into_inner());
            build_status_json(cfg, runtimes, last_error, cooling, &guard)
        };
        if let Ok(text) = serde_json::to_string(&val) {
            if text != *last_text {
                *last_text = text;
                write_status_atomic(&status_path, &val);
            }
        }
    };

    match watcher.poll_reload() {
        Ok(Some(cfg)) => {
            apply_config_to_runtimes(&cfg, &mut runtimes, &any_enabled, &targets, &pump_agents);
            eprintln!(
                "[NPC_AI] loaded {} enabled={} agents={} keys={} {} hook={}",
                watcher.path().display(),
                cfg.is_effectively_enabled(),
                runtimes.len(),
                cfg.api_key_source_label(),
                cfg.provider_summary(),
                cfg.pumpkin_hook_addr
            );
            write_status(&cfg, &runtimes, &last_error, 0, &mut last_status_text);
            spawn_live_key_probe(cfg.clone(), Arc::clone(&key_health));
            if let Some(addr) = parse_hook_addr(&cfg.pumpkin_hook_addr) {
                if !runtimes.is_empty() {
                    send_pumpkin_hook(hook_sock, Some(addr), &json!({"cmd": "subscribe", "ack": false})).await;
                    subscribed = true;
                    eprintln!("[NPC_AI] subscribed to hook {addr} (agents={})", runtimes.len());
                }
            }
        }
        Ok(None) => {}
        Err(e) => {
            last_error = e.clone();
            eprintln!("[NPC_AI] WARN {e}");
        }
    }

    let mut reload_tick = tokio::time::interval(Duration::from_secs(RELOAD_POLL_SECS));
    reload_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut hurt_tick = tokio::time::interval(Duration::from_millis(200));
    hurt_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = reload_tick.tick() => {
                if let Ok(mut g) = key_health.lock() {
                    g.prune(Instant::now());
                }
                match watcher.poll_reload() {
                    Ok(Some(cfg)) => {
                        warned_missing_key = false;
                        auto_off_done = false;
                        apply_config_to_runtimes(&cfg, &mut runtimes, &any_enabled, &targets, &pump_agents);
                        eprintln!(
                            "[NPC_AI] reloaded {} enabled={} agents={} keys={} {}",
                            watcher.path().display(),
                            cfg.is_effectively_enabled(),
                            runtimes.len(),
                            cfg.api_key_source_label(),
                            cfg.provider_summary()
                        );
                        spawn_live_key_probe(cfg.clone(), Arc::clone(&key_health));
                        if let Some(addr) = parse_hook_addr(&cfg.pumpkin_hook_addr) {
                            if !runtimes.is_empty() {
                                send_pumpkin_hook(hook_sock, Some(addr), &json!({"cmd": "subscribe", "ack": false})).await;
                                subscribed = true;
                                eprintln!("[NPC_AI] subscribed to hook {addr} (agents={})", runtimes.len());
                            } else if subscribed {
                                send_pumpkin_hook(hook_sock, Some(addr), &json!({"cmd": "unsubscribe", "ack": false})).await;
                                subscribed = false;
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        last_error = e.clone();
                        eprintln!("[NPC_AI] WARN hot-reload kept previous config: {e}");
                    }
                }

                // Timed auto-off: disable config and stop all AI work.
                let cur = watcher.current().clone();
                if cur.enabled && cur.auto_off_at_epoch > 0 && now_epoch() >= cur.auto_off_at_epoch && !auto_off_done {
                    auto_off_done = true;
                    if let Err(e) = disable_config_file(&config_path) {
                        eprintln!("[NPC_AI] WARN auto-off write failed: {e}");
                    }
                    let mut off = cur.clone();
                    off.enabled = false;
                    off.auto_off_at_epoch = 0;
                    apply_config_to_runtimes(&off, &mut runtimes, &any_enabled, &targets, &pump_agents);
                    eprintln!("[NPC_AI] auto-off timer expired; AI set to OFF");
                }

                // Keep the server-side motor subscribed for body events.
                if let Some(addr) = parse_hook_addr(&watcher.current().pumpkin_hook_addr) {
                    if !runtimes.is_empty() {
                        send_pumpkin_hook(hook_sock, Some(addr), &json!({"cmd": "subscribe", "ack": false})).await;
                        subscribed = true;
                    } else if subscribed {
                        send_pumpkin_hook(hook_sock, Some(addr), &json!({"cmd": "unsubscribe", "ack": false})).await;
                        subscribed = false;
                    }
                }

                // Quota-safe auto-close for idle Gemini Live sessions.
                let timeout = Duration::from_secs(watcher.current().effective_idle_timeout_secs());
                for (id, rt) in runtimes.iter_mut() {
                    if rt.cmd_tx.is_some() && !rt.is_speaking() && rt.last_activity.elapsed() >= timeout {
                        eprintln!("[NPC_AI] [{id}] closing idle Gemini Live session after {}s", timeout.as_secs());
                        rt.close_session();
                    }
                }
                write_status(
                    watcher.current(),
                    &runtimes,
                    &last_error,
                    cooling_count_of(&key_health),
                    &mut last_status_text,
                );
            }
            _ = hurt_tick.tick() => {
                if runtimes.is_empty() {
                    continue;
                }
                let now = Instant::now();
                let mut ready: Vec<(String, String, u32)> = Vec::new();
                for (id, rt) in runtimes.iter() {
                    if let Some((desc, first_seen, hits)) = &rt.pending_hurt {
                        if hurt_ready_to_flush(*first_seen, now) {
                            ready.push((id.clone(), desc.clone(), *hits));
                        }
                    }
                }
                for (npc_id, desc, hits) in ready {
                    let cur = watcher.current().clone();
                    let Some(rt) = runtimes.get_mut(&npc_id) else {
                        continue;
                    };
                    rt.pending_hurt = None;
                    // Never drop an active spoken reply mid-sentence on a melee hit
                    // while already talking; and prevent rapid melee spam from piling
                    // up Gemini Live turns (first hit stays instant, burst gap >= 1.8s).
                    if rt.session_ready && rt.cmd_tx.is_some() && !rt.is_speaking() {
                        let too_soon = rt
                            .last_hurt_dispatch
                            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(1800));
                        if too_soon {
                            eprintln!(
                                "[NPC_AI] [{npc_id}] ON_HURT x{hits} suppressed (combat burst < 1.8s)"
                            );
                            continue;
                        }
                        rt.last_hurt_dispatch = Some(now);
                        if let Some(tx) = &rt.cmd_tx {
                            let _ = tx.try_send(SessionCmd::TextTurn(desc));
                        }
                        eprintln!(
                            "[NPC_AI] [{npc_id}] ON_HURT x{hits} coalesced -> live turn sent"
                        );
                        continue;
                    }
                    if rt.session_ready && rt.is_speaking() {
                        eprintln!(
                            "[NPC_AI] [{npc_id}] ON_HURT x{hits} skipped live interrupt (already speaking)"
                        );
                        continue;
                    }
                    if cur.text_providers().is_empty() {
                        eprintln!("[NPC_AI] [{npc_id}] ON_HURT x{hits} dropped: no text provider");
                        continue;
                    }
                    let Some(agent) = cur.agents.iter().find(|a| a.id == npc_id).cloned() else {
                        continue;
                    };
                    let tx = reaction_tx.clone();
                    let cache = cache_path.clone();
                    let health_c = Arc::clone(&key_health);
                    let id_c = npc_id.clone();
                    tokio::spawn(async move {
                        let res = brain_reply(&cur, &agent, &desc, None, &cache, Some(health_c)).await;
                        let _ = tx.send(ReactionMsg { npc_id: id_c, result: res }).await;
                    });
                    eprintln!("[NPC_AI] [{npc_id}] ON_HURT x{hits} coalesced -> text brain dispatched");
                }
            }
            Some(payload) = pump_hook_rx.recv() => {
                let hook_addr = parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
            }
            Some(inbound) = inbound_rx.recv() => {
                let Some(rt) = runtimes.get_mut(&inbound.npc_id) else {
                    continue;
                };
                let decoded = if inbound.is_opus {
                    #[cfg(feature = "opus")]
                    {
                        rt.opus_dec
                            .as_mut()
                            .is_some_and(|dec| dec.decode_frame(&inbound.audio, &mut rt.decode_buf))
                    }
                    #[cfg(not(feature = "opus"))]
                    {
                        false
                    }
                } else {
                    AdpcmState::decode_frame(&inbound.audio, &mut rt.decode_buf)
                };
                if !decoded || rt.decode_buf.is_empty() {
                    continue;
                }
                let npc_speaking = rt.is_speaking();
                let now_spk = Instant::now();
                let (voice_active, barge_in) =
                    rt.analyze_player_audio(&inbound.speaker_name, &rt.decode_buf.clone(), npc_speaking, now_spk);

                if barge_in {
                    eprintln!("[NPC_AI] [{}] barge-in by {}", rt.cfg.id, inbound.speaker_name);
                    if let Ok(mut q) = rt.playback.lock() {
                        q.interrupt_and_flush();
                    }
                    rt.active_voice_speaker = Some((inbound.speaker_name.clone(), now_spk));
                    rt.note_speaker(&inbound.speaker_name, now_spk, true);
                }

                let is_current_voice_speaker = rt
                    .active_voice_speaker
                    .as_ref()
                    .is_some_and(|(prev, _)| prev.eq_ignore_ascii_case(&inbound.speaker_name));

                if !voice_active {
                    // CRITICAL multi-player fix: ONLY the active speaker going silent
                    // may emit `AudioStreamEnd`! Another quiet player MUST NEVER chop
                    // the active speaker off after one word.
                    if is_current_voice_speaker {
                        rt.active_voice_speaker = None;
                        if rt.had_live_voice_tx {
                            rt.had_live_voice_tx = false;
                            if rt.session_ready {
                                if let Some(tx) = &rt.cmd_tx {
                                    let _ = tx.try_send(SessionCmd::AudioStreamEnd);
                                    rt.last_turn_end_at = Some(now_spk);
                                }
                            }
                        }
                    }
                    continue;
                }
                // While Chisa is actively speaking and the player has NOT crossed
                // the echo-proof barge-in gate, do NOT stream speaker bleed or
                // bystander noise to Gemini Live (prevents `server interrupted` loops).
                if npc_speaking && !barge_in {
                    continue;
                }
                // Brief 350ms turn hold only while another player is actively talking
                // (never locks other players out for 1.2s after a single frame).
                let locked_other = rt
                    .active_voice_speaker
                    .as_ref()
                    .is_some_and(|(prev, ts)| {
                        !prev.eq_ignore_ascii_case(&inbound.speaker_name)
                            && now_spk.duration_since(*ts) < Duration::from_millis(SPEAKER_HOLD_MS)
                    });
                if locked_other && !barge_in {
                    continue;
                }
                rt.active_voice_speaker = Some((inbound.speaker_name.clone(), now_spk));
                rt.last_activity = now_spk;
                rt.note_speaker(&inbound.speaker_name, now_spk, true);

                // Announce speaker identity to Gemini Live only when switching speakers
                // so Chisa knows WHO is talking when multiple players share the area.
                if rt.session_ready {
                    let changed_speaker = rt
                        .announced_voice_speaker
                        .as_ref()
                        .map(|p| !p.eq_ignore_ascii_case(&inbound.speaker_name))
                        .unwrap_or(true);
                    if changed_speaker {
                        rt.announced_voice_speaker = Some(inbound.speaker_name.clone());
                        eprintln!(
                            "[NPC_AI] [{}] active voice speaker -> {}",
                            rt.cfg.id, inbound.speaker_name
                        );
                    }
                }

                if rt.cfg.pumpkin_hook_enabled {
                    let allow = rt.last_look_hook.map(|t| t.elapsed() >= LOOK_AT_MIN_INTERVAL).unwrap_or(true);
                    if allow {
                        rt.last_look_hook = Some(Instant::now());
                        let hook_addr = parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                        let payload = build_look_at_hook_payload(
                            rt.cfg.effective_tag(),
                            &inbound.speaker_name,
                            inbound.speaker_pos,
                        );
                        send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
                    }
                }

                // Live audio path only when a healthy live_audio Gemini key is available.
                if rt.cmd_tx.is_none() {
                    if rt.backoff_until.map(|t| Instant::now() < t).unwrap_or(false) {
                        continue;
                    }
                    let slots = live_slots(watcher.current());
                    if slots.is_empty() {
                        if !warned_missing_key {
                            warned_missing_key = true;
                            eprintln!(
                                "[NPC_AI] WARN no live_audio Gemini API key configured (text_only providers still handle chat/hurt events)"
                            );
                        }
                        continue;
                    }
                    let now = Instant::now();
                    let picked = {
                        let mut g = key_health.lock().unwrap_or_else(|p| p.into_inner());
                        g.prune(now);
                        pick_healthy_live_slot(&slots, rt.live_slot, &g, now)
                    };
                    let Some((slot, provider, key)) = picked else {
                        if !warned_missing_key {
                            warned_missing_key = true;
                            eprintln!(
                                "[NPC_AI] WARN all live_audio keys are on cooldown ({}); text fallback remains active",
                                cooling_count_of(&key_health)
                            );
                        }
                        rt.backoff_until = Some(now + ERROR_BACKOFF);
                        continue;
                    };
                    warned_missing_key = false;
                    rt.live_slot = slot;
                    rt.active_key = Some((provider.effective_vendor().to_string(), key.clone()));
                    rt.active_provider = Some(provider.label());
                    rt.session_ready = false;
                    rt.connect_started = Some(now);
                    rt.push_decode_to_prebuffer();
                    let tx = spawn_gemini_session(
                        rt.cfg.id.clone(),
                        provider,
                        rt.cfg.clone(),
                        key,
                        watcher.current().web_search_enabled,
                        Arc::clone(&rt.playback),
                        event_tx.clone(),
                    );
                    rt.cmd_tx = Some(tx);
                } else if !rt.session_ready {
                    rt.push_decode_to_prebuffer();
                } else if let Some(tx) = &rt.cmd_tx {
                    if tx.try_send(SessionCmd::Audio16(rt.decode_buf.clone())).is_ok() {
                        rt.had_live_voice_tx = true;
                    }
                }
            }
            Some((npc_id, ev)) = event_rx.recv() => {
                let Some(rt) = runtimes.get_mut(&npc_id) else {
                    continue;
                };
                match ev {
                    SessionEvent::Ready => {
                        rt.session_ready = true;
                        rt.backoff_until = None;
                        rt.last_turn_end_at = None;
                        last_error.clear();
                        if let Some(started) = rt.connect_started.take() {
                            if let Some((vendor, key)) = &rt.active_key {
                                let ms = started.elapsed().as_secs_f64() * 1000.0;
                                if let Ok(mut g) = key_health.lock() {
                                    g.record_latency(vendor, key, ms);
                                }
                            }
                        }
                        eprintln!(
                            "[NPC_AI] [{npc_id}] Live session ready provider={} slot#{}",
                            rt.active_provider.as_deref().unwrap_or("?"),
                            rt.live_slot
                        );
                        let pre = rt.take_prebuffer();
                        if !pre.is_empty() {
                            if let Some(tx) = &rt.cmd_tx {
                                if tx.try_send(SessionCmd::Audio16(pre)).is_ok() {
                                    rt.had_live_voice_tx = true;
                                }
                            }
                        }
                        if let Some(turn) = rt.pending_live_turn.take() {
                            if let Some(tx) = &rt.cmd_tx {
                                let _ = tx.try_send(SessionCmd::TextTurn(turn));
                                eprintln!("[NPC_AI] [{npc_id}] flushed queued Live greeting turn");
                            }
                        }
                        write_status(
                            watcher.current(),
                            &runtimes,
                            &last_error,
                            cooling_count_of(&key_health),
                            &mut last_status_text,
                        );
                    }
                    SessionEvent::Pcm24 { generation, samples } => {
                        rt.last_activity = Instant::now();
                        if let Some(t0) = rt.last_turn_end_at.take() {
                            eprintln!(
                                "[NPC_AI] [{npc_id}] first_audio={}ms slot#{}",
                                t0.elapsed().as_millis(),
                                rt.live_slot
                            );
                        }
                        if let Ok(mut q) = rt.playback.lock() {
                            let _ = q.push_gemini_pcm24(generation, &samples);
                        }
                    }
                    SessionEvent::Interrupted => {
                        rt.transcript_buf.clear();
                        eprintln!("[NPC_AI] [{npc_id}] server interrupted playback queue");
                    }
                    SessionEvent::Transcript { text } => {
                        rt.transcript_buf.push_str(&text);
                        if rt.transcript_buf.len() > 2000 {
                            let excess = rt.transcript_buf.len() - 2000;
                            rt.transcript_buf.drain(..excess);
                        }
                    }
                    SessionEvent::TurnComplete => {
                        if let Ok(mut q) = rt.playback.lock() {
                            let g = q.generation();
                            let _ = q.flush_tail(g);
                        }
                        // Fix D: flush this turn's transcription once as chat
                        // subtitles for Java/Bedrock/other launchers.
                        let said: String =
                            std::mem::take(&mut rt.transcript_buf).split_whitespace().collect::<Vec<_>>().join(" ");
                        if !said.is_empty() {
                            let hook_addr =
                                parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                            let payload = json!({
                                "cmd": "say",
                                "tag": rt.cfg.effective_tag(),
                                "name": rt.cfg.name,
                                "message": said
                            });
                            send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
                        }
                    }
                    SessionEvent::Action { call_id, name, args } => {
                        if name == "web_search" {
                            // Objective 3: on-demand grounded lookup, answered
                            // back as toolResponse so Chisa speaks the result.
                            let query = args
                                .get("query")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if let Some(tx) = rt.cmd_tx.clone() {
                                let cfg_c = watcher.current().clone();
                                let cache = cache_path.clone();
                                let health_c = Arc::clone(&key_health);
                                let call_id_c = call_id.clone();
                                tokio::spawn(async move {
                                    let result = if query.is_empty() {
                                        "no query given".to_string()
                                    } else {
                                        grounded_web_search(
                                            &cfg_c,
                                            &query,
                                            &cache,
                                            Some(health_c),
                                        )
                                        .await
                                        .unwrap_or_else(|e| format!("search unavailable: {e}"))
                                    };
                                    let resp = json!({
                                        "toolResponse": {
                                            "functionResponses": [{
                                                "id": call_id_c,
                                                "name": "web_search",
                                                "response": {"result": result}
                                            }]
                                        }
                                    });
                                    let _ = tx.try_send(SessionCmd::ToolResponse(resp));
                                });
                            }
                        } else {
                            let hook_addr =
                                parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                            let result_str = if name == "npc_action" {
                                execute_live_action(
                                    hook_sock,
                                    hook_addr,
                                    &rt.cfg,
                                    &args,
                                    rt.last_speaker_name(),
                                )
                                .await
                                .unwrap_or_else(|| "ok".to_string())
                            } else {
                                "ok".to_string()
                            };
                            if let Some(tx) = &rt.cmd_tx {
                                let resp = json!({
                                    "toolResponse": {
                                        "functionResponses": [{
                                            "id": call_id,
                                            "name": name,
                                            "response": {"result": result_str}
                                        }]
                                    }
                                });
                                let _ = tx.try_send(SessionCmd::ToolResponse(resp));
                            }
                        }
                    }
                    SessionEvent::Closed { reason } => {
                        let failed_slot = rt.live_slot;
                        let failed_key = rt.active_key.take();
                        rt.active_provider = None;
                        rt.cmd_tx = None;
                        rt.session_ready = false;
                        rt.connect_started = None;
                        rt.had_live_voice_tx = false;
                        rt.last_turn_end_at = None;
                        if reason.contains("idle timeout") || reason.contains("disabled") || is_inactivity_close(&reason) {
                            rt.prebuffer.clear();
                        }
                        let slots = live_slots(watcher.current());
                        let next_slot = failed_slot.saturating_add(1);
                        rt.live_slot = next_slot;

                        if reason.contains("idle timeout") || reason.contains("disabled") {
                            eprintln!("[NPC_AI] [{npc_id}] session closed: {reason}");
                            rt.live_slot = failed_slot;
                        } else if is_inactivity_close(&reason) {
                            // Fix A: server-side inactivity close is a clean
                            // idle sleep — zero cooldown, zero error banner,
                            // same fastest slot reused on the next wake.
                            eprintln!(
                                "[NPC_AI] [{npc_id}] Live inactivity close (clean idle sleep, no cooldown): {reason}"
                            );
                            rt.live_slot = failed_slot;
                            rt.backoff_until = None;
                        } else if is_key_cooldown_error(&reason) {
                            let masked = failed_key
                                .as_ref()
                                .map(|(_, k)| mask_key_slot(failed_slot, k))
                                .unwrap_or_else(|| format!("slot#{failed_slot}"));
                            if let Some((vendor, key)) = &failed_key {
                                if let Ok(mut g) = key_health.lock() {
                                    g.mark_cooldown(
                                        vendor,
                                        key,
                                        Duration::from_secs(KEY_COOLDOWN_SECS),
                                    );
                                }
                            }
                            eprintln!(
                                "[NPC_AI] [{npc_id}] key {masked} placed on 30m cooldown ({reason}); failing over immediately"
                            );
                            let now = Instant::now();
                            let has_healthy = {
                                let g = key_health.lock().unwrap_or_else(|p| p.into_inner());
                                pick_healthy_live_slot(&slots, next_slot, &g, now).is_some()
                            };
                            if has_healthy {
                                // 0 s delay so the next healthy key takes over immediately!
                                rt.backoff_until = None;
                            } else {
                                rt.backoff_until = Some(now + ERROR_BACKOFF);
                            }
                            last_error = format!("{npc_id} {masked} cooldown 30m: {reason}");
                        } else if is_rate_limit_error(&reason) {
                            let masked = failed_key
                                .as_ref()
                                .map(|(_, k)| mask_key_slot(failed_slot, k))
                                .unwrap_or_else(|| format!("slot#{failed_slot}"));
                            if let Some((vendor, key)) = &failed_key {
                                if let Ok(mut g) = key_health.lock() {
                                    g.mark_cooldown(
                                        vendor,
                                        key,
                                        Duration::from_secs(RATE_LIMIT_COOLDOWN_SECS),
                                    );
                                }
                            }
                            eprintln!(
                                "[NPC_AI] [{npc_id}] key {masked} rate-limited (60s backoff, {reason}); failing over"
                            );
                            let now = Instant::now();
                            let has_healthy = {
                                let g = key_health.lock().unwrap_or_else(|p| p.into_inner());
                                pick_healthy_live_slot(&slots, next_slot, &g, now).is_some()
                            };
                            if has_healthy {
                                rt.backoff_until = None;
                            } else {
                                rt.backoff_until = Some(now + ERROR_BACKOFF);
                            }
                            last_error = format!("{npc_id} {masked} rate-limited 60s: {reason}");
                        } else if reason.contains("1011") {
                            let masked = failed_key
                                .as_ref()
                                .map(|(_, k)| mask_key_slot(failed_slot, k))
                                .unwrap_or_else(|| format!("slot#{failed_slot}"));
                            if let Some((vendor, key)) = &failed_key {
                                if let Ok(mut g) = key_health.lock() {
                                    g.mark_cooldown(
                                        vendor,
                                        key,
                                        Duration::from_secs(RATE_LIMIT_COOLDOWN_SECS),
                                    );
                                    g.record_latency(vendor, key, KEY_ERROR_LATENCY_PENALTY_MS);
                                }
                            }
                            eprintln!(
                                "[NPC_AI] [{npc_id}] key {masked} returned 1011 (60s cooldown + demoted); rotating immediately"
                            );
                            let now = Instant::now();
                            let has_healthy = {
                                let g = key_health.lock().unwrap_or_else(|p| p.into_inner());
                                pick_healthy_live_slot(&slots, next_slot, &g, now).is_some()
                            };
                            rt.backoff_until = if has_healthy {
                                None
                            } else {
                                Some(now + ERROR_BACKOFF)
                            };
                            last_error = format!("{npc_id} {masked} 1011 (60s cooldown): {reason}");
                        } else {
                            eprintln!("[NPC_AI] [{npc_id}] session closed: {reason}");
                            rt.backoff_until = Some(Instant::now() + ERROR_BACKOFF);
                            last_error = format!("{npc_id}: {reason}");
                        }
                        write_status(
                            watcher.current(),
                            &runtimes,
                            &last_error,
                            cooling_count_of(&key_health),
                            &mut last_status_text,
                        );
                    }
                }
            }
            Some(msg) = reaction_rx.recv() => {
                let agent = watcher.current().agents.iter().find(|a| a.id == msg.npc_id).cloned();
                match msg.result {
                    Ok((reply, provider)) => {
                        last_error.clear();
                        if let Some(agent) = &agent {
                            let hook_addr = parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                            push_reply_payloads(hook_sock, hook_addr, agent, &reply).await;
                            if let Some(rt) = runtimes.get_mut(&msg.npc_id) {
                                if rt.active_provider.is_none() {
                                    rt.active_provider = Some(provider);
                                }
                            }
                        }
                        write_status(
                            watcher.current(),
                            &runtimes,
                            &last_error,
                            cooling_count_of(&key_health),
                            &mut last_status_text,
                        );
                    }
                    Err(e) => {
                        eprintln!("[NPC_AI] [{}] text brain error: {e}", msg.npc_id);
                        last_error = format!("{}: {e}", msg.npc_id);
                        write_status(
                            watcher.current(),
                            &runtimes,
                            &last_error,
                            cooling_count_of(&key_health),
                            &mut last_status_text,
                        );
                    }
                }
            }
            res = async {
                match event_sock.as_ref() {
                    Some(s) => s.recv_from(&mut ev_buf).await,
                    None => std::future::pending().await,
                }
            } => {
                if let Ok((len, _peer)) = res {
                    if let Ok(ev) = serde_json::from_slice::<Value>(&ev_buf[..len]) {
                        let cur = watcher.current().clone();
                        let hook_addr = parse_hook_addr(&cur.pumpkin_hook_addr);
                        let (err, _spawned) = process_event(
                            &ev, &cur, &mut runtimes, &targets, &pump_agents, hook_sock, hook_addr, &reaction_tx, &event_tx, &cache_path, &key_health
                        ).await;
                        if !err.is_empty() {
                            eprintln!("[NPC_AI] {err}");
                        }
                        write_status(
                            &cur,
                            &runtimes,
                            &last_error,
                            cooling_count_of(&key_health),
                            &mut last_status_text,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_addr_allows_loopback_only() {
        assert!(parse_hook_addr("127.0.0.1:19150").is_some());
        assert!(parse_hook_addr("[::1]:19150").is_some());
        assert!(parse_hook_addr("0.0.0.0:19150").is_none());
        assert!(parse_hook_addr("192.168.1.5:19150").is_none());
        assert!(parse_hook_addr("").is_none());
    }

    #[test]
    fn hook_payloads_match_server_schema() {
        let pos = PlayerPos { x: 1.5, y: 64.0, z: 40.0, yaw_deg: 0.0, dim: 0 };
        let look = build_look_at_hook_payload("freedom_guide_npc", "SAYEM", pos);
        assert_eq!(look["cmd"], "look_at");
        assert_eq!(look["tag"], "freedom_guide_npc");
        assert_eq!(look["player"], "SAYEM");
        assert!(look.get("target").is_none());

        let swing = build_swing_hand_hook_payload("freedom_guide_npc");
        assert_eq!(swing["cmd"], "swing_hand");
        assert_eq!(swing["tag"], "freedom_guide_npc");
        assert_eq!(swing["hand"], "main");
    }

    #[test]
    fn status_json_reports_provider_and_mode() {
        let cfg = crate::npc_config::parse_config(
            r#"{"enabled":true,"agents":[{"id":"chisa","name":"Chisa","tag":"freedom_guide_npc"}]}"#,
        )
        .unwrap();
        let health = KeyHealth::default();
        let st = build_status_json(&cfg, &HashMap::new(), "none", 1, &health);
        assert_eq!(st["enabled"], true);
        assert_eq!(st["active_mode"], "text_only");
        assert_eq!(st["cooling_down_keys"], 1);
        assert!(st["providers"].as_array().unwrap().len() >= 2);
        assert!(st["slots"].as_array().is_some());
        assert!(st["active_slot"].is_null());
    }

    #[test]
    fn inactivity_1008_is_not_a_key_cooldown() {
        // Fix A: quiet-socket server close must never ban a healthy key.
        assert!(!is_key_cooldown_error(
            "server close 1008: Session closed due to client inactivity."
        ));
        assert!(!is_key_cooldown_error("server close 1008: idle timeout"));
        // Auth/billing-flavoured 1008 closes still cooldown.
        assert!(is_key_cooldown_error(
            "server close 1008: free tier is not available in this region"
        ));
        assert!(is_key_cooldown_error(
            "server close 1008: missing required authentication credential"
        ));
        assert!(is_rate_limit_error("HTTP 429 RESOURCE_EXHAUSTED"));
        assert!(!is_rate_limit_error("ws connect timeout"));
    }

    #[test]
    fn fastest_healthy_slot_wins_by_latency_ema() {
        let cfg = crate::npc_config::parse_config(
            r#"{"enabled":true,"providers":[{"priority":1,"mode":"live_audio","vendor":"gemini","api_keys":["keyA","keyB"]}],"agents":[{"id":"chisa","name":"Chisa"}]}"#,
        )
        .unwrap();
        let slots = live_slots(&cfg);
        let mut health = KeyHealth::default();
        health.record_latency("gemini", "keyA", 900.0);
        health.record_latency("gemini", "keyB", 150.0);
        let picked = pick_healthy_live_slot(&slots, 0, &health, Instant::now()).unwrap();
        assert_eq!(picked.0, 1);
        // EMA drift: B degrades, A recovers -> A becomes fastest again.
        health.record_latency("gemini", "keyB", 3000.0);
        health.record_latency("gemini", "keyA", 100.0);
        let picked = pick_healthy_live_slot(&slots, 0, &health, Instant::now()).unwrap();
        assert_eq!(picked.0, 0);
    }

    #[test]
    fn hurt_coalesce_window_holds_then_flushes() {
        let t0 = Instant::now();
        assert!(hurt_ready_to_flush(t0, t0));
        assert!(hurt_ready_to_flush(t0, t0 + Duration::from_millis(50)));
    }

    #[test]
    fn resolve_action_player_autofills_missing_or_pronoun() {
        let mut a = json!({"cmd": "follow"});
        resolve_action_player("follow", &mut a, Some("DON_GAMER"));
        assert_eq!(a["player"], "DON_GAMER");

        let mut b = json!({"cmd": "follow", "player": "me"});
        resolve_action_player("follow", &mut b, Some("DON_GAMER"));
        assert_eq!(b["player"], "DON_GAMER");

        let mut c = json!({"cmd": "follow", "player": "Ali"});
        resolve_action_player("follow", &mut c, Some("DON_GAMER"));
        assert_eq!(c["player"], "Ali");

        let mut d = json!({"cmd": "gesture", "gesture": "wave"});
        resolve_action_player("gesture", &mut d, Some("DON_GAMER"));
        assert!(d.get("player").is_none());
    }

    #[test]
    fn normalize_live_action_handles_guard_spawn_and_missing_coords() {
        let cfg = crate::npc_config::parse_config(
            r#"{"enabled":true,"agents":[{"id":"chisa","name":"Chisa","position":{"x":3.5,"y":65.0,"z":43.5,"dim":0}}]}"#,
        )
        .unwrap();
        let agent = &cfg.agents[0];

        let (c1, p1) = normalize_live_action("guard", &json!({"cmd":"guard"}), agent, None);
        assert_eq!(c1, "gesture");
        assert_eq!(p1["gesture"], "guard");

        let (cd, pd) = normalize_live_action("defend", &json!({"cmd":"defend"}), agent, None);
        assert_eq!(cd, "attack");
        assert_eq!(pd["player"], "mob");

        let (cw, _) = normalize_live_action("break_wood", &json!({"cmd":"break_wood"}), agent, None);
        assert_eq!(cw, "chop_tree");

        let (cb, pb) = normalize_live_action("build_house", &json!({"cmd":"build_house"}), agent, None);
        assert_eq!(cb, "build_blueprint");
        assert_eq!(pb["blueprint"]["kind"], "house");

        let (c2, p2) = normalize_live_action("go_spawn", &json!({"cmd":"go_spawn"}), agent, None);
        assert_eq!(c2, "move_to");
        assert_eq!(p2["x"], 3.5);
        assert_eq!(p2["y"], 65.0);
        assert_eq!(p2["z"], 43.5);

        let (c3, p3) = normalize_live_action("move_to", &json!({"cmd":"move_to"}), agent, None);
        assert_eq!(c3, "move_to");
        assert_eq!(p3["x"], 3.5);
        assert_eq!(p3["y"], 65.0);
        assert_eq!(p3["z"], 43.5);

        let (c4, p4) = normalize_live_action("move_to", &json!({"cmd":"move_to","x":10.0,"y":64.0,"z":20.0}), agent, None);
        assert_eq!(c4, "move_to");
        assert_eq!(p4["x"], 10.0);
        assert_eq!(p4["z"], 20.0);
    }

    #[test]
    fn key_cooldown_skips_1008_and_selects_next_healthy_key() {
        let cfg = crate::npc_config::parse_config(
            r#"{"enabled":true,"providers":[{"priority":1,"mode":"live_audio","vendor":"gemini","api_keys":["keyA","keyB"]}],"agents":[{"id":"chisa","name":"Chisa"}]}"#,
        )
        .unwrap();
        let slots = live_slots(&cfg);
        assert_eq!(slots.len(), 2);
        assert!(is_key_cooldown_error("server close 1008: billing required"));
        assert!(is_key_cooldown_error("HTTP 403 forbidden"));
        assert!(!is_key_cooldown_error("ws connect timeout"));

        let mut health = KeyHealth::default();
        health.mark_cooldown("gemini", "keyA", Duration::from_secs(KEY_COOLDOWN_SECS));
        let now = Instant::now();
        let picked = pick_healthy_live_slot(&slots, 0, &health, now).unwrap();
        assert_eq!(picked.0, 1);
        assert_eq!(picked.2, "keyB");
        assert_eq!(health.cooling_count(now), 1);
    }

    #[test]
    fn per_player_vad_prevents_silent_player_from_cutting_speaker() {
        let cfg = crate::npc_config::parse_config(
            r#"{"enabled":true,"agents":[{"id":"chisa","name":"Chisa","vad_threshold":0.02}]}"#,
        )
        .unwrap();
        let mut rt = NpcRuntime::new(cfg.agents[0].clone());
        let loud = vec![10_000i16; 320];
        let silence = vec![0i16; 320];
        let t0 = Instant::now();

        let (a1, _) = rt.analyze_player_audio("DON_GAMER", &loud, false, t0);
        assert!(a1);
        // Silent bystander packets must NOT eat DON_GAMER's hangover window.
        for i in 1..=20 {
            let (other_active, _) =
                rt.analyze_player_audio("suruj", &silence, false, t0 + Duration::from_millis(i * 10));
            assert!(!other_active);
        }
        // DON_GAMER's next brief pause frame must STILL remain active in hangover!
        let (still_active, _) =
            rt.analyze_player_audio("DON_GAMER", &silence, false, t0 + Duration::from_millis(220));
        assert!(still_active);
    }
}

//! In-process Gemini Live API AI NPC manager for `pumpkin-voice-relay`.
//!
//! Architecture (0% idle CPU, zero TPS impact on `pumpkin-server`):
//! - Runs on a dedicated lightweight thread with a `current_thread` Tokio runtime.
//! - Normal player-to-player PV01 UDP routing in `main.rs` never awaits or blocks;
//!   when no NPCs are enabled, `try_feed_audio` exits on a single relaxed atomic load.
//! - Opens a Gemini Live (`BidiGenerateContent`) WebSocket ONLY when a player inside
//!   an NPC's configured radius actually passes the VAD gate; auto-closes after
//!   `idle_timeout_secs` of silence to protect API quota.
//! - Streams 16 kHz PCM in and 24 kHz PCM out, smoothly downsampled to 16 kHz
//!   IMA-ADPCM in 20 ms paced frames broadcast directly over the cloned PV01 UDP
//!   socket with 3D proximity attenuation from the NPC's coordinates.
//! - Sends fire-and-forget local UDP notifications to Pumpkin's NPC Control Hook
//!   (`127.0.0.1:19150` by default) so the NPC looks at the speaker and animates.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use pumpkin_voice_core::codec::AdpcmState;
use pumpkin_voice_core::protocol::encode_audio_down;
use pumpkin_voice_core::spatial::{compute_spatial, PlayerPos};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::npc_audio::{PlaybackQueue, VadDetector};
use crate::npc_config::{ConfigWatcher, NpcAiConfig, NpcEntry};
use crate::npc_gemini::{spawn_gemini_session, SessionCmd, SessionEvent};

const INBOUND_CHANNEL_CAP: usize = 96;
const FRAME_INTERVAL_MS: u64 = 20;
const RELOAD_POLL_SECS: u64 = 3;
/// Keep ~480 ms (24 frames) of opening speech while connecting to Gemini Live WS.
const PREBUFFER_MAX_SAMPLES: usize = 16_000 / 2;
const ERROR_BACKOFF: Duration = Duration::from_secs(5);
const LOOK_AT_MIN_INTERVAL: Duration = Duration::from_millis(500);
const ANIMATE_MIN_INTERVAL: Duration = Duration::from_millis(700);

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
    adpcm: Vec<u8>,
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
    /// Creates a disabled no-op handle (used if cloning the UDP socket ever fails).
    pub fn disabled() -> Self {
        let (tx, _rx) = mpsc::channel(1);
        Self {
            any_enabled: Arc::new(AtomicBool::new(false)),
            targets: Arc::new(RwLock::new(Vec::new())),
            listeners: Arc::new(RwLock::new(Vec::new())),
            inbound_tx: tx,
        }
    }

    /// Spawns the dedicated lightweight AI NPC worker thread.
    pub fn spawn(config_path: PathBuf, udp_socket: UdpSocket) -> Self {
        // Use ring (pure C/asm, clean ARMv7 NDK cross-compile) instead of aws-lc-rs.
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

    /// Refreshes the listener snapshot used by the 20 ms NPC audio broadcaster.
    pub fn update_listeners(&self, snapshot: Vec<ListenerSnapshot>) {
        if let Ok(mut guard) = self.listeners.write() {
            *guard = snapshot;
        }
    }

    /// Non-blocking proximity filter + handoff to the AI NPC worker.
    /// Zero overhead when `npc_ai.json` is missing or disabled.
    pub fn try_feed_audio(
        &self,
        speaker_name: &str,
        room: &str,
        speaker_pos: PlayerPos,
        adpcm: &[u8],
    ) {
        if !self.any_enabled.load(Ordering::Relaxed) || adpcm.is_empty() {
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
                adpcm: adpcm.to_vec(),
            });
        }
    }
}

struct NpcRuntime {
    cfg: NpcEntry,
    vad: VadDetector,
    playback: Arc<Mutex<PlaybackQueue>>,
    cmd_tx: Option<mpsc::Sender<SessionCmd>>,
    session_ready: bool,
    prebuffer: VecDeque<i16>,
    last_activity: Instant,
    last_look_hook: Option<Instant>,
    last_anim_hook: Option<Instant>,
    backoff_until: Option<Instant>,
    decode_buf: Vec<i16>,
}

impl NpcRuntime {
    fn new(cfg: NpcEntry) -> Self {
        let vad = VadDetector::new(
            cfg.effective_vad_threshold(),
            cfg.effective_barge_in_threshold(),
        );
        Self {
            cfg,
            vad,
            playback: Arc::new(Mutex::new(PlaybackQueue::new())),
            cmd_tx: None,
            session_ready: false,
            prebuffer: VecDeque::with_capacity(PREBUFFER_MAX_SAMPLES),
            last_activity: Instant::now(),
            last_look_hook: None,
            last_anim_hook: None,
            backoff_until: None,
            decode_buf: Vec::with_capacity(320),
        }
    }

    fn update_cfg(&mut self, cfg: NpcEntry) {
        self.vad
            .update_thresholds(cfg.effective_vad_threshold(), cfg.effective_barge_in_threshold());
        self.cfg = cfg;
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

/// Sends a fire-and-forget local UDP JSON notification to Pumpkin's NPC Control Hook.
fn send_pumpkin_hook(hook_sock: Option<&UdpSocket>, addr: Option<SocketAddr>, payload: &Value) {
    let (Some(sock), Some(dst)) = (hook_sock, addr) else {
        return;
    };
    if let Ok(bytes) = serde_json::to_vec(payload) {
        let _ = sock.send_to(&bytes, dst);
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

fn broadcast_npc_frame(
    udp_socket: &UdpSocket,
    listeners: &Arc<RwLock<Vec<ListenerSnapshot>>>,
    npc: &NpcEntry,
    seq: u32,
    adpcm: &[u8],
    send_buf: &mut Vec<u8>,
) {
    let npc_pos = npc.position.to_player_pos();
    let range = npc.voice_range();
    let Ok(guard) = listeners.read() else {
        return;
    };
    for l in guard.iter() {
        if l.room != npc.room || !l.has_pos {
            continue;
        }
        let (gain, pan, dist) = compute_spatial(npc_pos, l.pos, range);
        if gain <= 0.005 {
            continue;
        }
        encode_audio_down(send_buf, seq, gain, pan, dist, 0, &npc.name, adpcm);
        let _ = udp_socket.send_to(send_buf, l.addr);
    }
}

fn apply_config_to_runtimes(
    cfg: &NpcAiConfig,
    runtimes: &mut HashMap<String, NpcRuntime>,
    any_enabled: &AtomicBool,
    targets: &RwLock<Vec<NpcSpatialTarget>>,
) {
    let active = cfg.active_npcs();
    let mut keep = HashSet::with_capacity(active.len());
    let mut new_targets = Vec::with_capacity(active.len());

    for entry in active {
        let id = entry.id.trim().to_string();
        keep.insert(id.clone());
        let r = entry.effective_radius();
        new_targets.push(NpcSpatialTarget {
            id: id.clone(),
            room: entry.room.clone(),
            pos: entry.position.to_player_pos(),
            radius_sq: r * r,
        });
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

    if let Ok(mut guard) = targets.write() {
        *guard = new_targets;
    }
    any_enabled.store(!runtimes.is_empty(), Ordering::Relaxed);
}

async fn run_npc_manager(
    config_path: PathBuf,
    udp_socket: UdpSocket,
    any_enabled: Arc<AtomicBool>,
    targets: Arc<RwLock<Vec<NpcSpatialTarget>>>,
    listeners: Arc<RwLock<Vec<ListenerSnapshot>>>,
    mut inbound_rx: mpsc::Receiver<InboundAudio>,
) {
    let hook_sock = UdpSocket::bind("127.0.0.1:0").ok();
    let mut watcher = ConfigWatcher::new(config_path);
    let mut runtimes: HashMap<String, NpcRuntime> = HashMap::new();
    let mut warned_missing_key = false;
    let (event_tx, mut event_rx) = mpsc::channel::<(String, SessionEvent)>(128);
    let mut send_buf = Vec::with_capacity(512);

    // Initial config load (silent when file is absent).
    match watcher.poll_reload() {
        Ok(Some(cfg)) => {
            apply_config_to_runtimes(&cfg, &mut runtimes, &any_enabled, &targets);
            eprintln!(
                "[NPC_AI] loaded {} enabled={} npcs={} key_source={} model={} hook={}",
                watcher.path().display(),
                cfg.enabled,
                runtimes.len(),
                cfg.api_key_source_label(),
                cfg.normalized_model(),
                cfg.pumpkin_hook_addr
            );
        }
        Ok(None) => {}
        Err(e) => eprintln!("[NPC_AI] WARN {e}"),
    }

    let mut reload_tick = tokio::time::interval(Duration::from_secs(RELOAD_POLL_SECS));
    reload_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pace_tick = tokio::time::interval(Duration::from_millis(FRAME_INTERVAL_MS));
    pace_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut any_playing = false;

    loop {
        tokio::select! {
            _ = reload_tick.tick() => {
                match watcher.poll_reload() {
                    Ok(Some(cfg)) => {
                        warned_missing_key = false;
                        apply_config_to_runtimes(&cfg, &mut runtimes, &any_enabled, &targets);
                        eprintln!(
                            "[NPC_AI] reloaded {} enabled={} npcs={} key_source={} model={}",
                            watcher.path().display(),
                            cfg.enabled,
                            runtimes.len(),
                            cfg.api_key_source_label(),
                            cfg.normalized_model()
                        );
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("[NPC_AI] WARN hot-reload kept previous config: {e}"),
                }

                // Quota-safe auto-close for idle Gemini Live sessions.
                let timeout = Duration::from_secs(watcher.current().effective_idle_timeout_secs());
                for (id, rt) in runtimes.iter_mut() {
                    if rt.cmd_tx.is_some() && !rt.is_speaking() && rt.last_activity.elapsed() >= timeout {
                        eprintln!("[NPC_AI] [{id}] closing idle Gemini Live session after {}s", timeout.as_secs());
                        rt.close_session();
                    }
                }
            }
            Some(inbound) = inbound_rx.recv() => {
                let Some(rt) = runtimes.get_mut(&inbound.npc_id) else {
                    continue;
                };
                if !AdpcmState::decode_frame(&inbound.adpcm, &mut rt.decode_buf) || rt.decode_buf.is_empty() {
                    continue;
                }
                let npc_speaking = rt.is_speaking();
                let (voice_active, barge_in) = rt.vad.analyze(&rt.decode_buf, npc_speaking);

                if barge_in {
                    eprintln!("[NPC_AI] [{}] barge-in by {}", rt.cfg.id, inbound.speaker_name);
                    if let Ok(mut q) = rt.playback.lock() {
                        q.interrupt_and_flush();
                    }
                }

                if !voice_active {
                    continue;
                }
                rt.last_activity = Instant::now();

                // Fire-and-forget look_at hook (throttled so server never gets spammed).
                if rt.cfg.pumpkin_hook_enabled {
                    let allow = rt
                        .last_look_hook
                        .map(|t| t.elapsed() >= LOOK_AT_MIN_INTERVAL)
                        .unwrap_or(true);
                    if allow {
                        rt.last_look_hook = Some(Instant::now());
                        let hook_addr = parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                        let payload = build_look_at_hook_payload(
                            rt.cfg.effective_tag(),
                            &inbound.speaker_name,
                            inbound.speaker_pos,
                        );
                        send_pumpkin_hook(hook_sock.as_ref(), hook_addr, &payload);
                    }
                }

                // Lazily open Gemini Live WebSocket only when a nearby player actually speaks.
                if rt.cmd_tx.is_none() {
                    if rt.backoff_until.map(|t| Instant::now() < t).unwrap_or(false) {
                        continue;
                    }
                    let Some(api_key) = watcher.current().resolve_api_key() else {
                        if !warned_missing_key {
                            warned_missing_key = true;
                            eprintln!(
                                "[NPC_AI] WARN Gemini API key missing (env={} or npc_ai.json api_key); normal voice chat unaffected",
                                watcher.current().api_key_env
                            );
                        }
                        continue;
                    };
                    warned_missing_key = false;
                    rt.session_ready = false;
                    rt.push_decode_to_prebuffer();
                    let tx = spawn_gemini_session(
                        rt.cfg.id.clone(),
                        watcher.current().clone(),
                        rt.cfg.clone(),
                        api_key,
                        Arc::clone(&rt.playback),
                        event_tx.clone(),
                    );
                    rt.cmd_tx = Some(tx);
                } else if !rt.session_ready {
                    rt.push_decode_to_prebuffer();
                } else if let Some(tx) = &rt.cmd_tx {
                    let _ = tx.try_send(SessionCmd::Audio16(rt.decode_buf.clone()));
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
                        eprintln!("[NPC_AI] [{npc_id}] Gemini Live session ready");
                        let pre = rt.take_prebuffer();
                        if !pre.is_empty() {
                            if let Some(tx) = &rt.cmd_tx {
                                let _ = tx.try_send(SessionCmd::Audio16(pre));
                            }
                        }
                    }
                    SessionEvent::Pcm24 { generation, samples } => {
                        rt.last_activity = Instant::now();
                        if let Ok(mut q) = rt.playback.lock() {
                            if q.push_gemini_pcm24(generation, &samples) > 0 {
                                any_playing = true;
                            }
                        }
                    }
                    SessionEvent::Interrupted => {
                        eprintln!("[NPC_AI] [{npc_id}] server interrupted playback queue");
                    }
                    SessionEvent::TurnComplete => {
                        if let Ok(mut q) = rt.playback.lock() {
                            let g = q.generation();
                            if q.flush_tail(g) > 0 {
                                any_playing = true;
                            }
                        }
                    }
                    SessionEvent::Closed { reason } => {
                        eprintln!("[NPC_AI] [{npc_id}] session closed: {reason}");
                        rt.cmd_tx = None;
                        rt.session_ready = false;
                        rt.prebuffer.clear();
                        if !reason.contains("idle timeout") && !reason.contains("disabled") {
                            rt.backoff_until = Some(Instant::now() + ERROR_BACKOFF);
                        }
                    }
                }
            }
            _ = pace_tick.tick(), if any_playing => {
                // Only wakes while at least one NPC has queued 20 ms frames (0% idle CPU).
                let hook_addr = parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                let mut still_playing = false;
                for rt in runtimes.values_mut() {
                    let (next_frame, has_more) = match rt.playback.lock() {
                        Ok(mut q) => (q.pop_frame(), !q.is_empty()),
                        Err(_) => (None, false),
                    };
                    if has_more {
                        still_playing = true;
                    }
                    let Some((seq, adpcm)) = next_frame else {
                        continue;
                    };
                    rt.last_activity = Instant::now();
                    broadcast_npc_frame(&udp_socket, &listeners, &rt.cfg, seq, &adpcm, &mut send_buf);

                    if rt.cfg.pumpkin_hook_enabled {
                        let allow = rt
                            .last_anim_hook
                            .map(|t| t.elapsed() >= ANIMATE_MIN_INTERVAL)
                            .unwrap_or(true);
                        if allow {
                            rt.last_anim_hook = Some(Instant::now());
                            let payload = build_swing_hand_hook_payload(rt.cfg.effective_tag());
                            send_pumpkin_hook(hook_sock.as_ref(), hook_addr, &payload);
                        }
                    }
                }
                any_playing = still_playing;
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
        assert!(swing.get("target").is_none());
    }
}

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
    ConfigWatcher, NpcAiConfig, NpcEntry, ProviderConfig, disable_config_file, now_epoch,
    sibling_path, write_status_atomic,
};
use crate::npc_gemini::{SessionCmd, SessionEvent, spawn_gemini_session};
use crate::npc_text::{BrainReply, brain_reply, plan_blueprint};

const INBOUND_CHANNEL_CAP: usize = 96;
const FRAME_INTERVAL_MS: u64 = 20;
const RELOAD_POLL_SECS: u64 = 3;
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
    live_slot: usize,
    active_provider: Option<String>,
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
            live_slot: 0,
            active_provider: None,
        }
    }

    fn update_cfg(&mut self, cfg: NpcEntry) {
        self.vad.update_thresholds(
            cfg.effective_vad_threshold(),
            cfg.effective_barge_in_threshold(),
        );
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

fn build_status_json(
    cfg: &NpcAiConfig,
    runtimes: &HashMap<String, NpcRuntime>,
    last_error: &str,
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
    json!({
        "updated_at": now_epoch(),
        "enabled": cfg.is_effectively_enabled(),
        "auto_off_at_epoch": cfg.auto_off_at_epoch,
        "agents_online": runtimes.len(),
        "active_provider": active_provider,
        "active_mode": active_mode,
        "last_error": last_error,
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
        let allowed = matches!(
            cmd.as_str(),
            "follow"
                | "look_at"
                | "stop"
                | "attack"
                | "status"
                | "move_to"
                | "mine_block"
                | "place_block"
                | "craft_item"
                | "eat_or_use"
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

async fn execute_live_action(
    hook_sock: Option<&tokio::net::UdpSocket>,
    hook_addr: Option<SocketAddr>,
    agent: &NpcEntry,
    args: &Value,
) {
    let Some(cmd) = args.get("cmd").and_then(Value::as_str) else {
        return;
    };
    let cmd = cmd.trim().to_ascii_lowercase();
    if !agent.free_will_actions
        && !matches!(cmd.as_str(), "look_at" | "status" | "stop")
    {
        return;
    }
    let mut payload = args.clone();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("cmd".into(), json!(cmd));
        obj.insert("tag".into(), json!(agent.effective_tag()));
        obj.insert("name".into(), json!(agent.name));
    }
    send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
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
    hook_sock: Option<&tokio::net::UdpSocket>,
    hook_addr: Option<SocketAddr>,
    reaction_tx: &mpsc::Sender<ReactionMsg>,
    cache_path: &Path,
) -> (String, bool) {
    // Log server ACK replies when ok==false so hook failures are never silent.
    if let Some(cmd) = ev.get("cmd").and_then(Value::as_str) {
        if ev.get("ok").and_then(Value::as_bool) == Some(false) {
            let err = ev.get("error").and_then(Value::as_str).unwrap_or("unknown");
            return (format!("hook ACK cmd={cmd} failed: {err}"), false);
        }
        return (String::new(), false);
    }
    let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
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
        "ON_DEATH" => {
            rt.close_session();
            rt.live_slot = 0;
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
            let desc = format!(
                "Body event ON_HURT: player {attacker} hit you with {weapon} for {damage:.1} damage ({dir}). Your remaining HP is {hp}. React freely in your own words. Decide if you want to fight back, step back, or forgive."
            );
            if rt.session_ready {
                if let Some(tx) = &rt.cmd_tx {
                    let _ = tx.try_send(SessionCmd::TextTurn(desc));
                    return (
                        format!("[{npc_id}] event ON_HURT by {attacker} ({damage:.1} dmg, hp={hp}) -> live turn sent"),
                        false,
                    );
                }
            }
            if cfg.text_providers().is_empty() {
                return (
                    format!("[{npc_id}] event ON_HURT by {attacker} dropped: no text_only provider configured"),
                    false,
                );
            }
            let tx = reaction_tx.clone();
            let cfg_c = cfg.clone();
            let agent_c = agent.clone();
            let cache = cache_path.to_path_buf();
            let id_c = npc_id.clone();
            tokio::spawn(async move {
                let res = brain_reply(&cfg_c, &agent_c, &desc, None, &cache).await;
                let _ = tx.send(ReactionMsg { npc_id: id_c, result: res }).await;
            });
            (
                format!("[{npc_id}] event ON_HURT by {attacker} ({damage:.1} dmg, hp={hp}) -> text brain dispatched"),
                true,
            )
        }
        "ON_CHAT" => {
            let player = ev.get("player").and_then(Value::as_str).unwrap_or("Player");
            let message = ev.get("message").and_then(Value::as_str).unwrap_or("").trim();
            if message.is_empty() || player.eq_ignore_ascii_case(&agent.name) {
                return (String::new(), false);
            }
            let px = ev.get("x").and_then(Value::as_f64).unwrap_or(f64::from(agent.position.x));
            let py = ev.get("y").and_then(Value::as_f64).unwrap_or(f64::from(agent.position.y));
            let pz = ev.get("z").and_then(Value::as_f64).unwrap_or(f64::from(agent.position.z));
            let dx = px - f64::from(agent.position.x);
            let dy = py - f64::from(agent.position.y);
            let dz = pz - f64::from(agent.position.z);
            let radius = f64::from(agent.effective_radius());
            if dx * dx + dy * dy + dz * dz > radius * radius * 4.0 {
                return (
                    format!("[{npc_id}] event ON_CHAT from {player} ignored (out of range)"),
                    false,
                );
            }
            let lc = message.to_ascii_lowercase();
            let addressed = lc.contains(&agent.name.to_ascii_lowercase())
                || lc.contains(&agent.id.to_ascii_lowercase())
                || lc.starts_with("!ai");
            let live_ready = rt.session_ready && rt.cmd_tx.is_some();
            if live_ready && !addressed && !crate::npc_text::asks_for_blueprint(message) {
                // Live audio handles spoken conversation; chat is handled when addressed.
                return (String::new(), false);
            }
            rt.last_activity = Instant::now();
            let wants_build = crate::npc_text::asks_for_blueprint(message);
            let searchable = cfg.web_search_enabled
                && crate::npc_text::is_question_for_search(message);
            let desc = format!(
                "Nearby player {player} said in chat: \"{message}\". Reply in your own words and choose any actions you freely want."
            );
            if wants_build && !cfg.text_providers().is_empty() {
                let tx = reaction_tx.clone();
                let cfg_c = cfg.clone();
                let agent_c = agent.clone();
                let msg_c = message.to_string();
                let id_c = npc_id.clone();
                tokio::spawn(async move {
                    let res = plan_blueprint(&cfg_c, &agent_c, &msg_c).await;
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
                        format!("[{npc_id}] event ON_CHAT from {player} -> live turn sent"),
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
            tokio::spawn(async move {
                let res = brain_reply(&cfg_c, &agent_c, &desc, search_q.as_deref(), &cache).await;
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
    let mut watcher = ConfigWatcher::new(config_path.clone());
    let mut runtimes: HashMap<String, NpcRuntime> = HashMap::new();
    let mut warned_missing_key = false;
    let (event_tx, mut event_rx) = mpsc::channel::<(String, SessionEvent)>(128);
    let (reaction_tx, mut reaction_rx) = mpsc::channel::<ReactionMsg>(16);
    let mut send_buf = Vec::with_capacity(512);
    let mut last_error = String::new();
    let mut last_status_text = String::new();
    let mut auto_off_done = false;
    let mut subscribed = false;
    let mut ev_buf = [0u8; 4096];

    let write_status = |cfg: &NpcAiConfig,
                        runtimes: &HashMap<String, NpcRuntime>,
                        last_error: &str,
                        last_text: &mut String| {
        let val = build_status_json(cfg, runtimes, last_error);
        if let Ok(text) = serde_json::to_string(&val) {
            if text != *last_text {
                *last_text = text;
                write_status_atomic(&status_path, &val);
            }
        }
    };

    match watcher.poll_reload() {
        Ok(Some(cfg)) => {
            apply_config_to_runtimes(&cfg, &mut runtimes, &any_enabled, &targets);
            eprintln!(
                "[NPC_AI] loaded {} enabled={} agents={} keys={} {} hook={}",
                watcher.path().display(),
                cfg.is_effectively_enabled(),
                runtimes.len(),
                cfg.api_key_source_label(),
                cfg.provider_summary(),
                cfg.pumpkin_hook_addr
            );
            write_status(&cfg, &runtimes, &last_error, &mut last_status_text);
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
    let mut pace_tick = tokio::time::interval(Duration::from_millis(FRAME_INTERVAL_MS));
    pace_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut any_playing = false;

    loop {
        tokio::select! {
            _ = reload_tick.tick() => {
                match watcher.poll_reload() {
                    Ok(Some(cfg)) => {
                        warned_missing_key = false;
                        auto_off_done = false;
                        apply_config_to_runtimes(&cfg, &mut runtimes, &any_enabled, &targets);
                        eprintln!(
                            "[NPC_AI] reloaded {} enabled={} agents={} keys={} {}",
                            watcher.path().display(),
                            cfg.is_effectively_enabled(),
                            runtimes.len(),
                            cfg.api_key_source_label(),
                            cfg.provider_summary()
                        );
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
                    apply_config_to_runtimes(&off, &mut runtimes, &any_enabled, &targets);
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
                write_status(watcher.current(), &runtimes, &last_error, &mut last_status_text);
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

                // Live audio path only when a live_audio Gemini provider has keys.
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
                    warned_missing_key = false;
                    let slot = rt.live_slot % slots.len();
                    rt.live_slot = slot;
                    let (provider, key) = slots[slot].clone();
                    rt.active_provider = Some(provider.label());
                    rt.session_ready = false;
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
                        last_error.clear();
                        eprintln!(
                            "[NPC_AI] [{npc_id}] Live session ready provider={}",
                            rt.active_provider.as_deref().unwrap_or("?")
                        );
                        let pre = rt.take_prebuffer();
                        if !pre.is_empty() {
                            if let Some(tx) = &rt.cmd_tx {
                                let _ = tx.try_send(SessionCmd::Audio16(pre));
                            }
                        }
                        write_status(watcher.current(), &runtimes, &last_error, &mut last_status_text);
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
                    SessionEvent::Action { call_id, name, args } => {
                        let hook_addr = parse_hook_addr(&watcher.current().pumpkin_hook_addr);
                        if name == "npc_action" {
                            execute_live_action(hook_sock, hook_addr, &rt.cfg, &args).await;
                        }
                        if let Some(tx) = &rt.cmd_tx {
                            let resp = json!({
                                "toolResponse": {
                                    "functionResponses": [{
                                        "id": call_id,
                                        "name": name,
                                        "response": {"result": "ok"}
                                    }]
                                }
                            });
                            let _ = tx.try_send(SessionCmd::ToolResponse(resp));
                        }
                    }
                    SessionEvent::Closed { reason } => {
                        eprintln!("[NPC_AI] [{npc_id}] session closed: {reason}");
                        // Advance key/provider slot for seamless failover on real errors.
                        rt.live_slot = rt.live_slot.saturating_add(1);
                        rt.active_provider = None;
                        rt.cmd_tx = None;
                        rt.session_ready = false;
                        rt.prebuffer.clear();
                        if !reason.contains("idle timeout") && !reason.contains("disabled") {
                            rt.backoff_until = Some(Instant::now() + ERROR_BACKOFF);
                            last_error = format!("{npc_id}: {reason}");
                        }
                        write_status(watcher.current(), &runtimes, &last_error, &mut last_status_text);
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
                        write_status(watcher.current(), &runtimes, &last_error, &mut last_status_text);
                    }
                    Err(e) => {
                        eprintln!("[NPC_AI] [{}] text brain error: {e}", msg.npc_id);
                        last_error = format!("{}: {e}", msg.npc_id);
                        write_status(watcher.current(), &runtimes, &last_error, &mut last_status_text);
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
                            &ev, &cur, &mut runtimes, hook_sock, hook_addr, &reaction_tx, &cache_path
                        ).await;
                        if !err.is_empty() {
                            eprintln!("[NPC_AI] {err}");
                        }
                        write_status(&cur, &runtimes, &last_error, &mut last_status_text);
                    }
                }
            }
            _ = pace_tick.tick(), if any_playing => {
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
                        let allow = rt.last_anim_hook.map(|t| t.elapsed() >= ANIMATE_MIN_INTERVAL).unwrap_or(true);
                        if allow {
                            rt.last_anim_hook = Some(Instant::now());
                            let payload = build_swing_hand_hook_payload(rt.cfg.effective_tag());
                            send_pumpkin_hook(hook_sock, hook_addr, &payload).await;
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
    }

    #[test]
    fn status_json_reports_provider_and_mode() {
        let cfg = crate::npc_config::parse_config(
            r#"{"enabled":true,"agents":[{"id":"chisa","name":"Chisa","tag":"freedom_guide_npc"}]}"#,
        )
        .unwrap();
        let st = build_status_json(&cfg, &HashMap::new(), "none");
        assert_eq!(st["enabled"], true);
        assert_eq!(st["active_mode"], "text_only");
        assert!(st["providers"].as_array().unwrap().len() >= 2);
    }
}

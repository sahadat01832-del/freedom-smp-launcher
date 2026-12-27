//! Native Desktop 3D & Team Voice Engine (`PV01` UDP + `cpal` 0.16).
//!
//! Connects to `pumpkin-voice-relay` with strict `server_id` room isolation so PC and
//! Android Freedom Launcher players talk seamlessly together:
//! - Mode A (`freedom_smp`): pairs via `PKT_PAIR_REQ (0x01)` using `freedomsmp:voice_auth`
//!   code, then authenticates with `PKT_AUTH (0x03)`.
//! - Mode B/C (external servers): joins isolated room via `PKT_EXT_JOIN (0x70)` and sends
//!   `PKT_EXT_POS (0x72)` every 200 ms so rooms NEVER mix across servers.
//!
//! Codec matches `pumpkin-voice-core/src/codec.rs` 1-to-1 (IMA-ADPCM 16 kHz / 320 samples).

use std::collections::VecDeque;
use std::net::UdpSocket;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

pub const MAGIC: [u8; 4] = *b"PV01";
pub const PKT_PAIR_REQ: u8 = 0x01;
pub const PKT_PAIR_OK: u8 = 0x02;
pub const PKT_AUTH: u8 = 0x03;
pub const PKT_AUTH_OK: u8 = 0x04;
pub const PKT_AUDIO_UP: u8 = 0x10;
pub const PKT_AUDIO_DOWN: u8 = 0x11;
pub const PKT_TEAM_SET: u8 = 0x20;
pub const PKT_PING: u8 = 0x40;
pub const PKT_ROSTER: u8 = 0x41;
pub const PKT_EXT_JOIN: u8 = 0x70;
pub const PKT_EXT_OK: u8 = 0x71;
pub const PKT_EXT_POS: u8 = 0x72;

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_SAMPLES: usize = 320; // 20 ms at 16 kHz

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Clone, Debug, Default)]
pub struct AdpcmState {
    pub predictor: i32,
    pub index: i32,
}

impl AdpcmState {
    pub fn encode_frame(&mut self, pcm: &[i16], out: &mut Vec<u8>) {
        out.clear();
        out.reserve(4 + pcm.len().div_ceil(2));
        let pred = self.predictor.clamp(-32768, 32767) as i16;
        let idx = self.index.clamp(0, 88) as u8;
        out.extend_from_slice(&pred.to_le_bytes());
        out.push(idx);
        out.push(0);
        let mut high = false;
        let mut cur = 0u8;
        for &sample in pcm {
            let nibble = self.encode_sample(sample);
            if !high {
                cur = nibble & 0x0F;
                high = true;
            } else {
                cur |= (nibble & 0x0F) << 4;
                out.push(cur);
                high = false;
            }
        }
        if high {
            out.push(cur);
        }
    }

    pub fn decode_frame(data: &[u8], out: &mut Vec<i16>) -> bool {
        if data.len() < 4 {
            return false;
        }
        let mut state = AdpcmState {
            predictor: i16::from_le_bytes([data[0], data[1]]) as i32,
            index: (data[2] as i32).clamp(0, 88),
        };
        out.clear();
        out.reserve((data.len() - 4) * 2);
        for &b in &data[4..] {
            out.push(state.decode_nibble(b & 0x0F));
            out.push(state.decode_nibble((b >> 4) & 0x0F));
        }
        true
    }

    fn encode_sample(&mut self, sample: i16) -> u8 {
        let step = STEP_TABLE[self.index as usize];
        let mut diff = sample as i32 - self.predictor;
        let mut nibble = 0u8;
        if diff < 0 {
            nibble = 8;
            diff = -diff;
        }
        let mut vpdiff = step >> 3;
        if diff >= step {
            nibble |= 4;
            diff -= step;
            vpdiff += step;
        }
        if diff >= (step >> 1) {
            nibble |= 2;
            diff -= step >> 1;
            vpdiff += step >> 1;
        }
        if diff >= (step >> 2) {
            nibble |= 1;
            vpdiff += step >> 2;
        }
        self.predictor = if (nibble & 8) != 0 {
            self.predictor - vpdiff
        } else {
            self.predictor + vpdiff
        }
        .clamp(-32768, 32767);
        self.index = (self.index + INDEX_TABLE[nibble as usize]).clamp(0, 88);
        nibble
    }

    fn decode_nibble(&mut self, nibble: u8) -> i16 {
        let step = STEP_TABLE[self.index as usize];
        let mut vpdiff = step >> 3;
        if (nibble & 4) != 0 {
            vpdiff += step;
        }
        if (nibble & 2) != 0 {
            vpdiff += step >> 1;
        }
        if (nibble & 1) != 0 {
            vpdiff += step >> 2;
        }
        self.predictor = if (nibble & 8) != 0 {
            self.predictor - vpdiff
        } else {
            self.predictor + vpdiff
        }
        .clamp(-32768, 32767);
        self.index = (self.index + INDEX_TABLE[nibble as usize]).clamp(0, 88);
        self.predictor as i16
    }
}

#[derive(Clone, Debug)]
pub struct RosterEntry {
    pub name: String,
    pub flags: u8,
    pub team: String,
}

#[derive(Clone, Debug)]
pub struct VoiceSnapshot {
    pub connected: bool,
    pub room_id: String,
    pub status_text: String,
    pub speaking: bool,
    pub muted: bool,
    pub open_mic: bool,
    pub roster: Vec<RosterEntry>,
    pub active_speaker: String,
}

impl Default for VoiceSnapshot {
    fn default() -> Self {
        Self {
            connected: false,
            room_id: String::new(),
            status_text: "Disconnected".to_owned(),
            speaking: false,
            muted: false,
            open_mic: false,
            roster: Vec::new(),
            active_speaker: String::new(),
        }
    }
}

struct SharedState {
    connected: AtomicBool,
    muted: AtomicBool,
    open_mic: AtomicBool,
    ptt_held: AtomicBool,
    speaking: AtomicBool,
    range_mode: AtomicU8,
    mic_gain_x100: AtomicU32,
    noise_gate_x1000: AtomicU32,
    speaker_vol_x100: AtomicU32,
    seq: AtomicU32,
    status: Mutex<String>,
    roster: Mutex<Vec<RosterEntry>>,
    active_speaker: Mutex<String>,
    playback_stereo: Mutex<VecDeque<(f32, f32)>>,
}

impl SharedState {
    fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            open_mic: AtomicBool::new(false),
            ptt_held: AtomicBool::new(false),
            speaking: AtomicBool::new(false),
            range_mode: AtomicU8::new(1),
            mic_gain_x100: AtomicU32::new(100),
            noise_gate_x1000: AtomicU32::new(20),
            speaker_vol_x100: AtomicU32::new(100),
            seq: AtomicU32::new(1),
            status: Mutex::new("Disconnected".to_owned()),
            roster: Mutex::new(Vec::new()),
            active_speaker: Mutex::new(String::new()),
            playback_stereo: Mutex::new(VecDeque::with_capacity(4096)),
        }
    }

    fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut g) = self.status.lock() {
            *g = msg.into();
        }
    }
}

/// Enumerates desktop microphone input devices (empty on headless systems).
pub fn list_input_devices() -> Vec<String> {
    #[cfg(feature = "desktop-voice")]
    {
        use cpal::traits::{DeviceTrait, HostTrait};
        let host = cpal::default_host();
        let Ok(devs) = host.input_devices() else {
            return Vec::new();
        };
        devs.filter_map(|d| d.name().ok()).collect()
    }
    #[cfg(not(feature = "desktop-voice"))]
    {
        Vec::new()
    }
}

/// Holds the active background UDP + audio threads for the current server room.
pub struct VoiceEngine {
    shared: Arc<SharedState>,
    /// Per-connection stop flag so an old RX thread can never leak into a new server room.
    stop_flag: Arc<AtomicBool>,
    socket: Option<UdpSocket>,
    relay_addr: Option<std::net::SocketAddr>,
    room_id: String,
    last_pos_sent: Instant,
    last_ping_sent: Instant,
    #[cfg(feature = "desktop-voice")]
    _streams: Option<AudioStreams>,
}

#[cfg(feature = "desktop-voice")]
struct AudioStreams {
    _input: Option<cpal::Stream>,
    _output: Option<cpal::Stream>,
}

impl Default for VoiceEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceEngine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(SharedState::new()),
            stop_flag: Arc::new(AtomicBool::new(true)),
            socket: None,
            relay_addr: None,
            room_id: String::new(),
            last_pos_sent: Instant::now(),
            last_ping_sent: Instant::now(),
            #[cfg(feature = "desktop-voice")]
            _streams: None,
        }
    }

    /// Lock-free atomic flags for per-frame HUD pill without locking mutexes or cloning roster.
    pub fn hud_flags(&self) -> (bool, bool, bool, bool) {
        (
            self.shared.connected.load(Ordering::Relaxed),
            self.shared.speaking.load(Ordering::Relaxed),
            self.shared.muted.load(Ordering::Relaxed),
            self.shared.open_mic.load(Ordering::Relaxed),
        )
    }

    pub fn apply_settings(
        &self,
        muted: bool,
        open_mic: bool,
        mic_gain: f32,
        noise_gate: f32,
        speaker_vol: f32,
        range_mode: u8,
    ) {
        self.shared.muted.store(muted, Ordering::Relaxed);
        self.shared.open_mic.store(open_mic, Ordering::Relaxed);
        self.shared
            .mic_gain_x100
            .store((mic_gain.clamp(0.0, 2.0) * 100.0) as u32, Ordering::Relaxed);
        self.shared
            .noise_gate_x1000
            .store((noise_gate.clamp(0.0, 0.25) * 1000.0) as u32, Ordering::Relaxed);
        self.shared
            .speaker_vol_x100
            .store((speaker_vol.clamp(0.0, 2.0) * 100.0) as u32, Ordering::Relaxed);
        self.shared.range_mode.store(range_mode.min(2), Ordering::Relaxed);
    }

    pub fn set_ptt_held(&self, held: bool) {
        self.shared.ptt_held.store(held, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> VoiceSnapshot {
        VoiceSnapshot {
            connected: self.shared.connected.load(Ordering::Relaxed),
            room_id: self.room_id.clone(),
            status_text: self
                .shared
                .status
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default(),
            speaking: self.shared.speaking.load(Ordering::Relaxed),
            muted: self.shared.muted.load(Ordering::Relaxed),
            open_mic: self.shared.open_mic.load(Ordering::Relaxed),
            roster: self
                .shared
                .roster
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default(),
            active_speaker: self
                .shared
                .active_speaker
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default(),
        }
    }

    /// Connects to an isolated external server room (`PKT_EXT_JOIN`).
    pub fn connect_external(
        &mut self,
        host: &str,
        port: u16,
        room_id: &str,
        username: &str,
        mic_device: &str,
    ) {
        self.disconnect();
        if room_id.trim().is_empty() || room_id == "freedom_smp" {
            self.shared.set_status("Waiting for server room");
            return;
        }
        let Some((sock, addr)) = super::net_api::bind_udp_for_target(host, port) else {
            self.shared.set_status("Voice relay unreachable");
            return;
        };
        let _ = sock.set_read_timeout(Some(Duration::from_millis(400)));
        let Ok(rx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };
        let Ok(tx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };

        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = stop.clone();
        self.room_id = room_id.to_owned();
        self.socket = Some(sock);
        self.relay_addr = Some(addr);
        self.shared.connected.store(false, Ordering::Release);
        self.shared.set_status(format!("Joining room {room_id}..."));

        let join_pkt = encode_ext_join(room_id, username, 0, 0.0, 64.0, 0.0);
        let _ = tx_sock.send_to(&join_pkt, addr);

        let shared = self.shared.clone();
        let room = room_id.to_owned();
        let user = username.to_owned();
        let _ = thread::Builder::new().name("freedom-pc-voice-rx".into()).spawn(move || {
            recv_loop(rx_sock, addr, shared, stop, RetryMode::External { room, user });
        });

        #[cfg(feature = "desktop-voice")]
        {
            self._streams = start_audio_streams(tx_sock, addr, self.shared.clone(), self.stop_flag.clone(), mic_device);
        }
        #[cfg(not(feature = "desktop-voice"))]
        {
            let _ = mic_device;
        }
    }

    /// Connects to Freedom SMP native voice room using `freedomsmp:voice_auth` 4-digit code.
    pub fn connect_freedom_paired(
        &mut self,
        host: &str,
        port: u16,
        code: &str,
        username: &str,
        mic_device: &str,
    ) {
        self.disconnect();
        let code_bytes = code.trim().as_bytes();
        if code_bytes.len() < 4 {
            self.shared.set_status("Waiting for /voice code");
            return;
        }
        let Some((sock, addr)) = super::net_api::bind_udp_for_target(host, port) else {
            self.shared.set_status("Voice relay unreachable");
            return;
        };
        let _ = sock.set_read_timeout(Some(Duration::from_millis(400)));
        let Ok(rx_sock) = sock.try_clone() else {
            return;
        };
        let Ok(tx_sock) = sock.try_clone() else {
            return;
        };

        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = stop.clone();
        self.room_id = "freedom_smp".to_owned();
        self.socket = Some(sock);
        self.relay_addr = Some(addr);
        self.shared.connected.store(false, Ordering::Release);
        self.shared.set_status("Pairing with Freedom Voice...");

        let pair = encode_pair_req(code, username);
        let _ = tx_sock.send_to(&pair, addr);

        let shared = self.shared.clone();
        let code_owned = code.to_owned();
        let user_owned = username.to_owned();
        let _ = thread::Builder::new().name("freedom-pc-voice-rx".into()).spawn(move || {
            recv_loop(rx_sock, addr, shared, stop, RetryMode::Pair { code: code_owned, user: user_owned });
        });

        #[cfg(feature = "desktop-voice")]
        {
            self._streams = start_audio_streams(tx_sock, addr, self.shared.clone(), self.stop_flag.clone(), mic_device);
        }
        #[cfg(not(feature = "desktop-voice"))]
        {
            let _ = mic_device;
        }
    }

    /// Sends periodic position updates (`PKT_EXT_POS`) and keepalive pings (`PKT_PING`).
    pub fn tick_position(&mut self, dim_code: u8, x: f64, y: f64, z: f64) {
        if self.stop_flag.load(Ordering::Relaxed)
            || !self.shared.connected.load(Ordering::Relaxed)
        {
            return;
        }
        let (Some(sock), Some(addr)) = (&self.socket, self.relay_addr) else {
            return;
        };
        if self.room_id != "freedom_smp" && self.last_pos_sent.elapsed() >= Duration::from_millis(200) {
            self.last_pos_sent = Instant::now();
            let mut buf = Vec::with_capacity(18);
            buf.extend_from_slice(&MAGIC);
            buf.push(PKT_EXT_POS);
            buf.push(dim_code);
            buf.extend_from_slice(&(x as f32).to_le_bytes());
            buf.extend_from_slice(&(y as f32).to_le_bytes());
            buf.extend_from_slice(&(z as f32).to_le_bytes());
            let _ = sock.send_to(&buf, addr);
        }
        if self.last_ping_sent.elapsed() >= Duration::from_secs(5) {
            self.last_ping_sent = Instant::now();
            let mut ping = [0u8; 5];
            ping[0..4].copy_from_slice(&MAGIC);
            ping[4] = PKT_PING;
            let _ = sock.send_to(&ping, addr);
        }
    }

    pub fn set_team(&self, mode: u8, team_name: &str) {
        let (Some(sock), Some(addr)) = (&self.socket, self.relay_addr) else {
            return;
        };
        let tb = team_name.trim().as_bytes();
        let tlen = tb.len().min(24);
        let mut buf = Vec::with_capacity(7 + tlen);
        buf.extend_from_slice(&MAGIC);
        buf.push(PKT_TEAM_SET);
        buf.push(mode.min(2));
        buf.push(tlen as u8);
        buf.extend_from_slice(&tb[..tlen]);
        let _ = sock.send_to(&buf, addr);
    }

    pub fn disconnect(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.stop_flag = Arc::new(AtomicBool::new(true));
        self.shared.connected.store(false, Ordering::Release);
        self.shared.speaking.store(false, Ordering::Release);
        self.shared.ptt_held.store(false, Ordering::Release);
        self.socket = None;
        self.relay_addr = None;
        self.room_id.clear();
        #[cfg(feature = "desktop-voice")]
        {
            self._streams = None;
        }
        if let Ok(mut g) = self.shared.roster.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.shared.active_speaker.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.shared.playback_stereo.lock() {
            g.clear();
        }
        self.shared.set_status("Disconnected");
    }
}

impl Drop for VoiceEngine {
    fn drop(&mut self) {
        self.disconnect();
    }
}

pub fn encode_pair_req(code: &str, username: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + username.len());
    out.extend_from_slice(&MAGIC);
    out.push(PKT_PAIR_REQ);
    let cb = code.trim().as_bytes();
    for i in 0..4 {
        out.push(cb.get(i).copied().unwrap_or(b'0'));
    }
    let nb = username.trim().as_bytes();
    let nlen = nb.len().min(32);
    out.push(nlen as u8);
    out.extend_from_slice(&nb[..nlen]);
    out
}

pub fn encode_ext_join(room_id: &str, username: &str, dim: u8, x: f32, y: f32, z: f32) -> Vec<u8> {
    let rb = room_id.as_bytes();
    let rlen = rb.len().min(48);
    let nb = username.as_bytes();
    let nlen = nb.len().min(32);
    let mut out = Vec::with_capacity(5 + 1 + rlen + 1 + nlen + 13);
    out.extend_from_slice(&MAGIC);
    out.push(PKT_EXT_JOIN);
    out.push(rlen as u8);
    out.extend_from_slice(&rb[..rlen]);
    out.push(nlen as u8);
    out.extend_from_slice(&nb[..nlen]);
    out.push(dim);
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out.extend_from_slice(&z.to_le_bytes());
    out
}

pub fn parse_roster(payload: &[u8]) -> Vec<RosterEntry> {
    if payload.is_empty() {
        return Vec::new();
    }
    let count = payload[0] as usize;
    let mut off = 1usize;
    let mut out = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        if off >= payload.len() {
            break;
        }
        let nlen = payload[off] as usize;
        off += 1;
        if off + nlen + 2 > payload.len() {
            break;
        }
        let name = String::from_utf8_lossy(&payload[off..off + nlen]).into_owned();
        off += nlen;
        let flags = payload[off];
        off += 1;
        let tlen = payload[off] as usize;
        off += 1;
        if off + tlen > payload.len() {
            break;
        }
        let team = String::from_utf8_lossy(&payload[off..off + tlen]).into_owned();
        off += tlen;
        out.push(RosterEntry { name, flags, team });
    }
    out
}

enum RetryMode {
    External { room: String, user: String },
    Pair { code: String, user: String },
}

fn recv_loop(
    sock: UdpSocket,
    addr: std::net::SocketAddr,
    shared: Arc<SharedState>,
    stop: Arc<AtomicBool>,
    retry_mode: RetryMode,
) {
    let mut buf = [0u8; 1500];
    let mut pcm = Vec::with_capacity(FRAME_SAMPLES);
    let mut last_retry = Instant::now();
    let mut pair_retries = 0u8;
    while !stop.load(Ordering::Acquire) {
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                // Only accept packets from the relay we connected to (blocks spoofed replies).
                if src != addr || n < 5 || buf[0..4] != MAGIC {
                    continue;
                }
                let ptype = buf[4];
                let rest = &buf[5..n];
                match ptype {
                    PKT_PAIR_OK if rest.len() >= 34 => {
                        let token = &rest[..32];
                        let nlen = rest[33] as usize;
                        let name = rest.get(34..34 + nlen).unwrap_or(&[]);
                        let mut auth = Vec::with_capacity(38 + name.len());
                        auth.extend_from_slice(&MAGIC);
                        auth.push(PKT_AUTH);
                        auth.extend_from_slice(token);
                        auth.push(name.len().min(32) as u8);
                        auth.extend_from_slice(&name[..name.len().min(32)]);
                        let _ = sock.send_to(&auth, addr);
                    }
                    PKT_AUTH_OK => {
                        shared.connected.store(true, Ordering::Release);
                        shared.set_status("Freedom Voice Connected");
                    }
                    PKT_EXT_OK => {
                        shared.connected.store(true, Ordering::Release);
                        let room_label = match &retry_mode {
                            RetryMode::External { room, .. } => room.as_str(),
                            RetryMode::Pair { .. } => "freedom_smp",
                        };
                        shared.set_status(format!("Isolated Voice ({room_label})"));
                    }
                    PKT_ROSTER => {
                        let list = parse_roster(rest);
                        if let Ok(mut g) = shared.roster.lock() {
                            *g = list;
                        }
                    }
                    PKT_AUDIO_DOWN if rest.len() > 11 => {
                        let gain = f32::from(rest[4]) / 255.0;
                        let pan = (rest[5] as i8) as f32 / 127.0;
                        let nlen = rest[8] as usize;
                        let speaker = rest
                            .get(9..9 + nlen)
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                            .unwrap_or_default();
                        let p_off = 9 + nlen;
                        if p_off + 2 > rest.len() {
                            continue;
                        }
                        let alen = u16::from_le_bytes([rest[p_off], rest[p_off + 1]]) as usize;
                        let adpcm_off = p_off + 2;
                        if alen >= 4
                            && adpcm_off + alen <= rest.len()
                            && AdpcmState::decode_frame(&rest[adpcm_off..adpcm_off + alen], &mut pcm)
                        {
                            let vol = shared.speaker_vol_x100.load(Ordering::Relaxed) as f32 / 100.0;
                            let eff = (gain * vol).clamp(0.0, 2.0);
                            let left_g = eff * ((1.0 - pan) * 0.5 + 0.5).clamp(0.0, 1.0);
                            let right_g = eff * ((1.0 + pan) * 0.5 + 0.5).clamp(0.0, 1.0);
                            if let Ok(mut q) = shared.playback_stereo.lock() {
                                while q.len() > 8000 {
                                    q.pop_front();
                                }
                                for &s in &pcm {
                                    let f = f32::from(s) / 32768.0;
                                    q.push_back((
                                        (f * left_g).clamp(-1.0, 1.0),
                                        (f * right_g).clamp(-1.0, 1.0),
                                    ));
                                }
                            }
                            if let Ok(mut sp) = shared.active_speaker.lock() {
                                *sp = speaker;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Err(e) => {
                // Back off on Windows WSAECONNRESET (10054) to prevent 100% CPU spin & packet flood.
                let is_reset = e.kind() == std::io::ErrorKind::ConnectionReset;
                if is_reset {
                    thread::sleep(Duration::from_millis(80));
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if !shared.connected.load(Ordering::Relaxed)
                    && last_retry.elapsed() >= Duration::from_millis(900)
                {
                    last_retry = Instant::now();
                    match &retry_mode {
                        RetryMode::External { room, user } => {
                            let retry = encode_ext_join(room, user, 0, 0.0, 64.0, 0.0);
                            let _ = sock.send_to(&retry, addr);
                        }
                        RetryMode::Pair { code, user } if pair_retries < 8 => {
                            pair_retries += 1;
                            let retry = encode_pair_req(code, user);
                            let _ = sock.send_to(&retry, addr);
                        }
                        RetryMode::Pair { .. } => {}
                    }
                }
            }
        }
    }
}

#[cfg(feature = "desktop-voice")]
fn start_audio_streams(
    tx_sock: UdpSocket,
    addr: std::net::SocketAddr,
    shared: Arc<SharedState>,
    stop: Arc<AtomicBool>,
    mic_name: &str,
) -> Option<AudioStreams> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();

    // Dedicated UDP sender thread so real-time audio callbacks never block on socket I/O.
    let (tx_pkt, rx_pkt) = std::sync::mpsc::sync_channel::<Vec<u8>>(32);
    let _ = thread::Builder::new().name("freedom-pc-voice-tx".into()).spawn(move || {
        while let Ok(pkt) = rx_pkt.recv() {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let _ = tx_sock.send_to(&pkt, addr);
        }
    });

    // Capture stream (gracefully optional if no mic exists).
    let in_dev = if !mic_name.trim().is_empty() {
        host.input_devices()
            .ok()
            .and_then(|mut ds| ds.find(|d| d.name().ok().as_deref() == Some(mic_name.trim())))
            .or_else(|| host.default_input_device())
    } else {
        host.default_input_device()
    };

    let input = in_dev.and_then(|dev| {
        let cfg = dev.default_input_config().ok()?;
        let channels = cfg.channels() as usize;
        let in_rate = cfg.sample_rate().0;
        let ratio = (in_rate as f64 / f64::from(SAMPLE_RATE)).max(0.25);
        let shared_in = shared.clone();
        let mut frac = 0.0f64;
        let mut frame = Vec::with_capacity(FRAME_SAMPLES);
        let mut enc = AdpcmState::default();
        let mut adpcm = Vec::with_capacity(164);

        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => {
                let tx = tx_pkt.clone();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[f32], _| {
                        push_captured_iter(
                            data.iter().copied(),
                            channels,
                            ratio,
                            &mut frac,
                            &mut frame,
                            &mut enc,
                            &mut adpcm,
                            &tx,
                            &shared_in,
                        );
                    },
                    |e| log::debug!("[FreedomVoice] mic err: {e}"),
                    None,
                )
                .ok()?
            }
            cpal::SampleFormat::I16 => {
                let tx = tx_pkt.clone();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[i16], _| {
                        push_captured_iter(
                            data.iter().map(|&s| f32::from(s) / 32768.0),
                            channels,
                            ratio,
                            &mut frac,
                            &mut frame,
                            &mut enc,
                            &mut adpcm,
                            &tx,
                            &shared_in,
                        );
                    },
                    |e| log::debug!("[FreedomVoice] mic err: {e}"),
                    None,
                )
                .ok()?
            }
            cpal::SampleFormat::I32 => {
                let tx = tx_pkt.clone();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[i32], _| {
                        push_captured_iter(
                            data.iter().map(|&s| (s as f64 / 2_147_483_648.0) as f32),
                            channels,
                            ratio,
                            &mut frac,
                            &mut frame,
                            &mut enc,
                            &mut adpcm,
                            &tx,
                            &shared_in,
                        );
                    },
                    |e| log::debug!("[FreedomVoice] mic err: {e}"),
                    None,
                )
                .ok()?
            }
            cpal::SampleFormat::U16 => {
                let tx = tx_pkt.clone();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[u16], _| {
                        push_captured_iter(
                            data.iter().map(|&s| (f32::from(s) - 32768.0) / 32768.0),
                            channels,
                            ratio,
                            &mut frac,
                            &mut frame,
                            &mut enc,
                            &mut adpcm,
                            &tx,
                            &shared_in,
                        );
                    },
                    |e| log::debug!("[FreedomVoice] mic err: {e}"),
                    None,
                )
                .ok()?
            }
            _ => return None,
        };
        stream.play().ok()?;
        Some(stream)
    });

    // Playback stream supports F32, I16, I32, U16 (covers Windows WASAPI/DirectSound & Linux ALSA).
    let output = host.default_output_device().and_then(|dev| {
        let cfg = dev.default_output_config().ok()?;
        let channels = cfg.channels().max(1) as usize;
        let out_rate = cfg.sample_rate().0;
        let step = f64::from(SAMPLE_RATE) / out_rate.max(1) as f64;
        let shared_out = shared;
        let mut phase = 0.0f64;
        let mut cur = (0.0f32, 0.0f32);
        let mut fill_f32 = move |out_frames: usize, write_sample: &mut dyn FnMut(usize, usize, f32)| {
            let Ok(mut q) = shared_out.playback_stereo.lock() else {
                for fi in 0..out_frames {
                    for ci in 0..channels {
                        write_sample(fi, ci, 0.0);
                    }
                }
                return;
            };
            for fi in 0..out_frames {
                phase += step;
                while phase >= 1.0 {
                    phase -= 1.0;
                    cur = q.pop_front().unwrap_or((0.0, 0.0));
                }
                if channels >= 2 {
                    write_sample(fi, 0, cur.0);
                    write_sample(fi, 1, cur.1);
                    for ci in 2..channels {
                        write_sample(fi, ci, 0.0);
                    }
                } else {
                    write_sample(fi, 0, (cur.0 + cur.1) * 0.5);
                }
            }
        };
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev
                .build_output_stream(
                    &cfg.into(),
                    move |out: &mut [f32], _| {
                        let frames = out.len() / channels;
                        fill_f32(frames, &mut |fi, ci, v| {
                            out[fi * channels + ci] = v;
                        });
                    },
                    |e| log::debug!("[FreedomVoice] spk err: {e}"),
                    None,
                )
                .ok()?,
            cpal::SampleFormat::I16 => dev
                .build_output_stream(
                    &cfg.into(),
                    move |out: &mut [i16], _| {
                        let frames = out.len() / channels;
                        fill_f32(frames, &mut |fi, ci, v| {
                            out[fi * channels + ci] = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
                        });
                    },
                    |e| log::debug!("[FreedomVoice] spk err: {e}"),
                    None,
                )
                .ok()?,
            cpal::SampleFormat::I32 => dev
                .build_output_stream(
                    &cfg.into(),
                    move |out: &mut [i32], _| {
                        let frames = out.len() / channels;
                        fill_f32(frames, &mut |fi, ci, v| {
                            out[fi * channels + ci] =
                                (f64::from(v.clamp(-1.0, 1.0)) * 2_147_483_647.0) as i32;
                        });
                    },
                    |e| log::debug!("[FreedomVoice] spk err: {e}"),
                    None,
                )
                .ok()?,
            cpal::SampleFormat::U16 => dev
                .build_output_stream(
                    &cfg.into(),
                    move |out: &mut [u16], _| {
                        let frames = out.len() / channels;
                        fill_f32(frames, &mut |fi, ci, v| {
                            out[fi * channels + ci] =
                                ((v.clamp(-1.0, 1.0) * 32767.0) + 32768.0) as u16;
                        });
                    },
                    |e| log::debug!("[FreedomVoice] spk err: {e}"),
                    None,
                )
                .ok()?,
            _ => return None,
        };
        stream.play().ok()?;
        Some(stream)
    });

    Some(AudioStreams {
        _input: input,
        _output: output,
    })
}

#[cfg(feature = "desktop-voice")]
#[allow(clippy::too_many_arguments)]
fn push_captured_iter(
    mut samples: impl Iterator<Item = f32>,
    channels: usize,
    ratio: f64,
    frac: &mut f64,
    frame: &mut Vec<i16>,
    enc: &mut AdpcmState,
    adpcm: &mut Vec<u8>,
    tx: &std::sync::mpsc::SyncSender<Vec<u8>>,
    shared: &SharedState,
) {
    let ch = channels.max(1);
    let muted = shared.muted.load(Ordering::Relaxed);
    let active = !muted
        && (shared.open_mic.load(Ordering::Relaxed) || shared.ptt_held.load(Ordering::Relaxed));
    if !active || !shared.connected.load(Ordering::Relaxed) {
        shared.speaking.store(false, Ordering::Relaxed);
        frame.clear();
        return;
    }
    let gain = shared.mic_gain_x100.load(Ordering::Relaxed) as f32 / 100.0;
    let gate = shared.noise_gate_x1000.load(Ordering::Relaxed) as f32 / 1000.0;
    loop {
        let mut sum = 0.0f32;
        let mut got = 0usize;
        for _ in 0..ch {
            let Some(s) = samples.next() else {
                break;
            };
            sum += s;
            got += 1;
        }
        if got == 0 {
            break;
        }
        let mono = (sum / got as f32 * gain).clamp(-1.0, 1.0);
        *frac += 1.0;
        // Handles both downsampling (>16 kHz) and upsampling (<16 kHz, e.g., 8 kHz Bluetooth HFP).
        while *frac >= ratio {
            *frac -= ratio;
            frame.push((mono * 32767.0) as i16);
            if frame.len() >= FRAME_SAMPLES {
                let rms = (frame
                    .iter()
                    .map(|&s| {
                        let f = f32::from(s) / 32768.0;
                        f * f
                    })
                    .sum::<f32>()
                    / frame.len() as f32)
                    .sqrt();
                if rms >= gate {
                    shared.speaking.store(true, Ordering::Relaxed);
                    enc.encode_frame(frame, adpcm);
                    let seq = shared.seq.fetch_add(1, Ordering::Relaxed);
                    let mut pkt = Vec::with_capacity(12 + adpcm.len());
                    pkt.extend_from_slice(&MAGIC);
                    pkt.push(PKT_AUDIO_UP);
                    pkt.extend_from_slice(&seq.to_le_bytes());
                    pkt.push(shared.range_mode.load(Ordering::Relaxed));
                    pkt.push(0);
                    pkt.extend_from_slice(&(adpcm.len() as u16).to_le_bytes());
                    pkt.extend_from_slice(adpcm);
                    let _ = tx.try_send(pkt);
                } else {
                    shared.speaking.store(false, Ordering::Relaxed);
                }
                frame.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adpcm_and_ext_join_roundtrip() {
        let pcm: Vec<i16> = (0..FRAME_SAMPLES)
            .map(|i| ((i as f32 * 0.12).sin() * 10000.0) as i16)
            .collect();
        let mut enc = AdpcmState::default();
        let mut adpcm = Vec::new();
        enc.encode_frame(&pcm, &mut adpcm);
        assert_eq!(adpcm.len(), 164);
        let mut dec = Vec::new();
        assert!(AdpcmState::decode_frame(&adpcm, &mut dec));
        assert_eq!(dec.len(), FRAME_SAMPLES);

        let pkt = encode_ext_join("ext_abc123", "Steve", 0, 1.0, 64.0, -2.0);
        assert_eq!(&pkt[0..4], &MAGIC);
        assert_eq!(pkt[4], PKT_EXT_JOIN);
    }
}

//! Native Rust client voice engine for PumpkinVoice Android APK.
//! Handles UDP transport, keepalives, pairing/auth, per-speaker adaptive jitter buffers,
//! DSP + IMA-ADPCM encoding, and multi-speaker 3D stereo mixing with soft limiting.

use std::collections::{BTreeMap, HashMap};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pumpkin_voice_core::codec::{AdpcmState, FRAME_SAMPLES};
#[cfg(feature = "opus")]
use pumpkin_voice_core::codec::opus::{OpusVoiceDecoder, OpusVoiceEncoder};
use pumpkin_voice_core::codec::has_opus;
use pumpkin_voice_core::dsp::VoiceDsp;
use pumpkin_voice_core::protocol::*;

const JITTER_TARGET_FRAMES: usize = 4; // 80 ms jitter cushion
const JITTER_MAX_FRAMES: usize = 15;   // 300 ms cap for Playit UDP jitter bursts
const PLC_MAX_FRAMES: u32 = 4;         // Conceal up to 4 missing 20 ms frames (80 ms) before re-priming
const PLC_GAINS: [f32; 4] = [0.75, 0.55, 0.35, 0.18];
const SPEAKER_ACTIVE_MS: u128 = 1100;  // HUD lingers ~1s after speech stops
const SPEAKER_LIST_MS: u128 = 60_000;  // Keep in Players tab for 60s
const CLIENT_OPUS_CAPS: u8 =
    CAP_ADPCM_16K | CAP_OPUS_16K | CAP_INBAND_FEC | CAP_DTX;

struct JitterFrame {
    pcm: Vec<i16>,
    opus_pkt: Option<Vec<u8>>,
    gain: f32,
    pan: f32,
}

struct SpeakerTrack {
    display_name: String,
    queue: BTreeMap<u32, JitterFrame>,
    next_seq: Option<u32>,
    primed: bool,
    last_dist: u8,
    last_flags: u8,
    last_packet: Instant,
    last_pcm: Vec<i16>,
    last_was_opus: bool,
    last_gain: f32,
    last_pan: f32,
    missing_streak: u32,
    user_vol: f32, // 0.0..=2.0
    local_muted: bool,
    #[cfg(feature = "opus")]
    opus_dec: Option<OpusVoiceDecoder>,
}

impl SpeakerTrack {
    fn new(name: String) -> Self {
        Self {
            display_name: name,
            queue: BTreeMap::new(),
            next_seq: None,
            primed: false,
            last_dist: 0,
            last_flags: 0,
            last_packet: Instant::now(),
            last_pcm: Vec::new(),
            last_was_opus: false,
            last_gain: 0.0,
            last_pan: 0.0,
            missing_streak: 0,
            user_vol: 1.0,
            local_muted: false,
            #[cfg(feature = "opus")]
            opus_dec: None,
        }
    }

    fn push_frame(&mut self, seq: u32, pcm: Vec<i16>, gain: f32, pan: f32, dist: u8, flags: u8) {
        self.push_entry(
            seq,
            JitterFrame {
                pcm,
                opus_pkt: None,
                gain,
                pan,
            },
            dist,
            flags,
        );
    }

    fn push_opus_frame(
        &mut self,
        seq: u32,
        opus_pkt: Vec<u8>,
        gain: f32,
        pan: f32,
        dist: u8,
        flags: u8,
    ) {
        self.push_entry(
            seq,
            JitterFrame {
                pcm: Vec::new(),
                opus_pkt: Some(opus_pkt),
                gain,
                pan,
            },
            dist,
            flags,
        );
    }

    fn push_entry(&mut self, seq: u32, frame: JitterFrame, dist: u8, flags: u8) {
        self.last_dist = dist;
        self.last_flags = flags;
        self.last_packet = Instant::now();
        // Reset sequence cursor on large jumps (pause/resume or wrap mismatch).
        if let Some(next) = self.next_seq {
            let diff = seq.wrapping_sub(next) as i32;
            if diff < 0 && diff > -1000 {
                // Late packet that already played or was concealed — drop cleanly.
                return;
            }
            if diff.abs() >= 1000 {
                self.queue.clear();
                self.next_seq = Some(seq);
                self.primed = false;
            }
        }
        self.queue.insert(seq, frame);
        while self.queue.len() > JITTER_MAX_FRAMES {
            if let Some((&oldest, _)) = self.queue.iter().next() {
                self.queue.remove(&oldest);
                if self.next_seq == Some(oldest) {
                    self.next_seq = self.queue.keys().next().copied();
                }
            } else {
                break;
            }
        }
        if self.next_seq.is_none() {
            self.next_seq = self.queue.keys().next().copied();
        }
        if self.queue.len() >= JITTER_TARGET_FRAMES {
            self.primed = true;
        }
    }

    #[cfg(feature = "opus")]
    fn ensure_opus_dec(&mut self) -> Option<&mut OpusVoiceDecoder> {
        if self.opus_dec.is_none() {
            self.opus_dec = OpusVoiceDecoder::new(16_000).ok();
        }
        self.opus_dec.as_mut()
    }

    fn decode_entry_pcm(&mut self, mut frame: JitterFrame) -> Option<JitterFrame> {
        if let Some(pkt) = frame.opus_pkt.take() {
            #[cfg(feature = "opus")]
            {
                let mut pcm = Vec::with_capacity(FRAME_SAMPLES);
                if let Some(dec) = self.ensure_opus_dec() {
                    if dec.decode_frame(&pkt, &mut pcm) {
                        frame.pcm = pcm;
                        self.last_was_opus = true;
                        return Some(frame);
                    }
                }
                return None;
            }
            #[cfg(not(feature = "opus"))]
            {
                let _ = pkt;
                return None;
            }
        }
        self.last_was_opus = false;
        Some(frame)
    }

    /// Returns the next buffered frame, recovering 1-frame gaps via Opus in-band FEC
    /// when `seq+1` is already queued, or applying PLC for up to `PLC_MAX_FRAMES` (80 ms)
    /// before re-priming the jitter buffer.
    fn pop_frame(&mut self) -> Option<JitterFrame> {
        if !self.primed {
            if self.queue.len() >= JITTER_TARGET_FRAMES
                || (!self.queue.is_empty() && self.last_packet.elapsed().as_millis() > 85)
            {
                self.primed = true;
            } else {
                return None;
            }
        }
        let target_seq = match self.next_seq {
            Some(s) => s,
            None => {
                let first = self.queue.keys().next().copied();
                self.next_seq = first;
                first?
            }
        };
        if let Some(raw) = self.queue.remove(&target_seq) {
            self.next_seq = Some(target_seq.wrapping_add(1));
            self.missing_streak = 0;
            if let Some(frame) = self.decode_entry_pcm(raw) {
                self.last_pcm.clone_from(&frame.pcm);
                self.last_gain = frame.gain;
                self.last_pan = frame.pan;
                return Some(frame);
            }
        }
        // Gap at `target_seq`: try Opus in-band FEC from `target_seq + 1` before PLC.
        #[cfg(feature = "opus")]
        if self.missing_streak < PLC_MAX_FRAMES {
            let next_seq = target_seq.wrapping_add(1);
            if let Some(next_pkt) = self.queue.get(&next_seq).and_then(|f| f.opus_pkt.clone()) {
                let mut fec_pcm = Vec::with_capacity(FRAME_SAMPLES);
                let ok = self
                    .ensure_opus_dec()
                    .is_some_and(|dec| dec.decode_fec_frame(&next_pkt, &mut fec_pcm));
                if ok && !fec_pcm.is_empty() {
                    self.next_seq = Some(next_seq);
                    self.missing_streak += 1;
                    self.last_pcm.clone_from(&fec_pcm);
                    self.last_was_opus = true;
                    return Some(JitterFrame {
                        pcm: fec_pcm,
                        opus_pkt: None,
                        gain: self.last_gain,
                        pan: self.last_pan,
                    });
                }
            }
        }
        // Queue underrun while primed: apply Opus PLC (when speaking Opus) or smooth decayed PCM PLC.
        if (!self.last_pcm.is_empty() || self.last_was_opus) && self.missing_streak < PLC_MAX_FRAMES {
            let step = self.missing_streak as usize;
            self.next_seq = Some(target_seq.wrapping_add(1));
            self.missing_streak += 1;
            #[cfg(feature = "opus")]
            if self.last_was_opus {
                let mut plc_pcm = Vec::with_capacity(FRAME_SAMPLES);
                let ok = self
                    .ensure_opus_dec()
                    .is_some_and(|dec| dec.decode_plc_frame(&mut plc_pcm));
                if ok && !plc_pcm.is_empty() {
                    let gain = self.last_gain * PLC_GAINS[step];
                    self.last_pcm.clone_from(&plc_pcm);
                    return Some(JitterFrame {
                        pcm: plc_pcm,
                        opus_pkt: None,
                        gain,
                        pan: self.last_pan,
                    });
                }
            }
            if !self.last_pcm.is_empty() {
                let start_g = if step == 0 { 1.0 } else { PLC_GAINS[step - 1] };
                let end_g = PLC_GAINS[step];
                let n = self.last_pcm.len();
                let denom = n.max(1) as f32;
                let plc_pcm: Vec<i16> = self
                    .last_pcm
                    .iter()
                    .enumerate()
                    .map(|(i, &s)| {
                        let t = i as f32 / denom;
                        let g = start_g + (end_g - start_g) * t;
                        ((s as f32) * g).clamp(-32768.0, 32767.0) as i16
                    })
                    .collect();
                return Some(JitterFrame {
                    pcm: plc_pcm,
                    opus_pkt: None,
                    gain: self.last_gain,
                    pan: self.last_pan,
                });
            }
        }
        // Exhausted PLC budget: re-prime jitter buffer cleanly.
        self.missing_streak = 0;
        self.next_seq = self.queue.keys().next().copied();
        self.primed = false;
        self.last_pcm.clear();
        self.last_was_opus = false;
        None
    }
}

#[derive(Clone, Debug)]
struct OnlinePlayer {
    name: String,
    flags: u8,
    team: String,
}

#[derive(Clone, Debug)]
struct TeamInvite {
    from: String,
    team: String,
}

#[derive(Clone, Debug)]
struct ShopItemState {
    item_id_num: u16,
    item_key: String,
    display_name: String,
    category: String,
    qty: u16,
    price: u32,
    sell_price: u32,
}

/// Next monotonic shop purchase id (never 0, wraps past u32::MAX back to 1).
fn next_shop_req_id(st: &mut SharedState) -> u32 {
    let next = st.shop_next_req.wrapping_add(1);
    st.shop_next_req = if next == 0 { 1 } else { next };
    st.shop_next_req
}

fn reset_shop(st: &mut SharedState) {
    st.shop_balance = 0;
    st.shop_items.clear();
    st.shop_page = 0;
    st.shop_total_pages = 0;
    st.shop_buying = false;
    st.shop_pending_req = 0;
    st.shop_result_message.clear();
}

struct SharedState {
    socket: Option<UdpSocket>,
    server_addr: Option<SocketAddr>,
    username: String,
    token: [u8; 32],
    has_token: bool,
    connected: bool,
    is_admin: bool,
    mute_all: bool,
    server_muted: bool,
    deafened: bool,
    megaphone: bool,
    range: u8,
    team_mode: u8,
    team_name: String,
    opus_enabled: bool,
    relay_caps: u8,
    room_caps: u8,
    last_error: String,
    last_ping_sent: Instant,
    last_pong: Instant,
    rtt_ms: u32,
    speakers: HashMap<String, SpeakerTrack>,
    user_prefs: HashMap<String, (f32, bool)>,
    online_players: Vec<OnlinePlayer>,
    pending_invites: Vec<TeamInvite>,
    team_notice: String,
    shop_balance: i64,
    shop_items: Vec<ShopItemState>,
    shop_page: u8,
    shop_total_pages: u8,
    shop_buying: bool,
    shop_pending_req: u32,
    shop_next_req: u32,
    shop_result_ok: bool,
    shop_result_balance: i64,
    shop_result_message: String,
}

impl Default for SharedState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            socket: None,
            server_addr: None,
            username: String::new(),
            token: [0u8; 32],
            has_token: false,
            connected: false,
            is_admin: false,
            mute_all: false,
            server_muted: false,
            deafened: false,
            megaphone: false,
            range: 1, // Normal (32m)
            team_mode: 0,
            team_name: String::new(),
            opus_enabled: has_opus(),
            relay_caps: CAP_ADPCM_16K,
            room_caps: CAP_ADPCM_16K,
            last_error: String::new(),
            last_ping_sent: now,
            last_pong: now,
            rtt_ms: 0,
            speakers: HashMap::new(),
            user_prefs: HashMap::new(),
            online_players: Vec::new(),
            pending_invites: Vec::new(),
            team_notice: String::new(),
            shop_balance: 0,
            shop_items: Vec::new(),
            shop_page: 0,
            shop_total_pages: 0,
            shop_buying: false,
            shop_pending_req: 0,
            shop_next_req: 0,
            shop_result_ok: false,
            shop_result_balance: 0,
            shop_result_message: String::new(),
        }
    }
}

pub struct VoiceEngine {
    state: Arc<Mutex<SharedState>>,
    running: Arc<AtomicBool>,
    rx_thread: Option<JoinHandle<()>>,
    dsp: Mutex<VoiceDsp>,
    adpcm: Mutex<AdpcmState>,
    #[cfg(feature = "opus")]
    opus_enc: Mutex<Option<OpusVoiceEncoder>>,
    tx_seq: Mutex<u32>,
    tx_adpcm_buf: Mutex<Vec<u8>>,
    tx_opus_buf: Mutex<Vec<u8>>,
    tx_pkt_buf: Mutex<Vec<u8>>,
    mix_l: Mutex<Vec<f32>>,
    mix_r: Mutex<Vec<f32>>,
}

impl VoiceEngine {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(SharedState::default()));
        let running = Arc::new(AtomicBool::new(true));
        let st_bg = Arc::clone(&state);
        let run_bg = Arc::clone(&running);

        let rx_thread = thread::Builder::new()
            .name("pv-net-rx".to_string())
            .spawn(move || Self::rx_loop(st_bg, run_bg))
            .ok();

        Self {
            state,
            running,
            rx_thread,
            dsp: Mutex::new(VoiceDsp::new(0.012)),
            adpcm: Mutex::new(AdpcmState::new()),
            #[cfg(feature = "opus")]
            opus_enc: Mutex::new(OpusVoiceEncoder::new_mobile_16k().ok()),
            tx_seq: Mutex::new(0),
            tx_adpcm_buf: Mutex::new(Vec::with_capacity(200)),
            tx_opus_buf: Mutex::new(Vec::with_capacity(256)),
            tx_pkt_buf: Mutex::new(Vec::with_capacity(320)),
            mix_l: Mutex::new(vec![0.0; FRAME_SAMPLES]),
            mix_r: Mutex::new(vec![0.0; FRAME_SAMPLES]),
        }
    }

    fn resolve_and_bind(host: &str, port: u16) -> Result<(UdpSocket, SocketAddr), String> {
        let addr_str = format!("{}:{}", host.trim(), port);
        let addr = addr_str
            .to_socket_addrs()
            .map_err(|e| format!("DNS error: {e}"))?
            .find(|a| a.is_ipv4())
            .or_else(|| addr_str.to_socket_addrs().ok().and_then(|mut it| it.next()))
            .ok_or_else(|| "Unable to resolve server address".to_string())?;
        let bind_local = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let sock = UdpSocket::bind(bind_local).map_err(|e| format!("UDP bind failed: {e}"))?;
        sock.set_read_timeout(Some(Duration::from_millis(25))).ok();
        Ok((sock, addr))
    }

    pub fn pair(&self, host: &str, port: u16, username: &str, code4: &str) -> Result<(), String> {
        let clean_name = username.trim();
        let clean_code = code4.trim();
        if clean_code.len() != 4 || !clean_code.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Enter 4-digit /voice code".to_string());
        }
        let (sock, addr) = Self::resolve_and_bind(host, port)?;
        let mut pkt = Vec::with_capacity(64);
        write_header(&mut pkt, PKT_PAIR_REQ);
        pkt.extend_from_slice(&clean_code.as_bytes()[..4]);
        let nb = clean_name.as_bytes();
        let nlen = nb.len().min(32);
        pkt.push(nlen as u8);
        if nlen > 0 {
            pkt.extend_from_slice(&nb[..nlen]);
        }
        sock.send_to(&pkt, addr).map_err(|e| format!("Send failed: {e}"))?;

        let mut st = self.state.lock().unwrap();
        st.socket = Some(sock);
        st.server_addr = Some(addr);
        st.username = clean_name.to_string();
        st.connected = false;
        st.is_admin = false;
        st.mute_all = false;
        st.server_muted = false;
        st.megaphone = false;
        st.has_token = false;
        st.token = [0u8; 32];
        st.speakers.clear();
        st.pending_invites.clear();
        st.team_notice.clear();
        reset_shop(&mut st);
        st.last_error.clear();
        st.last_ping_sent = Instant::now();
        Ok(())
    }

    pub fn connect_token(&self, host: &str, port: u16, username: &str, token_hex: &str) -> Result<(), String> {
        let clean_name = username.trim();
        if clean_name.is_empty() {
            return Err("Username is required".to_string());
        }
        let tok = hex_to_32(token_hex).ok_or_else(|| "Invalid saved token; pair with /voice".to_string())?;
        let (sock, addr) = Self::resolve_and_bind(host, port)?;
        let mut pkt = Vec::with_capacity(96);
        write_header(&mut pkt, PKT_AUTH);
        pkt.extend_from_slice(&tok);
        let nb = clean_name.as_bytes();
        let nlen = nb.len().min(32);
        pkt.push(nlen as u8);
        pkt.extend_from_slice(&nb[..nlen]);
        sock.send_to(&pkt, addr).map_err(|e| format!("Send failed: {e}"))?;

        let mut st = self.state.lock().unwrap();
        st.socket = Some(sock);
        st.server_addr = Some(addr);
        st.username = clean_name.to_string();
        st.token = tok;
        st.has_token = true;
        st.connected = false;
        reset_shop(&mut st);
        st.last_error.clear();
        st.last_ping_sent = Instant::now();
        Ok(())
    }

    pub fn disconnect(&self) {
        let mut st = self.state.lock().unwrap();
        st.socket = None;
        st.server_addr = None;
        st.connected = false;
        st.is_admin = false;
        st.mute_all = false;
        st.server_muted = false;
        st.megaphone = false;
        st.has_token = false;
        st.token = [0u8; 32];
        st.relay_caps = CAP_ADPCM_16K;
        st.room_caps = CAP_ADPCM_16K;
        st.last_error.clear();
        st.speakers.clear();
        st.online_players.clear();
        st.pending_invites.clear();
        st.team_notice.clear();
        reset_shop(&mut st);
    }

    pub fn set_range(&self, range: u8) {
        let mut st = self.state.lock().unwrap();
        st.range = range.min(2);
    }

    pub fn set_noise_gate(&self, threshold: f32) {
        if let Ok(mut dsp) = self.dsp.lock() {
            dsp.set_gate_threshold(threshold);
        }
    }

    pub fn set_noise_suppression(&self, enabled: bool) {
        if let Ok(mut dsp) = self.dsp.lock() {
            dsp.set_noise_suppression(enabled);
        }
    }

    pub fn set_aggressive_nr(&self, aggressive: bool) {
        if let Ok(mut dsp) = self.dsp.lock() {
            dsp.set_aggressive_nr(aggressive);
        }
    }

    pub fn set_opus_enabled(&self, enabled: bool) {
        let mut st = self.state.lock().unwrap();
        st.opus_enabled = enabled && has_opus();
    }

    pub fn set_deafen(&self, deafened: bool) {
        let mut st = self.state.lock().unwrap();
        st.deafened = deafened;
    }

    pub fn set_megaphone(&self, enabled: bool) {
        let mut st = self.state.lock().unwrap();
        st.megaphone = enabled && st.is_admin;
    }

    pub fn set_team(&self, mode: u8, team_name: &str) {
        let mut st = self.state.lock().unwrap();
        st.team_mode = mode.min(2);
        st.team_name = if st.team_mode == 0 {
            String::new()
        } else {
            team_name.trim().to_string()
        };
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(48);
            write_header(&mut pkt, PKT_TEAM_SET);
            pkt.push(st.team_mode);
            let tb = st.team_name.as_bytes();
            let tlen = tb.len().min(32);
            pkt.push(tlen as u8);
            pkt.extend_from_slice(&tb[..tlen]);
            let _ = sock.send_to(&pkt, addr);
        }
    }

    pub fn send_team_invite(&self, target: &str, team_name: &str) {
        let mut st = self.state.lock().unwrap();
        let tgt = target.trim();
        if tgt.is_empty() {
            return;
        }
        let mut tm = team_name.trim().to_string();
        if tm.is_empty() {
            if !st.team_name.is_empty() {
                tm = st.team_name.clone();
            } else if !st.username.is_empty() {
                tm = format!("{}_team", st.username.to_ascii_lowercase());
            } else {
                tm = "squad".to_string();
            }
        }
        if st.team_mode == 0 || st.team_name.is_empty() {
            st.team_name = tm.clone();
            st.team_mode = 2; // Team + Nearby
        }
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(80);
            write_header(&mut pkt, PKT_TEAM_INVITE);
            let tb = tgt.as_bytes();
            let tlen = tb.len().min(32);
            pkt.push(tlen as u8);
            pkt.extend_from_slice(&tb[..tlen]);
            let mb = tm.as_bytes();
            let mlen = mb.len().min(24);
            pkt.push(mlen as u8);
            pkt.extend_from_slice(&mb[..mlen]);
            let _ = sock.send_to(&pkt, addr);
        }
    }

    pub fn respond_team_invite(&self, accept: bool, from: &str, team_name: &str) {
        let mut st = self.state.lock().unwrap();
        let f_clean = from.trim();
        let t_clean = team_name.trim();
        st.pending_invites.retain(|inv| {
            !(inv.from.eq_ignore_ascii_case(f_clean) && inv.team.eq_ignore_ascii_case(t_clean))
        });
        if accept && !t_clean.is_empty() {
            st.team_name = t_clean.to_string();
            if st.team_mode == 0 {
                st.team_mode = 2;
            }
        }
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(80);
            write_header(&mut pkt, PKT_TEAM_RESPOND);
            pkt.push(if accept { 1 } else { 0 });
            let fb = f_clean.as_bytes();
            let flen = fb.len().min(32);
            pkt.push(flen as u8);
            pkt.extend_from_slice(&fb[..flen]);
            let tb = t_clean.as_bytes();
            let tlen = tb.len().min(24);
            pkt.push(tlen as u8);
            pkt.extend_from_slice(&tb[..tlen]);
            let _ = sock.send_to(&pkt, addr);
        }
    }

    pub fn admin_cmd(&self, action: u8, target: &str) {
        let st = self.state.lock().unwrap();
        if !st.is_admin {
            return;
        }
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(48);
            write_header(&mut pkt, PKT_ADMIN_CMD);
            pkt.push(action);
            let tb = target.trim().as_bytes();
            let tlen = tb.len().min(32);
            pkt.push(tlen as u8);
            pkt.extend_from_slice(&tb[..tlen]);
            let _ = sock.send_to(&pkt, addr);
        }
    }

    /// Requests the shop catalog page 0 (v2 sync with sell prices). Remaining
    /// pages are fetched automatically by the receive loop (PKT_SHOP_SYNC_V2_RES).
    pub fn request_shop_sync(&self) {
        self.request_shop_sync_page(0);
    }

    pub fn request_shop_sync_page(&self, page: u8) {
        let st = self.state.lock().unwrap();
        if page == 0 {
            // Fresh sync: the receive loop re-appends following pages.
            drop(st);
            let mut st = self.state.lock().unwrap();
            st.shop_items.clear();
            st.shop_page = 0;
            st.shop_total_pages = 0;
            if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
                let mut pkt = Vec::with_capacity(16);
                write_header(&mut pkt, PKT_SHOP_SYNC_V2_REQ);
                pkt.push(0);
                let _ = sock.send_to(&pkt, addr);
            }
            return;
        }
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(16);
            write_header(&mut pkt, PKT_SHOP_SYNC_V2_REQ);
            pkt.push(page);
            let _ = sock.send_to(&pkt, addr);
        }
    }

    /// Sends a purchase for a catalog item id only. The relay looks up price,
    /// quantity and item key server-side; a monotonic req_id gives idempotency.
    pub fn buy_shop_item(&self, item_id_num: u16) {
        let mut st = self.state.lock().unwrap();
        if !st.connected || st.shop_buying {
            return;
        }
        let req_id = next_shop_req_id(&mut st);
        st.shop_pending_req = req_id;
        st.shop_buying = true;
        st.shop_result_message.clear();
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(16);
            encode_shop_buy_req(&mut pkt, req_id, item_id_num);
            let _ = sock.send_to(&pkt, addr);
        } else {
            st.shop_buying = false;
            st.shop_pending_req = 0;
            st.shop_result_ok = false;
            st.shop_result_balance = st.shop_balance;
            st.shop_result_message = "Not connected to the voice server yet.".to_string();
        }
    }

    /// Sends a sale for a catalog item id only. The relay verifies actual
    /// inventory removal on the server before crediting any coins.
    pub fn sell_shop_item(&self, item_id_num: u16) {
        let mut st = self.state.lock().unwrap();
        if !st.connected || st.shop_buying {
            return;
        }
        let req_id = next_shop_req_id(&mut st);
        st.shop_pending_req = req_id;
        st.shop_buying = true;
        st.shop_result_message.clear();
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(16);
            encode_shop_sell_req(&mut pkt, req_id, item_id_num);
            let _ = sock.send_to(&pkt, addr);
        } else {
            st.shop_buying = false;
            st.shop_pending_req = 0;
            st.shop_result_ok = false;
            st.shop_result_balance = st.shop_balance;
            st.shop_result_message = "Not connected to the voice server yet.".to_string();
        }
    }

    pub fn team_manage(&self, action: u8, target: &str) {
        let mut st = self.state.lock().unwrap();
        if action == 1 || action == 6 {
            st.team_mode = 0;
            st.team_name.clear();
        }
        if let (Some(sock), Some(addr)) = (st.socket.as_ref(), st.server_addr) {
            let mut pkt = Vec::with_capacity(48);
            write_header(&mut pkt, PKT_TEAM_MANAGE);
            pkt.push(action);
            let tb = target.trim().as_bytes();
            let tlen = tb.len().min(32);
            pkt.push(tlen as u8);
            if tlen > 0 {
                pkt.extend_from_slice(&tb[..tlen]);
            }
            let _ = sock.send_to(&pkt, addr);
        }
    }

    pub fn set_player_audio(&self, player: &str, vol: f32, muted: bool) {
        let key = player.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let clamped = vol.clamp(0.0, 2.0);
        let mut st = self.state.lock().unwrap();
        st.user_prefs.insert(key.clone(), (clamped, muted));
        if let Some(sp) = st.speakers.get_mut(&key) {
            sp.user_vol = clamped;
            sp.local_muted = muted;
        }
    }

    /// Processes a 20 ms mono mic frame (320 i16 samples).
    /// `bypass_gate`: true when user is actively holding Push-to-Talk.
    /// Returns 1 if audio was transmitted, 0 otherwise.
    pub fn push_mic_pcm(&self, pcm: &mut [i16], transmit_enabled: bool, bypass_gate: bool) -> i32 {
        if !transmit_enabled || pcm.is_empty() {
            return 0;
        }
        let voice_active = {
            let mut dsp = self.dsp.lock().unwrap();
            // bypass_gate (PTT / already-gated Android frame) must not be attenuated to silence.
            dsp.process_frame_with_bypass(pcm, bypass_gate)
        };
        if !voice_active {
            return 0;
        }

        let (sock_opt, addr_opt, range, base_flags, use_opus) = {
            let st = self.state.lock().unwrap();
            if !st.connected || (!st.is_admin && (st.mute_all || st.server_muted)) {
                return 0;
            }
            let f = if st.megaphone && st.is_admin { FLAG_MEGAPHONE } else { 0 };
            let opus = st.opus_enabled && (st.room_caps & CAP_OPUS_16K) != 0;
            (
                st.socket.as_ref().and_then(|s| s.try_clone().ok()),
                st.server_addr,
                st.range,
                f,
                opus,
            )
        };
        let (Some(sock), Some(addr)) = (sock_opt, addr_opt) else {
            return 0;
        };

        let mut flags = base_flags;
        let mut tx_bytes_buf;
        let tx_payload: &[u8];
        #[cfg(feature = "opus")]
        let encoded_opus = if use_opus && pcm.len() >= FRAME_SAMPLES {
            let mut opus_buf = self.tx_opus_buf.lock().unwrap();
            let mut enc_guard = self.opus_enc.lock().unwrap();
            if let Some(enc) = enc_guard.as_mut() {
                if enc.encode_frame(pcm, &mut opus_buf).is_ok() && !opus_buf.is_empty() {
                    tx_bytes_buf = opus_buf.clone();
                    flags |= FLAG_OPUS;
                    true
                } else {
                    tx_bytes_buf = Vec::new();
                    false
                }
            } else {
                tx_bytes_buf = Vec::new();
                false
            }
        } else {
            tx_bytes_buf = Vec::new();
            false
        };
        #[cfg(not(feature = "opus"))]
        let encoded_opus = {
            let _ = use_opus;
            tx_bytes_buf = Vec::new();
            false
        };

        if encoded_opus {
            tx_payload = &tx_bytes_buf;
        } else {
            let mut adpcm_buf = self.tx_adpcm_buf.lock().unwrap();
            {
                let mut enc = self.adpcm.lock().unwrap();
                enc.encode_frame(pcm, &mut adpcm_buf);
            }
            tx_bytes_buf.clear();
            tx_bytes_buf.extend_from_slice(&adpcm_buf);
            tx_payload = &tx_bytes_buf;
        }

        let mut seq_guard = self.tx_seq.lock().unwrap();
        *seq_guard = seq_guard.wrapping_add(1);
        let seq = *seq_guard;

        let mut pkt = self.tx_pkt_buf.lock().unwrap();
        write_header(&mut pkt, PKT_AUDIO_UP);
        pkt.extend_from_slice(&seq.to_le_bytes());
        pkt.push(range);
        pkt.push(flags);
        pkt.extend_from_slice(&(tx_payload.len() as u16).to_le_bytes());
        pkt.extend_from_slice(tx_payload);
        let _ = sock.send_to(&pkt, addr);
        1
    }

    /// Mixes all active speakers into an interleaved stereo buffer (`samples = stereo_out.len() / 2`).
    /// Returns the number of currently active speakers mixed into this frame.
    pub fn mix_stereo_pcm(&self, stereo_out: &mut [i16]) -> i32 {
        let frames = stereo_out.len() / 2;
        if frames == 0 {
            return 0;
        }
        let mut ml = self.mix_l.lock().unwrap();
        let mut mr = self.mix_r.lock().unwrap();
        if ml.len() < frames {
            ml.resize(frames, 0.0);
            mr.resize(frames, 0.0);
        }
        for i in 0..frames {
            ml[i] = 0.0;
            mr[i] = 0.0;
        }

        let mut active_count = 0i32;
        {
            let mut st = self.state.lock().unwrap();
            if st.deafened {
                for s in stereo_out.iter_mut() {
                    *s = 0;
                }
                return 0;
            }
            for track in st.speakers.values_mut() {
                if track.local_muted || track.user_vol <= 0.001 {
                    let _ = track.pop_frame();
                    continue;
                }
                if let Some(jf) = track.pop_frame() {
                    active_count += 1;
                    let pan = jf.pan.clamp(-1.0, 1.0);
                    let total_gain = jf.gain * track.user_vol;
                    let gl = total_gain * ((1.0 - pan) * 0.5).sqrt();
                    let gr = total_gain * ((1.0 + pan) * 0.5).sqrt();
                    let n = frames.min(jf.pcm.len());
                    for i in 0..n {
                        let s = jf.pcm[i] as f32 / 32768.0;
                        ml[i] += s * gl;
                        mr[i] += s * gr;
                    }
                }
            }
        }

        if active_count == 0 {
            for s in stereo_out.iter_mut() {
                *s = 0;
            }
            return 0;
        }

        for i in 0..frames {
            let l = ml[i].tanh();
            let r = mr[i].tanh();
            stereo_out[i * 2] = (l * 32767.0).clamp(-32768.0, 32767.0) as i16;
            stereo_out[i * 2 + 1] = (r * 32767.0).clamp(-32768.0, 32767.0) as i16;
        }
        active_count
    }

    pub fn poll_state(&self) -> String {
        let mut st = self.state.lock().unwrap();
        // Prune very old tracks from list
        st.speakers
            .retain(|_, sp| sp.last_packet.elapsed().as_millis() < SPEAKER_LIST_MS);

        let tok_hex = if st.has_token {
            bytes_to_hex(&st.token)
        } else {
            String::new()
        };
        let mut out = format!(
            "STATUS|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
            if st.connected { 1 } else { 0 },
            if st.is_admin { 1 } else { 0 },
            if st.mute_all { 1 } else { 0 },
            if st.server_muted { 1 } else { 0 },
            st.rtt_ms,
            tok_hex,
            st.last_error.replace('|', " ").replace('\n', " "),
            st.team_mode,
            st.team_name.replace('|', "_").replace('\n', " "),
            st.team_notice.replace('|', " ").replace('\n', " "),
            st.username.replace('|', "_").replace('\n', " ")
        );
        st.team_notice.clear();
        out.push_str(&format!(
            "SHOP|{}|{}|{}|{}\n",
            st.shop_balance,
            st.shop_page,
            st.shop_total_pages,
            if st.shop_buying { 1 } else { 0 }
        ));
        for it in &st.shop_items {
            out.push_str(&format!(
                "SHOPITEM|{}|{}|{}|{}|{}|{}|{}\n",
                it.item_id_num,
                it.item_key.replace('|', "_").replace('\n', " "),
                it.display_name.replace('|', "_").replace('\n', " "),
                it.category.replace('|', "_").replace('\n', " "),
                it.qty,
                it.price,
                it.sell_price
            ));
        }
        if !st.shop_result_message.is_empty() {
            out.push_str(&format!(
                "SHOPRESULT|{}|{}|{}\n",
                if st.shop_result_ok { 1 } else { 0 },
                st.shop_result_balance,
                st.shop_result_message.replace('|', " ").replace('\n', " ")
            ));
            st.shop_result_message.clear();
        }
        for sp in st.speakers.values() {
            let speaking = if sp.last_packet.elapsed().as_millis() <= SPEAKER_ACTIVE_MS {
                1
            } else {
                0
            };
            let vol_pct = (sp.user_vol * 100.0).round() as i32;
            out.push_str(&format!(
                "SPEAKER|{}|{}|{}|{}|{}|{}\n",
                sp.display_name.replace('|', "_"),
                sp.last_dist,
                sp.last_flags,
                speaking,
                vol_pct,
                if sp.local_muted { 1 } else { 0 }
            ));
        }
        for op in &st.online_players {
            let key = op.name.to_ascii_lowercase();
            let (vol, muted) = st.user_prefs.get(&key).copied().unwrap_or((1.0, false));
            let vol_pct = (vol * 100.0).round() as i32;
            out.push_str(&format!(
                "ONLINE|{}|{}|{}|{}|{}\n",
                op.name.replace('|', "_"),
                op.flags,
                op.team.replace('|', "_"),
                vol_pct,
                if muted { 1 } else { 0 }
            ));
        }
        for inv in &st.pending_invites {
            out.push_str(&format!(
                "INVITE|{}|{}\n",
                inv.from.replace('|', "_"),
                inv.team.replace('|', "_")
            ));
        }
        out
    }

    fn rx_loop(state: Arc<Mutex<SharedState>>, running: Arc<AtomicBool>) {
        let mut buf = [0u8; 1400];
        let mut pcm_tmp = Vec::with_capacity(FRAME_SAMPLES);
        let mut ping_buf = Vec::with_capacity(8);

        while running.load(Ordering::Relaxed) {
            let (sock_opt, addr_opt, should_ping) = {
                let mut st = state.lock().unwrap();
                let need_ping = st.connected && st.last_ping_sent.elapsed() >= Duration::from_secs(3);
                if need_ping {
                    st.last_ping_sent = Instant::now();
                }
                (
                    st.socket.as_ref().and_then(|s| s.try_clone().ok()),
                    st.server_addr,
                    need_ping,
                )
            };

            let Some(sock) = sock_opt else {
                thread::sleep(Duration::from_millis(60));
                continue;
            };

            if should_ping {
                if let Some(addr) = addr_opt {
                    write_header(&mut ping_buf, PKT_PING);
                    let _ = sock.send_to(&ping_buf, addr);
                }
            }

            match sock.recv_from(&mut buf) {
                Ok((len, _src)) => {
                    let Some((pkt_type, payload)) = parse_header(&buf[..len]) else {
                        continue;
                    };
                    match pkt_type {
                        PKT_PING => {
                            let mut st = state.lock().unwrap();
                            st.rtt_ms = st.last_ping_sent.elapsed().as_millis().min(9999) as u32;
                            st.last_pong = Instant::now();
                        }
                        PKT_PAIR_OK => {
                            if payload.len() >= 33 {
                                let mut st = state.lock().unwrap();
                                st.token.copy_from_slice(&payload[..32]);
                                st.has_token = true;
                                st.is_admin = payload[32] != 0;
                                if payload.len() >= 34 {
                                    let nlen = payload[33] as usize;
                                    if nlen > 0 && payload.len() >= 34 + nlen {
                                        let detected = String::from_utf8_lossy(&payload[34..34 + nlen])
                                            .trim()
                                            .to_string();
                                        if !detected.is_empty() {
                                            st.username = detected;
                                        }
                                    }
                                }
                                st.connected = true;
                                st.last_error.clear();
                                st.last_pong = Instant::now();
                                st.relay_caps = CAP_ADPCM_16K;
                                st.room_caps = CAP_ADPCM_16K;
                                // Advertise Opus/FEC/DTX capability (old relays ignore 0x12 cleanly).
                                if has_opus() && st.opus_enabled {
                                    if let Some(addr) = st.server_addr {
                                        let mut cp = Vec::with_capacity(8);
                                        encode_codec_caps_req(&mut cp, CLIENT_OPUS_CAPS);
                                        let _ = sock.send_to(&cp, addr);
                                    }
                                }
                                // Sync team state immediately if set
                                if st.team_mode > 0 && !st.team_name.is_empty() {
                                    if let Some(addr) = st.server_addr {
                                        let mut tp = Vec::with_capacity(48);
                                        write_header(&mut tp, PKT_TEAM_SET);
                                        tp.push(st.team_mode);
                                        let tb = st.team_name.as_bytes();
                                        let tlen = tb.len().min(32);
                                        tp.push(tlen as u8);
                                        tp.extend_from_slice(&tb[..tlen]);
                                        let _ = sock.send_to(&tp, addr);
                                    }
                                }
                            }
                        }
                        PKT_AUTH_OK => {
                            if payload.len() >= 3 {
                                let mut st = state.lock().unwrap();
                                st.is_admin = payload[0] != 0;
                                st.mute_all = payload[1] != 0;
                                st.server_muted = payload[2] != 0;
                                st.connected = true;
                                st.last_error.clear();
                                st.last_pong = Instant::now();
                                if has_opus() && st.opus_enabled {
                                    if let Some(addr) = st.server_addr {
                                        let mut cp = Vec::with_capacity(8);
                                        encode_codec_caps_req(&mut cp, CLIENT_OPUS_CAPS);
                                        let _ = sock.send_to(&cp, addr);
                                    }
                                }
                            }
                        }
                        PKT_CODEC_CAPS => {
                            if let Some((relay_caps, room_caps)) = decode_codec_caps_res(payload) {
                                let mut st = state.lock().unwrap();
                                st.relay_caps = relay_caps;
                                st.room_caps = room_caps;
                            }
                        }
                        PKT_ERROR => {
                            if payload.len() >= 2 {
                                let mlen = payload[1] as usize;
                                if payload.len() >= 2 + mlen {
                                    let msg = String::from_utf8_lossy(&payload[2..2 + mlen]).to_string();
                                    let mut st = state.lock().unwrap();
                                    st.last_error = msg;
                                }
                            }
                        }
                        PKT_ROSTER => {
                            if payload.is_empty() {
                                continue;
                            }
                            let count = payload[0] as usize;
                            let mut off = 1usize;
                            let mut list = Vec::with_capacity(count);
                            for _ in 0..count {
                                if off >= payload.len() {
                                    break;
                                }
                                let nlen = payload[off] as usize;
                                off += 1;
                                if off + nlen + 2 > payload.len() {
                                    break;
                                }
                                let name = String::from_utf8_lossy(&payload[off..off + nlen]).to_string();
                                off += nlen;
                                let flags = payload[off];
                                off += 1;
                                let tlen = payload[off] as usize;
                                off += 1;
                                if off + tlen > payload.len() {
                                    break;
                                }
                                let team = String::from_utf8_lossy(&payload[off..off + tlen]).to_string();
                                off += tlen;
                                list.push(OnlinePlayer { name, flags, team });
                            }
                            let mut st = state.lock().unwrap();
                            st.online_players = list;
                        }
                        PKT_TEAM_EVENT => {
                            // [u8 kind][u8 from_len][from][u8 team_len][team]
                            if payload.len() < 3 {
                                continue;
                            }
                            let kind = payload[0];
                            let flen = payload[1] as usize;
                            if payload.len() < 2 + flen + 1 {
                                continue;
                            }
                            let from = String::from_utf8_lossy(&payload[2..2 + flen]).to_string();
                            let tlen = payload[2 + flen] as usize;
                            if payload.len() < 3 + flen + tlen {
                                continue;
                            }
                            let team = String::from_utf8_lossy(&payload[3 + flen..3 + flen + tlen]).to_string();
                            let mut st = state.lock().unwrap();
                            if kind == 1 {
                                let exists = st.pending_invites.iter().any(|i| {
                                    i.from.eq_ignore_ascii_case(&from) && i.team.eq_ignore_ascii_case(&team)
                                });
                                if !exists {
                                    st.pending_invites.push(TeamInvite { from: from.clone(), team: team.clone() });
                                }
                                st.team_notice = format!("Team invite from {} ({})", from, team);
                            } else if kind == 2 {
                                st.team_notice = format!("{} joined team {}", from, team);
                            } else if kind == 3 {
                                st.team_mode = 0;
                                st.team_name.clear();
                                st.team_notice = if from.eq_ignore_ascii_case(&st.username) {
                                    format!("Left team {}", team)
                                } else {
                                    format!("You were removed from team {} by {}", team, from)
                                };
                            } else if kind == 4 {
                                st.team_mode = 0;
                                st.team_name.clear();
                                st.team_notice = format!("Team {} was disbanded by {}", team, from);
                            } else if kind == 5 {
                                st.team_notice = format!("Team {} role updated by {}", team, from);
                            }
                        }
                        PKT_SHOP_SYNC_RES => {
                            if let Some((balance, page, total, items)) = decode_shop_sync_res(payload) {
                                let next_page = if page + 1 < total { Some(page + 1) } else { None };
                                {
                                    let mut st = state.lock().unwrap();
                                    st.shop_balance = balance;
                                    st.shop_page = page;
                                    st.shop_total_pages = total;
                                    if page == 0 {
                                        st.shop_items.clear();
                                    }
                                    for it in items {
                                        let entry = ShopItemState {
                                            item_id_num: it.item_id_num,
                                            item_key: it.item_key,
                                            display_name: it.display_name,
                                            category: it.category,
                                            qty: it.qty,
                                            price: it.price,
                                            sell_price: 0,
                                        };
                                        if let Some(slot) = st.shop_items.iter_mut().find(|e| e.item_id_num == entry.item_id_num) {
                                            *slot = entry;
                                        } else {
                                            st.shop_items.push(entry);
                                        }
                                    }
                                }
                                // Auto-fetch the next catalog page until complete.
                                if let Some(next) = next_page {
                                    if let Some(addr) = addr_opt {
                                        let mut pkt = Vec::with_capacity(16);
                                        encode_shop_sync_req(&mut pkt, next);
                                        let _ = sock.send_to(&pkt, addr);
                                    }
                                }
                            }
                        }
                        PKT_SHOP_BUY_RES => {
                            if let Some((req_id, ok, new_balance, message)) = decode_shop_buy_res(payload) {
                                let mut st = state.lock().unwrap();
                                if st.shop_pending_req == 0 || st.shop_pending_req == req_id {
                                    st.shop_buying = false;
                                    st.shop_pending_req = 0;
                                }
                                st.shop_balance = new_balance;
                                st.shop_result_ok = ok;
                                st.shop_result_balance = new_balance;
                                st.shop_result_message = message;
                            }
                        }
                        PKT_SHOP_SYNC_V2_RES => {
                            if let Some((balance, page, total, items)) = decode_shop_sync_v2_res(payload) {
                                let next_page = if page + 1 < total { Some(page + 1) } else { None };
                                {
                                    let mut st = state.lock().unwrap();
                                    st.shop_balance = balance;
                                    st.shop_page = page;
                                    st.shop_total_pages = total;
                                    if page == 0 {
                                        st.shop_items.clear();
                                    }
                                    for it in items {
                                        let entry = ShopItemState {
                                            item_id_num: it.item_id_num,
                                            item_key: it.item_key,
                                            display_name: it.display_name,
                                            category: it.category,
                                            qty: it.qty,
                                            price: it.buy_price,
                                            sell_price: it.sell_price,
                                        };
                                        if let Some(slot) = st.shop_items.iter_mut().find(|e| e.item_id_num == entry.item_id_num) {
                                            *slot = entry;
                                        } else {
                                            st.shop_items.push(entry);
                                        }
                                    }
                                }
                                if let Some(next) = next_page {
                                    if let Some(addr) = addr_opt {
                                        let mut pkt = Vec::with_capacity(16);
                                        write_header(&mut pkt, PKT_SHOP_SYNC_V2_REQ);
                                        pkt.push(next);
                                        let _ = sock.send_to(&pkt, addr);
                                    }
                                }
                            }
                        }
                        PKT_SHOP_SELL_RES => {
                            if let Some((req_id, ok, new_balance, message)) = decode_shop_sell_res(payload) {
                                let mut st = state.lock().unwrap();
                                if st.shop_pending_req == 0 || st.shop_pending_req == req_id {
                                    st.shop_buying = false;
                                    st.shop_pending_req = 0;
                                }
                                st.shop_balance = new_balance;
                                st.shop_result_ok = ok;
                                st.shop_result_balance = new_balance;
                                st.shop_result_message = message;
                            }
                        }
                        PKT_AUDIO_DOWN => {
                            // [u32 seq][u8 gain][i8 pan][u8 dist][u8 flags][u8 nlen][name][u16 alen][audio]
                            if payload.len() < 11 {
                                continue;
                            }
                            let seq = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                            let gain = payload[4] as f32 / 255.0;
                            let pan = (payload[5] as i8) as f32 / 127.0;
                            let dist = payload[6];
                            let flags = payload[7];
                            let is_opus = (flags & FLAG_OPUS) != 0;
                            let nlen = payload[8] as usize;
                            if payload.len() < 9 + nlen + 2 {
                                continue;
                            }
                            let name = String::from_utf8_lossy(&payload[9..9 + nlen]).to_string();
                            let alen_off = 9 + nlen;
                            let alen = u16::from_le_bytes([payload[alen_off], payload[alen_off + 1]]) as usize;
                            let astart = alen_off + 2;
                            if payload.len() < astart + alen {
                                continue;
                            }
                            let audio = &payload[astart..astart + alen];
                            if is_opus {
                                // DTX TOC-only packets can be 1 byte.
                                if !audio.is_empty() && has_opus() {
                                    let key = name.to_ascii_lowercase();
                                    let mut st = state.lock().unwrap();
                                    let pref = st.user_prefs.get(&key).copied();
                                    let sp = st.speakers.entry(key).or_insert_with(|| {
                                        let mut t = SpeakerTrack::new(name);
                                        if let Some((v, m)) = pref {
                                            t.user_vol = v;
                                            t.local_muted = m;
                                        }
                                        t
                                    });
                                    sp.push_opus_frame(seq, audio.to_vec(), gain, pan, dist, flags);
                                }
                            } else if alen >= 4 && AdpcmState::decode_frame(audio, &mut pcm_tmp) {
                                let key = name.to_ascii_lowercase();
                                let mut st = state.lock().unwrap();
                                let pref = st.user_prefs.get(&key).copied();
                                let sp = st
                                    .speakers
                                    .entry(key)
                                    .or_insert_with(|| {
                                        let mut t = SpeakerTrack::new(name);
                                        if let Some((v, m)) = pref {
                                            t.user_vol = v;
                                            t.local_muted = m;
                                        }
                                        t
                                    });
                                sp.push_frame(seq, pcm_tmp.clone(), gain, pan, dist, flags);
                            }
                        }
                        _ => {}
                    }
                }
                Err(_) => {}
            }
        }
    }
}

impl Drop for VoiceEngine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.disconnect();
        if let Some(h) = self.rx_thread.take() {
            let _ = h.join();
        }
    }
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn hex_to_32(s: &str) -> Option<[u8; 32]> {
    let b = s.trim().as_bytes();
    if b.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_val(b[i * 2])?;
        let lo = hex_val(b[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        let raw = [0xABu8; 32];
        let h = bytes_to_hex(&raw);
        assert_eq!(hex_to_32(&h).unwrap(), raw);
    }

    #[test]
    fn stereo_mix_pan_and_jitter() {
        let eng = VoiceEngine::new();
        {
            let mut st = eng.state.lock().unwrap();
            let mut sp = SpeakerTrack::new("Alex".to_string());
            let tone: Vec<i16> = vec![10000; FRAME_SAMPLES];
            // Push JITTER_TARGET_FRAMES (4) so jitter buffer primes cleanly
            for seq in 1..=JITTER_TARGET_FRAMES as u32 {
                sp.push_frame(seq, tone.clone(), 1.0, 1.0, 5, 0);
            }
            st.speakers.insert("alex".to_string(), sp);
        }
        let mut stereo = vec![0i16; FRAME_SAMPLES * 2];
        let active = eng.mix_stereo_pcm(&mut stereo);
        assert_eq!(active, 1);
        // Hard-right pan (+1.0): left channel should be 0, right channel > 5000
        assert_eq!(stereo[0], 0);
        assert!(stereo[1] > 5000, "right channel was {}", stereo[1]);
    }

    #[test]
    fn jitter_buffer_plc_decays_and_reprimes_after_four_misses() {
        let mut sp = SpeakerTrack::new("Chisa".to_string());
        let tone: Vec<i16> = vec![10000; FRAME_SAMPLES];
        for seq in 1..=JITTER_TARGET_FRAMES as u32 {
            sp.push_frame(seq, tone.clone(), 1.0, 0.0, 3, 0);
        }
        for _ in 0..JITTER_TARGET_FRAMES {
            assert!(sp.pop_frame().is_some());
        }
        // Miss 1..4: PLC decays smoothly along PLC_GAINS [0.75, 0.55, 0.35, 0.18].
        let p1 = sp.pop_frame().expect("1st missing frame uses PLC");
        assert!(p1.pcm[FRAME_SAMPLES - 1] < 8000 && p1.pcm[FRAME_SAMPLES - 1] > 7000);
        let p2 = sp.pop_frame().expect("2nd missing frame uses PLC");
        assert!(p2.pcm[FRAME_SAMPLES - 1] < 6000 && p2.pcm[FRAME_SAMPLES - 1] > 5000);
        let p3 = sp.pop_frame().expect("3rd missing frame uses PLC");
        assert!(p3.pcm[FRAME_SAMPLES - 1] < 4000 && p3.pcm[FRAME_SAMPLES - 1] > 3000);
        let p4 = sp.pop_frame().expect("4th missing frame uses PLC");
        assert!(p4.pcm[FRAME_SAMPLES - 1] < 2200 && p4.pcm[FRAME_SAMPLES - 1] > 1400);
        // Miss 5 (100 ms): returns None and re-primes.
        assert!(sp.pop_frame().is_none());
        assert!(!sp.primed);
        // Pushing 1 frame does not immediately unlock before reaching 4 frames.
        sp.push_frame(99, tone, 1.0, 0.0, 3, 0);
        assert!(!sp.primed);
    }

    #[test]
    fn shop_req_ids_are_monotonic_and_poll_emits_shop_lines() {
        let eng = VoiceEngine::new();
        {
            let mut st = eng.state.lock().unwrap();
            let a = next_shop_req_id(&mut st);
            let b = next_shop_req_id(&mut st);
            assert_eq!((a, b), (1, 2));
            st.shop_next_req = u32::MAX;
            assert_eq!(next_shop_req_id(&mut st), 1, "must wrap to 1, never 0");
            st.shop_balance = 250;
            st.shop_page = 0;
            st.shop_total_pages = 1;
            st.shop_items.push(ShopItemState {
                item_id_num: 1,
                item_key: "golden_apple".into(),
                display_name: "Golden Apple".into(),
                category: "Food".into(),
                qty: 4,
                price: 40,
                sell_price: 10,
            });
            st.shop_result_ok = true;
            st.shop_result_balance = 210;
            st.shop_result_message = "Bought 4x Golden Apple!".into();
        }
        let snap = eng.poll_state();
        assert!(snap.contains("SHOP|250|0|1|0\n"), "snapshot: {snap}");
        assert!(snap.contains("SHOPITEM|1|golden_apple|Golden Apple|Food|4|40|10\n"));
        assert!(snap.contains("SHOPRESULT|1|210|Bought 4x Golden Apple!\n"));
        // One-shot result is cleared after a single poll.
        let snap2 = eng.poll_state();
        assert!(!snap2.contains("SHOPRESULT"), "result must be one-shot: {snap2}");
    }
}

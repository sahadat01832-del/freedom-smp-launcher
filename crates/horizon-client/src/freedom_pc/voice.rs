//! Native Desktop 3D & Team Voice Engine (`PV01` UDP + `cpal` 0.16).
//!
//! Connects to `pumpkin-voice-relay` with strict `server_id` room isolation so PC and
//! Android Freedom Launcher players talk seamlessly together:
//! - Mode A (`freedom_smp`): pairs via `PKT_PAIR_REQ (0x01)` using `freedomsmp:voice_auth`
//!   code, then authenticates with `PKT_AUTH (0x03)`.
//! - Mode B/C (external servers): joins isolated room via `PKT_EXT_JOIN (0x70)` and sends
//!   `PKT_EXT_POS (0x72)` every 200 ms so rooms NEVER mix across servers.
//!
//! Codec matches `pumpkin-voice-core` 1-to-1:
//! - Opus 24 kHz / 480 samples (`28 kbps`, VoIP, in-band FEC + DTX) or 16 kHz / 320 samples
//!   when negotiated via `PKT_CODEC_CAPS (0x12)`.
//! - Automatic IMA-ADPCM 16 kHz / 320 samples fallback for legacy relays or mixed-version rooms.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::UdpSocket;
use std::sync::{
    Arc, Mutex, mpsc,
    atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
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
pub const PKT_CODEC_CAPS: u8 = 0x12;
pub const PKT_TEAM_SET: u8 = 0x20;
pub const PKT_PING: u8 = 0x40;
pub const PKT_ROSTER: u8 = 0x41;
pub const PKT_EXT_JOIN: u8 = 0x70;
pub const PKT_EXT_OK: u8 = 0x71;
pub const PKT_EXT_POS: u8 = 0x72;
pub const PKT_ERROR: u8 = 0xFF;
pub const FLAG_MEGAPHONE: u8 = 1 << 0;
pub const FLAG_TEAM: u8 = 1 << 1;
pub const FLAG_OPUS: u8 = 1 << 2;
pub const FLAG_OPUS_24K: u8 = 1 << 3;
pub const CODEC_FLAG_MASK: u8 = FLAG_OPUS | FLAG_OPUS_24K;

pub const CAP_ADPCM_16K: u8 = 1 << 0;
pub const CAP_OPUS_16K: u8 = 1 << 1;
pub const CAP_OPUS_24K: u8 = 1 << 2;
pub const CAP_INBAND_FEC: u8 = 1 << 3;
pub const CAP_DTX: u8 = 1 << 4;

#[cfg(feature = "desktop-voice")]
pub const PC_CLIENT_CAPS: u8 =
    CAP_ADPCM_16K | CAP_OPUS_16K | CAP_OPUS_24K | CAP_INBAND_FEC | CAP_DTX;
#[cfg(not(feature = "desktop-voice"))]
pub const PC_CLIENT_CAPS: u8 = CAP_ADPCM_16K;

pub const OPUS_SAMPLE_RATE: u32 = 24_000;
pub const OPUS_FRAME_SAMPLES: usize = 480; // 20 ms at 24 kHz
pub const OPUS_BITRATE_16K_BPS: i32 = 24_000;
pub const OPUS_BITRATE_24K_BPS: i32 = 28_000;
const OPUS_COMPLEXITY: i32 = 7;
const OPUS_PACKET_LOSS_PERC: i32 = 15;

// Connection lifecycle states stored atomically in SharedState::conn_state.
const STATE_IDLE: u8 = 0;
const STATE_PAIRING: u8 = 1;
const STATE_AUTHENTICATING: u8 = 2;
const STATE_CONNECTED: u8 = 3;
const STATE_NEEDS_REPAIR: u8 = 4;

pub const DEFAULT_RELAY_HOST: &str = "stalling-malaria.tun.ply.gg";
pub const DEFAULT_RELAY_PORT: u16 = 47740;

/// UDP pair retry backoff offsets from initial send (`t = 0s`): `1.5s`, then `3.5s` (3 total sends).
pub const PAIR_RETRY_DELAYS: [Duration; 2] = [
    Duration::from_millis(1500),
    Duration::from_millis(3500),
];
const PAIR_RETRY_INTERVAL: Duration = Duration::from_millis(1500);
const AUTH_RETRY_INTERVAL: Duration = Duration::from_millis(1000);
const MAX_AUTH_RETRIES: u8 = 4;

/// Resolves a voice relay endpoint with fallback to configured then default relay.
#[must_use]
pub fn resolve_relay_endpoint(
    preferred_host: &str,
    preferred_port: u16,
    cfg_host: &str,
    cfg_port: u16,
) -> (String, u16) {
    let host = if !preferred_host.trim().is_empty() {
        preferred_host.trim()
    } else if !cfg_host.trim().is_empty() {
        cfg_host.trim()
    } else {
        DEFAULT_RELAY_HOST
    };
    let port = if preferred_port != 0 {
        preferred_port
    } else if cfg_port != 0 {
        cfg_port
    } else {
        DEFAULT_RELAY_PORT
    };
    (host.to_owned(), port)
}

/// Returns true when the next `PKT_PAIR_REQ` retry should be sent (`0s`, `1.5s`, `3.5s`).
#[must_use]
pub fn pair_retry_due(elapsed: Duration, retries_sent: u8) -> bool {
    PAIR_RETRY_DELAYS
        .get(retries_sent as usize)
        .is_some_and(|delay| elapsed >= *delay)
}

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_SAMPLES: usize = 320; // 20 ms at 16 kHz
pub const JITTER_TARGET_FRAMES: usize = 4; // 80 ms cushion
pub const JITTER_MAX_FRAMES: usize = 16; // 320 ms cap for Playit UDP jitter bursts
/// Conceal up to 5 consecutive dropped frames (100 ms) with smooth decay for Playit UDP loss.
pub const PLC_MAX_FRAMES: u32 = 5;
const PLC_GAINS: [f32; 5] = [0.80, 0.60, 0.42, 0.25, 0.12];

/// Anti-aliasing 2nd-order Butterworth low-pass biquad (Direct Form II Transposed).
/// Zero allocations, safe for real-time audio callbacks before downsampling (e.g. 48 kHz -> 16/24 kHz).
#[derive(Clone, Copy, Debug)]
pub struct AntiAliasFilter {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
    bypass: bool,
}

impl AntiAliasFilter {
    /// Creates a low-pass filter for resampling `in_rate` -> `out_rate`.
    /// Bypasses automatically when `in_rate <= out_rate`.
    #[must_use]
    pub fn for_resample(in_rate: u32, out_rate: u32) -> Self {
        if in_rate <= out_rate || in_rate == 0 || out_rate == 0 {
            return Self {
                b0: 1.0,
                b1: 0.0,
                b2: 0.0,
                a1: 0.0,
                a2: 0.0,
                z1: 0.0,
                z2: 0.0,
                bypass: true,
            };
        }
        // Keep passband flat for speech while strongly attenuating energy near/above target Nyquist.
        let cutoff = (out_rate as f32 * 0.42).min(in_rate as f32 * 0.45);
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let omega = 2.0 * std::f32::consts::PI * cutoff / in_rate as f32;
        let (sin_w, cos_w) = omega.sin_cos();
        let alpha = sin_w / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w) * 0.5) / a0,
            b1: (1.0 - cos_w) / a0,
            b2: ((1.0 - cos_w) * 0.5) / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
            bypass: false,
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        if self.bypass {
            return x;
        }
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    #[inline]
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Microphone noise suppression mode for PC voice capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum VoiceNrMode {
    /// Default gentle noise reduction (floor `0.22`, mild subtraction): natural studio-like voice.
    #[default]
    Clear = 0,
    /// Stronger noise reduction for loud fans/AC/traffic (floor `0.20`, never underwater).
    Aggressive = 1,
}

impl VoiceNrMode {
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn from_u8(raw: u8) -> Self {
        if raw == 1 {
            Self::Aggressive
        } else {
            Self::Clear
        }
    }

    #[must_use]
    pub const fn from_aggressive(aggressive: bool) -> Self {
        if aggressive {
            Self::Aggressive
        } else {
            Self::Clear
        }
    }

    #[must_use]
    pub const fn is_aggressive(self) -> bool {
        matches!(self, Self::Aggressive)
    }

    /// `(oversubtraction, suppress_gate, spectral_floor, attack_coeff, release_coeff)`.
    /// Both modes keep `spectral_floor >= 0.20` to avoid metallic/underwater artifacts.
    #[must_use]
    const fn params(self) -> (f32, f32, f32, f32, f32) {
        match self {
            Self::Clear => (1.40, 1.80, 0.22, 0.55, 0.25),
            Self::Aggressive => (2.20, 2.80, 0.20, 0.45, 0.20),
        }
    }
}

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

// --- PC noise cancellation (80 Hz HPF + 256-point STFT spectral subtraction + limiter) ---
const DSP_FFT_SIZE: usize = 256;
const DSP_HOP: usize = 128;
const DSP_BINS: usize = DSP_FFT_SIZE / 2 + 1;

pub struct PcMicProcessor {
    in_buf: Vec<f32>,
    out_buf: Vec<f32>,
    ola: [f32; DSP_HOP],
    window: [f32; DSP_FFT_SIZE],
    noise_psd: [f32; DSP_BINS],
    prev_gain: [f32; DSP_BINS],
    initialized: bool,
    hpf_alpha: f32,
    hpf_prev_in: f32,
    hpf_prev_out: f32,
    agc_gain: f32,
    nr_mode: VoiceNrMode,
}

impl PcMicProcessor {
    pub fn new() -> Self {
        Self::with_sample_rate(SAMPLE_RATE)
    }

    pub fn with_sample_rate(sample_rate: u32) -> Self {
        let mut window = [0.0f32; DSP_FFT_SIZE];
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5
                - 0.5
                    * (2.0 * std::f32::consts::PI * i as f32 / (DSP_FFT_SIZE - 1) as f32).cos();
        }
        let mut in_buf = vec![0.0f32; DSP_FFT_SIZE];
        in_buf.reserve(FRAME_SAMPLES);
        let sr = sample_rate.max(8_000) as f32;
        let rc = 1.0 / (2.0 * std::f32::consts::PI * 80.0);
        let dt = 1.0 / sr;
        let hpf_alpha = rc / (rc + dt);
        Self {
            in_buf,
            out_buf: Vec::with_capacity(DSP_FFT_SIZE * 3),
            ola: [0.0; DSP_HOP],
            window,
            noise_psd: [1e-8; DSP_BINS],
            prev_gain: [1.0; DSP_BINS],
            initialized: false,
            hpf_alpha,
            hpf_prev_in: 0.0,
            hpf_prev_out: 0.0,
            agc_gain: 1.0,
            nr_mode: VoiceNrMode::Clear,
        }
    }

    pub fn set_nr_mode(&mut self, mode: VoiceNrMode) {
        self.nr_mode = mode;
    }

    #[must_use]
    pub fn nr_mode(&self) -> VoiceNrMode {
        self.nr_mode
    }

    pub fn process_frame(&mut self, pcm: &mut [i16]) {
        if pcm.is_empty() {
            return;
        }
        // 1st-order 80 Hz high-pass removes mains hum / wind rumble.
        let alpha_hpf = self.hpf_alpha;
        for s in pcm.iter_mut() {
            let x = f32::from(*s) / 32768.0;
            let y = alpha_hpf * (self.hpf_prev_out + x - self.hpf_prev_in);
            self.hpf_prev_in = x;
            self.hpf_prev_out = y;
            *s = (y.clamp(-1.0, 1.0) * 32768.0) as i16;
        }
        self.in_buf
            .extend(pcm.iter().map(|&s| f32::from(s) / 32768.0));
        let mut frame = [0.0f32; DSP_FFT_SIZE];
        while self.in_buf.len() >= DSP_FFT_SIZE {
            frame.copy_from_slice(&self.in_buf[..DSP_FFT_SIZE]);
            self.in_buf.drain(..DSP_HOP);
            let mut out = [0.0f32; DSP_HOP];
            self.process_band(&frame, &mut out);
            self.out_buf.extend_from_slice(&out);
        }
        let n = pcm.len();
        if self.out_buf.len() >= n {
            let mut crossings = 0usize;
            let mut prev = pcm[0];
            for &s in pcm.iter().skip(1) {
                if (s >= 0) != (prev >= 0) {
                    crossings += 1;
                }
                prev = s;
            }
            let noise_like = n >= 16 && crossings as f32 / n as f32 > 0.30;
            let post_energy: f32 = self.out_buf[..n]
                .iter()
                .map(|v| {
                    let c = v.clamp(-1.0, 1.0);
                    c * c
                })
                .sum();
            let post_rms = (post_energy / n.max(1) as f32).sqrt();
            if !noise_like && post_rms > 0.0015 {
                let target = (0.11 / post_rms).clamp(0.85, 2.4);
                self.agc_gain += (target - self.agc_gain) * 0.05;
            } else {
                self.agc_gain += (1.0 - self.agc_gain) * 0.10;
            }
            let makeup = self.agc_gain;
            for (i, s) in pcm.iter_mut().enumerate() {
                let limited = (self.out_buf[i].clamp(-1.0, 1.0) * makeup * 1.15).tanh();
                *s = (limited * 32767.0).clamp(-32768.0, 32767.0) as i16;
            }
            self.out_buf.drain(..n);
        } else {
            let avail = self.out_buf.len();
            for (i, s) in pcm.iter_mut().enumerate() {
                *s = if i < avail {
                    (self.out_buf[i].clamp(-1.0, 1.0) * 32767.0) as i16
                } else {
                    0
                };
            }
            self.out_buf.clear();
        }
        if self.out_buf.len() > DSP_FFT_SIZE * 4 {
            let drop_n = self.out_buf.len() - DSP_FFT_SIZE;
            self.out_buf.drain(..drop_n);
        }
    }

    fn process_band(&mut self, input: &[f32; DSP_FFT_SIZE], out: &mut [f32; DSP_HOP]) {
        let mut re = [0.0f32; DSP_FFT_SIZE];
        let mut im = [0.0f32; DSP_FFT_SIZE];
        for i in 0..DSP_FFT_SIZE {
            re[i] = input[i] * self.window[i];
        }
        fft_radix2(&mut re, &mut im, false);
        let mut pow = [0.0f32; DSP_BINS];
        for k in 0..DSP_BINS {
            pow[k] = re[k] * re[k] + im[k] * im[k];
        }
        let mut log_sum = 0.0f32;
        let mut lin_sum = 0.0f32;
        for &p in &pow[2..110] {
            log_sum += (p + 1e-12).ln();
            lin_sum += p;
        }
        let flatness = if lin_sum > 1e-12 {
            ((log_sum / 108.0).exp() / (lin_sum / 108.0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if !self.initialized {
            for k in 0..DSP_BINS {
                self.noise_psd[k] = (pow[k] * 0.03).max(1e-9);
                self.prev_gain[k] = 1.0;
            }
            self.initialized = true;
        }
        let alpha = if flatness > 0.30 { 0.12 } else { 0.002 };
        for k in 0..DSP_BINS {
            let target = pow[k].min(self.noise_psd[k] * 4.0 + 1e-8);
            self.noise_psd[k] = ((1.0 - alpha) * self.noise_psd[k] + alpha * target).max(1e-9);
        }
        let (oversub, gate_mult, floor, attack, release) = self.nr_mode.params();
        for k in 0..DSP_BINS {
            let raw_gain = if k == 0 {
                1.0
            } else {
                let p = pow[k];
                let noise = self.noise_psd[k];
                let g = (1.0 - oversub * noise / p.max(1e-12)).max(0.0).sqrt();
                if p <= noise * gate_mult { floor } else { g.max(floor) }
            };
            let prev = self.prev_gain[k];
            let coeff = if raw_gain > prev { attack } else { release };
            let smoothed = prev + (raw_gain - prev) * coeff;
            self.prev_gain[k] = smoothed;
            let gain = if k == 0 { 1.0 } else { smoothed.max(floor) };
            re[k] *= gain;
            im[k] *= gain;
        }
        for k in 1..DSP_BINS - 1 {
            let m = DSP_FFT_SIZE - k;
            re[m] = re[k];
            im[m] = -im[k];
        }
        im[0] = 0.0;
        im[DSP_BINS - 1] = 0.0;
        fft_radix2(&mut re, &mut im, true);
        for i in 0..DSP_HOP {
            out[i] = self.ola[i] + re[i];
        }
        for i in 0..DSP_HOP {
            self.ola[i] = re[DSP_HOP + i];
        }
    }
}

fn fft_radix2(re: &mut [f32; DSP_FFT_SIZE], im: &mut [f32; DSP_FFT_SIZE], inverse: bool) {
    let mut j = 0usize;
    for i in 1..DSP_FFT_SIZE {
        let mut bit = DSP_FFT_SIZE >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= DSP_FFT_SIZE {
        let ang = 2.0 * std::f32::consts::PI / len as f32 * if inverse { 1.0 } else { -1.0 };
        let (wlen_i, wlen_r) = ang.sin_cos();
        let half = len / 2;
        let mut i = 0usize;
        while i < DSP_FFT_SIZE {
            let mut wr = 1.0f32;
            let mut wi = 0.0f32;
            for k in 0..half {
                let ur = re[i + k];
                let ui = im[i + k];
                let vr = re[i + k + half] * wr - im[i + k + half] * wi;
                let vi = re[i + k + half] * wi + im[i + k + half] * wr;
                re[i + k] = ur + vr;
                im[i + k] = ui + vi;
                re[i + k + half] = ur - vr;
                im[i + k + half] = ui - vi;
                let nwr = wr * wlen_r - wi * wlen_i;
                wi = wr * wlen_i + wi * wlen_r;
                wr = nwr;
            }
            i += len;
        }
        len <<= 1;
    }
    if inverse {
        let inv = 1.0 / DSP_FFT_SIZE as f32;
        for i in 0..DSP_FFT_SIZE {
            re[i] *= inv;
            im[i] *= inv;
        }
    }
}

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
    pub is_admin: bool,
    pub megaphone: bool,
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
            open_mic: true,
            is_admin: false,
            megaphone: false,
            roster: Vec::new(),
            active_speaker: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SavedToken {
    token: [u8; 32],
    host: String,
    port: u16,
    user_lower: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ActiveTarget {
    External {
        host: String,
        port: u16,
        room_id: String,
        user_lower: String,
    },
    Pair {
        host: String,
        port: u16,
        code: String,
        user_lower: String,
    },
    Token {
        host: String,
        port: u16,
        user_lower: String,
    },
}

/// A connect request waiting for background DNS resolution + UDP bind.
enum PendingConnect {
    Token {
        host: String,
        port: u16,
        user_lower: String,
        user: String,
        token: [u8; 32],
        mic_device: String,
    },
    External {
        host: String,
        port: u16,
        room_id: String,
        user_lower: String,
        username: String,
        mic_device: String,
    },
    Pair {
        host: String,
        port: u16,
        code: String,
        user_lower: String,
        user: String,
        mic_device: String,
    },
}

impl PendingConnect {
    fn endpoint(&self) -> (&str, u16) {
        match self {
            PendingConnect::Token { host, port, .. }
            | PendingConnect::External { host, port, .. }
            | PendingConnect::Pair { host, port, .. } => (host, *port),
        }
    }
}

struct PendingBind {
    req: PendingConnect,
    rx: mpsc::Receiver<Option<(UdpSocket, std::net::SocketAddr)>>,
    started: Instant,
}

const SPEAKER_IDLE_PRUNE_SECS: u64 = 15;

struct PcJitterFrame {
    pcm: Vec<i16>,
    gain: f32,
    pan: f32,
}

struct PcSpeakerTrack {
    queue: BTreeMap<u32, PcJitterFrame>,
    primed: bool,
    last_packet: Instant,
    last_pcm: Vec<i16>,
    last_gain: f32,
    last_pan: f32,
    missing_streak: u32,
}

impl PcSpeakerTrack {
    fn new() -> Self {
        Self {
            queue: BTreeMap::new(),
            primed: false,
            last_packet: Instant::now(),
            last_pcm: Vec::new(),
            last_gain: 0.0,
            last_pan: 0.0,
            missing_streak: 0,
        }
    }

    fn push_frame(&mut self, seq: u32, pcm: Vec<i16>, gain: f32, pan: f32) {
        self.last_packet = Instant::now();
        self.queue.insert(seq, PcJitterFrame { pcm, gain, pan });
        while self.queue.len() > JITTER_MAX_FRAMES {
            if let Some((&oldest, _)) = self.queue.iter().next() {
                self.queue.remove(&oldest);
            } else {
                break;
            }
        }
        if self.queue.len() >= JITTER_TARGET_FRAMES {
            self.primed = true;
        }
    }

    fn pop_frame(&mut self) -> Option<PcJitterFrame> {
        if !self.primed {
            if self.queue.len() >= JITTER_TARGET_FRAMES
                || (!self.queue.is_empty() && self.last_packet.elapsed().as_millis() > 85)
            {
                self.primed = true;
            } else {
                return None;
            }
        }
        if let Some(first_key) = self.queue.keys().next().copied() {
            if let Some(frame) = self.queue.remove(&first_key) {
                self.missing_streak = 0;
                self.last_pcm.clone_from(&frame.pcm);
                self.last_gain = frame.gain;
                self.last_pan = frame.pan;
                return Some(frame);
            }
        }
        if !self.last_pcm.is_empty() && self.missing_streak < PLC_MAX_FRAMES {
            let step = self.missing_streak as usize;
            self.missing_streak += 1;
            let start_g = if step == 0 { 1.0 } else { PLC_GAINS[step - 1] };
            let end_g = PLC_GAINS[step];
            let denom = self.last_pcm.len().max(1) as f32;
            let plc_pcm: Vec<i16> = self
                .last_pcm
                .iter()
                .enumerate()
                .map(|(i, &s)| {
                    let g = start_g + (end_g - start_g) * (i as f32 / denom);
                    ((s as f32) * g).clamp(-32768.0, 32767.0) as i16
                })
                .collect();
            return Some(PcJitterFrame {
                pcm: plc_pcm,
                gain: self.last_gain,
                pan: self.last_pan,
            });
        }
        self.missing_streak = 0;
        self.primed = false;
        self.last_pcm.clear();
        None
    }
}

/// Per-speaker jitter buffers + equal-power stereo mixer with `tanh()` soft limiter
/// so simultaneous Player + Player + AI NPC streams never concatenate or clip.
struct PcAudioMixer {
    tracks: HashMap<String, PcSpeakerTrack>,
    mix_l: Vec<f32>,
    mix_r: Vec<f32>,
}

impl PcAudioMixer {
    fn new() -> Self {
        Self {
            tracks: HashMap::new(),
            mix_l: vec![0.0; FRAME_SAMPLES],
            mix_r: vec![0.0; FRAME_SAMPLES],
        }
    }

    fn clear(&mut self) {
        self.tracks.clear();
    }

    fn push_frame(&mut self, seq: u32, speaker: &str, pcm: Vec<i16>, gain: f32, pan: f32) {
        let key = speaker.trim().to_ascii_lowercase();
        if key.is_empty() || pcm.is_empty() {
            return;
        }
        let now = Instant::now();
        if self.tracks.len() > 24 {
            self.tracks
                .retain(|_, tr| now.duration_since(tr.last_packet) < Duration::from_secs(SPEAKER_IDLE_PRUNE_SECS));
        }
        let track = self.tracks.entry(key).or_insert_with(PcSpeakerTrack::new);
        track.push_frame(seq, pcm, gain, pan);
    }

    /// Mixes one 20 ms frame across all ready speakers into `out` (`len == FRAME_SAMPLES`).
    /// Returns the number of speakers mixed into this frame.
    fn mix_next_frame(&mut self, out: &mut VecDeque<(f32, f32)>) -> usize {
        let frames = FRAME_SAMPLES;
        self.mix_l.fill(0.0);
        self.mix_r.fill(0.0);
        let mut active = 0usize;
        for tr in self.tracks.values_mut() {
            if let Some(jf) = tr.pop_frame() {
                active += 1;
                let pan = jf.pan.clamp(-1.0, 1.0);
                let gl = jf.gain * ((1.0 - pan) * 0.5).sqrt();
                let gr = jf.gain * ((1.0 + pan) * 0.5).sqrt();
                let n = frames.min(jf.pcm.len());
                for i in 0..n {
                    let s = f32::from(jf.pcm[i]) / 32768.0;
                    self.mix_l[i] += s * gl;
                    self.mix_r[i] += s * gr;
                }
            }
        }
        if active == 0 {
            return 0;
        }
        for i in 0..frames {
            out.push_back((self.mix_l[i].tanh(), self.mix_r[i].tanh()));
        }
        active
    }
}

struct SharedState {
    generation: AtomicU64,
    conn_state: AtomicU8,
    connected: AtomicBool,
    just_connected: AtomicBool,
    needs_repair: AtomicBool,
    rate_limited: AtomicBool,
    muted: AtomicBool,
    open_mic: AtomicBool,
    is_admin: AtomicBool,
    megaphone: AtomicBool,
    ptt_held: AtomicBool,
    speaking: AtomicBool,
    mic_available: AtomicBool,
    range_mode: AtomicU8,
    room_caps: AtomicU8,
    mic_gain_x100: AtomicU32,
    noise_gate_x1000: AtomicU32,
    noise_cancel: AtomicBool,
    nr_mode: AtomicU8,
    speaker_vol_x100: AtomicU32,
    seq: AtomicU32,
    status: Mutex<String>,
    roster: Mutex<Vec<RosterEntry>>,
    active_speaker: Mutex<String>,
    mixer: Mutex<PcAudioMixer>,
    saved_token: Mutex<Option<SavedToken>>,
}

impl SharedState {
    fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            conn_state: AtomicU8::new(STATE_IDLE),
            connected: AtomicBool::new(false),
            just_connected: AtomicBool::new(false),
            needs_repair: AtomicBool::new(false),
            rate_limited: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            open_mic: AtomicBool::new(true),
            is_admin: AtomicBool::new(false),
            megaphone: AtomicBool::new(false),
            ptt_held: AtomicBool::new(false),
            speaking: AtomicBool::new(false),
            mic_available: AtomicBool::new(false),
            range_mode: AtomicU8::new(1),
            room_caps: AtomicU8::new(CAP_ADPCM_16K),
            mic_gain_x100: AtomicU32::new(100),
            noise_gate_x1000: AtomicU32::new(20),
            noise_cancel: AtomicBool::new(true),
            nr_mode: AtomicU8::new(VoiceNrMode::Clear.as_u8()),
            speaker_vol_x100: AtomicU32::new(100),
            seq: AtomicU32::new(1),
            status: Mutex::new("Disconnected".to_owned()),
            roster: Mutex::new(Vec::new()),
            active_speaker: Mutex::new(String::new()),
            mixer: Mutex::new(PcAudioMixer::new()),
            saved_token: Mutex::new(None),
        }
    }

    fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut g) = self.status.lock() {
            *g = msg.into();
        }
    }

    fn clear_saved_token(&self) {
        if let Ok(mut g) = self.saved_token.lock() {
            *g = None;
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
    active_target: Option<ActiveTarget>,
    socket: Option<UdpSocket>,
    relay_addr: Option<std::net::SocketAddr>,
    room_id: String,
    last_pos_sent: Instant,
    last_ping_sent: Instant,
    pending: Option<PendingBind>,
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
            active_target: None,
            socket: None,
            relay_addr: None,
            room_id: String::new(),
            last_pos_sent: Instant::now(),
            last_ping_sent: Instant::now(),
            pending: None,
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

    /// Lock-free check for whether a voice connection attempt is active or established.
    pub fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::Acquire)
    }

    /// Consumes the one-shot edge flag set when `PKT_AUTH_OK` / `PKT_EXT_OK` completes.
    pub fn take_just_connected(&self) -> bool {
        self.shared.just_connected.swap(false, Ordering::AcqRel)
    }

    /// Consumes the one-shot flag raised when the relay rejects a stale token or expired code.
    pub fn take_needs_repair(&self) -> bool {
        self.shared.needs_repair.swap(false, Ordering::AcqRel)
    }

    /// True if the relay returned a pairing rate-limit error (do not auto-spam `/voice`).
    pub fn is_rate_limited(&self) -> bool {
        self.shared.rate_limited.load(Ordering::Acquire)
    }

    /// True when an input microphone stream opened cleanly (false = receive-only playback).
    pub fn has_mic(&self) -> bool {
        self.shared.mic_available.load(Ordering::Acquire)
    }

    /// Checks whether we hold an in-memory session token matching this relay endpoint & player.
    pub fn has_saved_token_for(&self, host: &str, port: u16, username: &str) -> bool {
        let user_lower = username.trim().to_ascii_lowercase();
        if user_lower.is_empty() {
            return false;
        }
        let host_trim = host.trim();
        self.shared
            .saved_token
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref().map(|t| {
                    t.host.eq_ignore_ascii_case(host_trim)
                        && t.port == port
                        && t.user_lower == user_lower
                })
            })
            .unwrap_or(false)
    }

    /// Connects using an in-memory saved session token (`PKT_AUTH`).
    /// Never interrupts an active pairing, auth, or live connection (single-flight guard).
    pub fn connect_saved_token(
        &mut self,
        host: &str,
        port: u16,
        username: &str,
        mic_device: &str,
    ) -> bool {
        let cur_state = self.shared.conn_state.load(Ordering::Acquire);
        if matches!(cur_state, STATE_PAIRING | STATE_AUTHENTICATING | STATE_CONNECTED) {
            return false;
        }
        let host_trim = host.trim();
        let user_trim = username.trim();
        let user_lower = user_trim.to_ascii_lowercase();
        if host_trim.is_empty() || port == 0 || user_lower.is_empty() {
            return false;
        }
        let token = self.shared.saved_token.lock().ok().and_then(|g| {
            g.as_ref()
                .filter(|t| {
                    t.host.eq_ignore_ascii_case(host_trim)
                        && t.port == port
                        && t.user_lower == user_lower
                })
                .map(|t| t.token)
        });
        let Some(token) = token else {
            return false;
        };

        self.disconnect();
        self.active_target = Some(ActiveTarget::Token {
            host: host_trim.to_owned(),
            port,
            user_lower: user_lower.clone(),
        });
        self.room_id = "freedom_smp".to_owned();
        self.shared.needs_repair.store(false, Ordering::Release);
        self.shared.rate_limited.store(false, Ordering::Release);
        self.shared
            .conn_state
            .store(STATE_AUTHENTICATING, Ordering::Release);
        self.shared.set_status("Connecting Freedom Voice...");
        self.start_pending(PendingConnect::Token {
            host: host_trim.to_owned(),
            port,
            user_lower,
            user: user_trim.to_owned(),
            token,
            mic_device: mic_device.to_owned(),
        });
        true
    }

    /// Resolves DNS and binds UDP on a worker thread so the render thread never stalls.
    fn start_pending(&mut self, req: PendingConnect) {
        let (host, port) = req.endpoint();
        let host = host.to_owned();
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("freedom-pc-voice-resolve".into())
            .spawn(move || {
                let res = super::net_api::bind_udp_for_target(&host, port);
                let _ = tx.send(res);
            });
        self.pending = Some(PendingBind {
            req,
            rx,
            started: Instant::now(),
        });
    }

    /// Completes a pending connect on the main thread once the worker finished.
    pub fn poll_pending(&mut self) {
        let (res, timed_out) = {
            let Some(p) = self.pending.as_ref() else {
                return;
            };
            match p.rx.try_recv() {
                Ok(r) => (Some(r), false),
                Err(mpsc::TryRecvError::Empty) => {
                    (None, p.started.elapsed() >= Duration::from_secs(12))
                }
                Err(mpsc::TryRecvError::Disconnected) => (Some(None), false),
            }
        };
        if res.is_none() {
            if timed_out {
                self.pending = None;
                self.active_target = None;
                self.shared.conn_state.store(STATE_IDLE, Ordering::Release);
                self.shared.set_status("Voice relay unreachable");
            }
            return;
        }
        let Some(p) = self.pending.take() else {
            return;
        };
        let Some((sock, addr)) = res.unwrap_or(None) else {
            self.active_target = None;
            self.shared.conn_state.store(STATE_IDLE, Ordering::Release);
            self.shared.set_status("Voice relay unreachable");
            return;
        };
        match p.req {
            PendingConnect::Token {
                host,
                port,
                user_lower,
                user,
                token,
                mic_device,
            } => self.finish_token(host, port, user_lower, user, token, mic_device, sock, addr),
            PendingConnect::External {
                host,
                port,
                room_id,
                user_lower,
                username,
                mic_device,
            } => self.finish_external(
                host, port, room_id, user_lower, username, mic_device, sock, addr,
            ),
            PendingConnect::Pair {
                host,
                port,
                code,
                user_lower,
                user,
                mic_device,
            } => self.finish_pair(host, port, code, user_lower, user, mic_device, sock, addr),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_token(
        &mut self,
        host: String,
        port: u16,
        user_lower: String,
        user: String,
        token: [u8; 32],
        mic_device: String,
        sock: UdpSocket,
        addr: std::net::SocketAddr,
    ) {
        let _ = sock.set_read_timeout(Some(Duration::from_millis(400)));
        let Ok(rx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };
        let Ok(tx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };
        let my_gen = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = stop.clone();
        self.active_target = Some(ActiveTarget::Token {
            host,
            port,
            user_lower,
        });
        self.room_id = "freedom_smp".to_owned();
        self.socket = Some(sock);
        self.relay_addr = Some(addr);
        self.shared.connected.store(false, Ordering::Release);
        self.shared.needs_repair.store(false, Ordering::Release);
        self.shared.rate_limited.store(false, Ordering::Release);
        self.shared
            .conn_state
            .store(STATE_AUTHENTICATING, Ordering::Release);
        self.shared.set_status("Reconnecting Freedom Voice...");
        let auth = encode_auth(&token, &user);
        let _ = tx_sock.send_to(&auth, addr);
        let shared = self.shared.clone();
        let stop_rx = stop.clone();
        let _ = thread::Builder::new()
            .name("freedom-pc-voice-rx".into())
            .spawn(move || {
                recv_loop(
                    rx_sock,
                    addr,
                    shared,
                    stop_rx,
                    my_gen,
                    RetryMode::Token { token, user },
                );
            });
        #[cfg(feature = "desktop-voice")]
        {
            spawn_audio_worker(
                tx_sock,
                addr,
                self.shared.clone(),
                stop.clone(),
                my_gen,
                mic_device,
            );
        }
        #[cfg(not(feature = "desktop-voice"))]
        {
            let _ = mic_device;
        }
    }

    pub fn apply_settings(
        &self,
        muted: bool,
        open_mic: bool,
        mic_gain: f32,
        noise_gate: f32,
        noise_cancel: bool,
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
        self.shared.noise_cancel.store(noise_cancel, Ordering::Relaxed);
        self.shared
            .speaker_vol_x100
            .store((speaker_vol.clamp(0.0, 2.0) * 100.0) as u32, Ordering::Relaxed);
        self.shared.range_mode.store(range_mode.min(2), Ordering::Relaxed);
    }

    pub fn set_ptt_held(&self, held: bool) {
        self.shared.ptt_held.store(held, Ordering::Relaxed);
    }

    /// Sets the PC mic noise suppression mode (`Clear` default vs `Aggressive`).
    pub fn set_nr_mode(&self, mode: VoiceNrMode) {
        self.shared.nr_mode.store(mode.as_u8(), Ordering::Relaxed);
    }

    /// Convenience toggle for callers persisting a boolean `aggressive_nr` flag.
    pub fn set_aggressive_nr(&self, aggressive: bool) {
        self.set_nr_mode(VoiceNrMode::from_aggressive(aggressive));
    }

    #[must_use]
    pub fn nr_mode(&self) -> VoiceNrMode {
        VoiceNrMode::from_u8(self.shared.nr_mode.load(Ordering::Relaxed))
    }

    pub fn set_megaphone(&self, enabled: bool) {
        let allowed = enabled && self.shared.is_admin.load(Ordering::Relaxed);
        self.shared.megaphone.store(allowed, Ordering::Relaxed);
    }

    pub fn toggle_megaphone(&self) -> bool {
        if !self.shared.is_admin.load(Ordering::Relaxed) {
            self.shared.megaphone.store(false, Ordering::Relaxed);
            return false;
        }
        let next = !self.shared.megaphone.load(Ordering::Relaxed);
        self.shared.megaphone.store(next, Ordering::Relaxed);
        next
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
            is_admin: self.shared.is_admin.load(Ordering::Relaxed),
            megaphone: self.shared.megaphone.load(Ordering::Relaxed),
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
        let host_trim = host.trim();
        let room_trim = room_id.trim();
        let user_lower = username.trim().to_ascii_lowercase();
        let target = ActiveTarget::External {
            host: host_trim.to_owned(),
            port,
            room_id: room_trim.to_owned(),
            user_lower: user_lower.clone(),
        };
        let cur_state = self.shared.conn_state.load(Ordering::Acquire);
        if self.active_target.as_ref() == Some(&target)
            && matches!(cur_state, STATE_PAIRING | STATE_AUTHENTICATING | STATE_CONNECTED)
        {
            return;
        }

        self.disconnect();
        if room_trim.is_empty() || room_trim == "freedom_smp" {
            self.shared.set_status("Waiting for server room");
            return;
        }
        self.active_target = Some(target);
        self.room_id = room_trim.to_owned();
        self.shared.needs_repair.store(false, Ordering::Release);
        self.shared.rate_limited.store(false, Ordering::Release);
        self.shared.conn_state.store(STATE_AUTHENTICATING, Ordering::Release);
        self.shared.set_status(format!("Joining room {room_trim}..."));
        self.start_pending(PendingConnect::External {
            host: host_trim.to_owned(),
            port,
            room_id: room_trim.to_owned(),
            user_lower,
            username: username.to_owned(),
            mic_device: mic_device.to_owned(),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_external(
        &mut self,
        host: String,
        port: u16,
        room_id: String,
        user_lower: String,
        username: String,
        mic_device: String,
        sock: UdpSocket,
        addr: std::net::SocketAddr,
    ) {
        let _ = sock.set_read_timeout(Some(Duration::from_millis(400)));
        let Ok(rx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };
        let Ok(tx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };
        let my_gen = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = stop.clone();
        self.active_target = Some(ActiveTarget::External {
            host,
            port,
            room_id: room_id.clone(),
            user_lower,
        });
        self.room_id = room_id.clone();
        self.socket = Some(sock);
        self.relay_addr = Some(addr);
        self.shared.connected.store(false, Ordering::Release);
        self.shared.needs_repair.store(false, Ordering::Release);
        self.shared.rate_limited.store(false, Ordering::Release);
        self.shared.conn_state.store(STATE_AUTHENTICATING, Ordering::Release);
        self.shared.set_status(format!("Joining room {room_id}..."));
        let join_pkt = encode_ext_join(&room_id, &username, 0, 0.0, 64.0, 0.0);
        let _ = tx_sock.send_to(&join_pkt, addr);
        let shared = self.shared.clone();
        let stop_rx = stop.clone();
        let room = room_id;
        let user = username;
        let _ = thread::Builder::new().name("freedom-pc-voice-rx".into()).spawn(move || {
            recv_loop(rx_sock, addr, shared, stop_rx, my_gen, RetryMode::External { room, user });
        });
        #[cfg(feature = "desktop-voice")]
        {
            spawn_audio_worker(
                tx_sock,
                addr,
                self.shared.clone(),
                stop.clone(),
                my_gen,
                mic_device,
            );
        }
        #[cfg(not(feature = "desktop-voice"))]
        {
            let _ = mic_device;
        }
    }

    /// Connects to Freedom SMP native voice room using `freedomsmp:voice_auth` 4-digit code.
    /// Returns `true` if a new pairing attempt was started, or `false` if skipped as duplicate/invalid.
    pub fn connect_freedom_paired(
        &mut self,
        host: &str,
        port: u16,
        code: &str,
        username: &str,
        mic_device: &str,
    ) -> bool {
        let host_trim = host.trim();
        let code_trim = code.trim();
        let user_trim = username.trim();
        if code_trim.as_bytes().len() < 4 {
            self.shared.set_status("Waiting for /voice code");
            return false;
        }
        let target = ActiveTarget::Pair {
            host: host_trim.to_owned(),
            port,
            code: code_trim.to_owned(),
            user_lower: user_trim.to_ascii_lowercase(),
        };
        // Single-flight dedup: ignore duplicate chat/channel triggers for the same active pair code
        // so we never open a second UDP port or invalidate an in-flight token on the relay.
        let cur_state = self.shared.conn_state.load(Ordering::Acquire);
        if self.active_target.as_ref() == Some(&target)
            && matches!(cur_state, STATE_PAIRING | STATE_AUTHENTICATING | STATE_CONNECTED)
        {
            return false;
        }

        // Fresh pairing supersedes any stale in-flight saved-token auth cleanly.
        self.shared.clear_saved_token();
        self.disconnect();
        self.active_target = Some(target);
        self.room_id = "freedom_smp".to_owned();
        self.shared.needs_repair.store(false, Ordering::Release);
        self.shared.rate_limited.store(false, Ordering::Release);
        self.shared.conn_state.store(STATE_PAIRING, Ordering::Release);
        self.shared.set_status("Pairing with Freedom Voice...");
        self.start_pending(PendingConnect::Pair {
            host: host_trim.to_owned(),
            port,
            code: code_trim.to_owned(),
            user_lower: user_trim.to_ascii_lowercase(),
            user: user_trim.to_owned(),
            mic_device: mic_device.to_owned(),
        });
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_pair(
        &mut self,
        host: String,
        port: u16,
        code: String,
        user_lower: String,
        user: String,
        mic_device: String,
        sock: UdpSocket,
        addr: std::net::SocketAddr,
    ) {
        let _ = sock.set_read_timeout(Some(Duration::from_millis(400)));
        let Ok(rx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };
        let Ok(tx_sock) = sock.try_clone() else {
            self.shared.set_status("UDP clone failed");
            return;
        };
        let my_gen = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = stop.clone();
        self.active_target = Some(ActiveTarget::Pair {
            host: host.clone(),
            port,
            code: code.clone(),
            user_lower,
        });
        self.room_id = "freedom_smp".to_owned();
        self.socket = Some(sock);
        self.relay_addr = Some(addr);
        self.shared.connected.store(false, Ordering::Release);
        self.shared.needs_repair.store(false, Ordering::Release);
        self.shared.rate_limited.store(false, Ordering::Release);
        self.shared.conn_state.store(STATE_PAIRING, Ordering::Release);
        self.shared.set_status("Pairing with Freedom Voice...");
        let pair = encode_pair_req(&code, &user);
        let _ = tx_sock.send_to(&pair, addr);
        let shared = self.shared.clone();
        let stop_rx = stop.clone();
        let host_owned = host;
        let code_owned = code;
        let user_owned = user;
        let _ = thread::Builder::new().name("freedom-pc-voice-rx".into()).spawn(move || {
            recv_loop(
                rx_sock,
                addr,
                shared,
                stop_rx,
                my_gen,
                RetryMode::Pair {
                    host: host_owned,
                    port,
                    code: code_owned,
                    user: user_owned,
                },
            );
        });
        #[cfg(feature = "desktop-voice")]
        {
            spawn_audio_worker(
                tx_sock,
                addr,
                self.shared.clone(),
                stop.clone(),
                my_gen,
                mic_device,
            );
        }
        #[cfg(not(feature = "desktop-voice"))]
        {
            let _ = mic_device;
        }
    }

    /// Sends periodic position updates (`PKT_EXT_POS`) and keepalive pings (`PKT_PING`).
    pub fn tick_position(&mut self, dim_code: u8, x: f64, y: f64, z: f64) {
        self.poll_pending();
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
        if self.stop_flag.load(Ordering::Acquire) || !self.shared.connected.load(Ordering::Acquire) {
            return;
        }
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
        self.shared.generation.fetch_add(1, Ordering::AcqRel);
        self.stop_flag.store(true, Ordering::Release);
        self.stop_flag = Arc::new(AtomicBool::new(true));
        self.active_target = None;
        self.shared.conn_state.store(STATE_IDLE, Ordering::Release);
        self.shared.connected.store(false, Ordering::Release);
        self.shared.just_connected.store(false, Ordering::Release);
        self.shared.needs_repair.store(false, Ordering::Release);
        self.shared.rate_limited.store(false, Ordering::Release);
        self.shared.speaking.store(false, Ordering::Release);
        self.shared.ptt_held.store(false, Ordering::Release);
        self.shared.is_admin.store(false, Ordering::Release);
        self.shared.megaphone.store(false, Ordering::Release);
        self.shared.room_caps.store(CAP_ADPCM_16K, Ordering::Release);
        self.socket = None;
        self.relay_addr = None;
        self.pending = None;
        self.room_id.clear();
        if let Ok(mut g) = self.shared.roster.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.shared.active_speaker.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.shared.mixer.lock() {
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

pub fn encode_codec_caps(caps: u8) -> [u8; 6] {
    [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], PKT_CODEC_CAPS, caps]
}

pub fn parse_codec_caps(payload: &[u8]) -> Option<(u8, u8)> {
    if payload.len() < 2 {
        return None;
    }
    Some((payload[0], payload[1]))
}

/// Computes the effective room capabilities from a relay `PKT_CODEC_CAPS` reply.
/// Always preserves `CAP_ADPCM_16K` fallback and strips Opus bits unless the relay
/// itself advertises `CAP_OPUS_16K`.
#[must_use]
pub fn negotiate_room_caps(relay_caps: u8, room_caps: u8) -> u8 {
    let mut eff = (relay_caps & room_caps) | CAP_ADPCM_16K;
    if (eff & CAP_OPUS_16K) == 0 {
        eff &= !(CAP_OPUS_24K | CAP_INBAND_FEC | CAP_DTX);
    }
    eff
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

pub fn encode_auth(token: &[u8; 32], username: &str) -> Vec<u8> {
    let nb = username.trim().as_bytes();
    let nlen = nb.len().min(32);
    let mut out = Vec::with_capacity(38 + nlen);
    out.extend_from_slice(&MAGIC);
    out.push(PKT_AUTH);
    out.extend_from_slice(token);
    out.push(nlen as u8);
    out.extend_from_slice(&nb[..nlen]);
    out
}

pub fn parse_pair_ok(payload: &[u8]) -> Option<([u8; 32], bool, String)> {
    if payload.len() < 34 {
        return None;
    }
    let mut token = [0u8; 32];
    token.copy_from_slice(&payload[..32]);
    let is_admin = payload[32] != 0;
    let nlen = (payload[33] as usize).min(32);
    if payload.len() < 34 + nlen {
        return None;
    }
    let name = String::from_utf8_lossy(&payload[34..34 + nlen])
        .trim()
        .to_owned();
    Some((token, is_admin, name))
}

pub fn parse_error_packet(payload: &[u8]) -> Option<(u8, String)> {
    if payload.len() < 2 {
        return None;
    }
    let code = payload[0];
    let mlen = payload[1] as usize;
    let end = (2 + mlen).min(payload.len());
    let msg = String::from_utf8_lossy(&payload[2..end]).trim().to_owned();
    Some((code, msg))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayErrorKind {
    BadToken,
    BadPairCode,
    RateLimited,
    Other,
}

pub fn classify_relay_error(msg: &str) -> RelayErrorKind {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("bad token")
        || (lower.contains("saved voice") && lower.contains("invalid"))
        || (lower.contains("token") && (lower.contains("invalid") || lower.contains("expired")))
    {
        RelayErrorKind::BadToken
    } else if lower.contains("too many wrong codes") || lower.contains("rate limit") {
        RelayErrorKind::RateLimited
    } else if lower.contains("code")
        && (lower.contains("expired")
            || lower.contains("wrong")
            || lower.contains("invalid")
            || lower.contains("no /voice")
            || lower.contains("matched two"))
    {
        RelayErrorKind::BadPairCode
    } else {
        RelayErrorKind::Other
    }
}

enum RetryMode {
    External {
        room: String,
        user: String,
    },
    Pair {
        host: String,
        port: u16,
        code: String,
        user: String,
    },
    Token {
        token: [u8; 32],
        user: String,
    },
}

fn recv_loop(
    sock: UdpSocket,
    addr: std::net::SocketAddr,
    shared: Arc<SharedState>,
    stop: Arc<AtomicBool>,
    my_gen: u64,
    retry_mode: RetryMode,
) {
    let mut buf = [0u8; 1500];
    let mut pcm = Vec::with_capacity(FRAME_SAMPLES);
    #[cfg(feature = "desktop-voice")]
    let mut fec_pcm = vec![0i16; FRAME_SAMPLES];
    #[cfg(feature = "desktop-voice")]
    let mut opus_decoders: HashMap<String, (opus_pure::OpusDecoder, Option<u32>, Instant)> =
        HashMap::new();
    let pair_started = Instant::now();
    let mut last_retry = Instant::now();
    let mut pair_retries = 0u8;
    let mut auth_retries = 0u8;
    let mut pending_auth: Option<([u8; 32], String)> = match &retry_mode {
        RetryMode::Token { token, user, .. } => Some((*token, user.clone())),
        _ => None,
    };

    while !stop.load(Ordering::Acquire) && shared.generation.load(Ordering::Acquire) == my_gen {
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                // Only accept packets from the relay we connected to (blocks spoofed replies).
                if src != addr || n < 5 || buf[0..4] != MAGIC {
                    continue;
                }
                if stop.load(Ordering::Acquire) || shared.generation.load(Ordering::Acquire) != my_gen {
                    break;
                }
                let ptype = buf[4];
                let rest = &buf[5..n];
                match ptype {
                    PKT_PAIR_OK => {
                        let Some((token, is_admin, parsed_name)) = parse_pair_ok(rest) else {
                            continue;
                        };
                        shared.is_admin.store(is_admin, Ordering::Release);
                        if !is_admin {
                            shared.megaphone.store(false, Ordering::Release);
                        }
                        // Ignore duplicate PKT_PAIR_OK once already connected.
                        if shared.conn_state.load(Ordering::Acquire) == STATE_CONNECTED {
                            continue;
                        }
                        let (host, port, fallback_user) = match &retry_mode {
                            RetryMode::Pair { host, port, user, .. } => {
                                (host.as_str(), *port, user.as_str())
                            }
                            _ => continue,
                        };
                        let name = if parsed_name.is_empty() {
                            fallback_user.to_owned()
                        } else {
                            parsed_name
                        };
                        if name.is_empty() {
                            continue;
                        }
                        // Persist token in memory only if this connection generation is still active.
                        if shared.generation.load(Ordering::Acquire) == my_gen {
                            if let Ok(mut g) = shared.saved_token.lock() {
                                *g = Some(SavedToken {
                                    token,
                                    host: host.to_owned(),
                                    port,
                                    user_lower: name.to_ascii_lowercase(),
                                });
                            }
                            shared
                                .conn_state
                                .store(STATE_AUTHENTICATING, Ordering::Release);
                        }
                        let is_first_pair_ok = pending_auth.is_none();
                        pending_auth = Some((token, name.clone()));
                        if is_first_pair_ok {
                            last_retry = Instant::now();
                            auth_retries = 0;
                            let auth = encode_auth(&token, &name);
                            let _ = sock.send_to(&auth, addr);
                        }
                    }
                    PKT_AUTH_OK => {
                        let is_admin = rest.first().copied().unwrap_or(0) != 0;
                        shared.is_admin.store(is_admin, Ordering::Release);
                        if !is_admin {
                            shared.megaphone.store(false, Ordering::Release);
                        }
                        let was_connected = shared.connected.swap(true, Ordering::AcqRel);
                        shared.conn_state.store(STATE_CONNECTED, Ordering::Release);
                        shared.needs_repair.store(false, Ordering::Release);
                        shared.rate_limited.store(false, Ordering::Release);
                        if !was_connected {
                            shared.just_connected.store(true, Ordering::Release);
                        }
                        let caps_pkt = encode_codec_caps(PC_CLIENT_CAPS);
                        let _ = sock.send_to(&caps_pkt, addr);
                        shared.set_status("Freedom Voice Connected");
                    }
                    PKT_EXT_OK => {
                        let was_connected = shared.connected.swap(true, Ordering::AcqRel);
                        shared.conn_state.store(STATE_CONNECTED, Ordering::Release);
                        shared.needs_repair.store(false, Ordering::Release);
                        shared.rate_limited.store(false, Ordering::Release);
                        if !was_connected {
                            shared.just_connected.store(true, Ordering::Release);
                        }
                        let caps_pkt = encode_codec_caps(PC_CLIENT_CAPS);
                        let _ = sock.send_to(&caps_pkt, addr);
                        let room_label = match &retry_mode {
                            RetryMode::External { room, .. } => room.as_str(),
                            _ => "freedom_smp",
                        };
                        shared.set_status(format!("Isolated Voice ({room_label})"));
                    }
                    PKT_CODEC_CAPS => {
                        if let Some((relay_caps, room_caps)) = parse_codec_caps(rest) {
                            let eff = negotiate_room_caps(relay_caps, room_caps);
                            shared.room_caps.store(eff, Ordering::Release);
                        }
                    }
                    PKT_ERROR => {
                        let Some((_code, msg)) = parse_error_packet(rest) else {
                            continue;
                        };
                        let shown = if msg.is_empty() {
                            "Voice relay error".to_owned()
                        } else {
                            msg.chars().take(120).collect()
                        };
                        match classify_relay_error(&msg) {
                            RelayErrorKind::BadToken => {
                                shared.clear_saved_token();
                                shared.connected.store(false, Ordering::Release);
                                shared
                                    .conn_state
                                    .store(STATE_NEEDS_REPAIR, Ordering::Release);
                                shared.needs_repair.store(true, Ordering::Release);
                                shared.set_status("Voice token invalid — re-pairing...");
                                break;
                            }
                            RelayErrorKind::BadPairCode => {
                                shared.connected.store(false, Ordering::Release);
                                shared
                                    .conn_state
                                    .store(STATE_NEEDS_REPAIR, Ordering::Release);
                                shared.needs_repair.store(true, Ordering::Release);
                                shared.set_status(shown);
                                break;
                            }
                            RelayErrorKind::RateLimited => {
                                shared.connected.store(false, Ordering::Release);
                                shared.conn_state.store(STATE_IDLE, Ordering::Release);
                                shared.rate_limited.store(true, Ordering::Release);
                                shared.set_status(shown);
                                break;
                            }
                            RelayErrorKind::Other => {
                                shared.set_status(shown);
                            }
                        }
                    }
                    PKT_ROSTER => {
                        let list = parse_roster(rest);
                        if let Ok(mut g) = shared.roster.lock() {
                            *g = list;
                        }
                    }
                    PKT_AUDIO_DOWN if rest.len() > 11 => {
                        let seq = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
                        let gain = f32::from(rest[4]) / 255.0;
                        let pan = (rest[5] as i8) as f32 / 127.0;
                        // rest[6] is dist_u8, rest[7] is flags (matches pumpkin-voice-core/src/protocol.rs).
                        let pkt_flags = rest[7];
                        let is_opus = (pkt_flags & FLAG_OPUS) != 0;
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
                        let payload_off = p_off + 2;
                        let min_len = if is_opus { 1 } else { 4 };
                        if alen < min_len || payload_off + alen > rest.len() {
                            continue;
                        }
                        let payload = &rest[payload_off..payload_off + alen];
                        let vol = shared.speaker_vol_x100.load(Ordering::Relaxed) as f32 / 100.0;
                        let eff = (gain * vol).clamp(0.0, 2.0);
                        if is_opus {
                            #[cfg(feature = "desktop-voice")]
                            {
                                let key = speaker.trim().to_ascii_lowercase();
                                let now = Instant::now();
                                if opus_decoders.len() > 24 {
                                    opus_decoders.retain(|_, (_, _, last)| {
                                        now.duration_since(*last)
                                            < Duration::from_secs(SPEAKER_IDLE_PRUNE_SECS)
                                    });
                                }
                                let entry = opus_decoders.entry(key).or_insert_with(|| {
                                    let dec = opus_pure::OpusDecoder::new(SAMPLE_RATE as i32, 1)
                                        .expect("valid 16 kHz mono Opus decoder");
                                    (dec, None, now)
                                });
                                entry.2 = now;
                                let mut fec_recovered: Option<(u32, Vec<i16>)> = None;
                                if let Some(prev_seq) = entry.1
                                    && seq == prev_seq.wrapping_add(2)
                                {
                                    fec_pcm.resize(FRAME_SAMPLES, 0);
                                    if let Ok(n_fec) =
                                        entry.0.decode_fec_s16(payload, FRAME_SAMPLES, &mut fec_pcm)
                                        && n_fec > 0
                                    {
                                        fec_recovered = Some((
                                            prev_seq.wrapping_add(1),
                                            fec_pcm[..n_fec].to_vec(),
                                        ));
                                    }
                                }
                                pcm.resize(FRAME_SAMPLES, 0);
                                if let Ok(n_dec) =
                                    entry.0.decode_s16(payload, FRAME_SAMPLES, &mut pcm)
                                    && n_dec > 0
                                {
                                    entry.1 = Some(seq);
                                    if let Ok(mut mixer) = shared.mixer.lock() {
                                        if let Some((fseq, fpcm)) = fec_recovered {
                                            mixer.push_frame(fseq, &speaker, fpcm, eff, pan);
                                        }
                                        mixer.push_frame(
                                            seq,
                                            &speaker,
                                            pcm[..n_dec].to_vec(),
                                            eff,
                                            pan,
                                        );
                                    }
                                    if let Ok(mut sp) = shared.active_speaker.lock() {
                                        *sp = speaker;
                                    }
                                }
                            }
                        } else if AdpcmState::decode_frame(payload, &mut pcm) {
                            if let Ok(mut mixer) = shared.mixer.lock() {
                                mixer.push_frame(seq, &speaker, pcm.clone(), eff, pan);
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
                if stop.load(Ordering::Acquire)
                    || shared.generation.load(Ordering::Acquire) != my_gen
                {
                    break;
                }
                if !shared.connected.load(Ordering::Acquire) {
                    if let Some((token, name)) = &pending_auth {
                        // Once PKT_PAIR_OK is received (or in token mode), retry only idempotent
                        // PKT_AUTH — never re-send PKT_PAIR_REQ, which would invalidate the token.
                        if auth_retries < MAX_AUTH_RETRIES
                            && last_retry.elapsed() >= AUTH_RETRY_INTERVAL
                        {
                            last_retry = Instant::now();
                            auth_retries += 1;
                            let auth = encode_auth(token, name);
                            let _ = sock.send_to(&auth, addr);
                        }
                    } else {
                        match &retry_mode {
                            RetryMode::External { room, user }
                                if last_retry.elapsed() >= PAIR_RETRY_INTERVAL =>
                            {
                                last_retry = Instant::now();
                                let retry = encode_ext_join(room, user, 0, 0.0, 64.0, 0.0);
                                let _ = sock.send_to(&retry, addr);
                            }
                            RetryMode::Pair { code, user, .. }
                                if pair_retry_due(pair_started.elapsed(), pair_retries) =>
                            {
                                last_retry = Instant::now();
                                pair_retries += 1;
                                let retry = encode_pair_req(code, user);
                                let _ = sock.send_to(&retry, addr);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

#[cfg(feature = "desktop-voice")]
/// Opens, owns, and drops `cpal` audio streams strictly on a dedicated background
/// thread so Windows WASAPI stalls (e.g. headset plug/unplug or busy driver) can
/// NEVER freeze or trigger "Not Responding" on the game render/event-loop thread.
fn spawn_audio_worker(
    tx_sock: UdpSocket,
    addr: std::net::SocketAddr,
    shared: Arc<SharedState>,
    stop: Arc<AtomicBool>,
    my_gen: u64,
    mic_device: String,
) {
    let _ = thread::Builder::new()
        .name("freedom-pc-voice-audio".into())
        .spawn(move || {
            if stop.load(Ordering::Acquire) || shared.generation.load(Ordering::Acquire) != my_gen {
                return;
            }
            let _streams = start_audio_streams(tx_sock, addr, shared.clone(), stop.clone(), &mic_device);
            while !stop.load(Ordering::Acquire)
                && shared.generation.load(Ordering::Acquire) == my_gen
            {
                thread::sleep(Duration::from_millis(120));
            }
            // `_streams` drops here on the background thread, never on the main thread.
        });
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
        let ratio = (in_rate as f64 / f64::from(OPUS_SAMPLE_RATE)).max(0.25);
        let shared_in = shared.clone();
        let make_capture = || {
            CapturePipeline::new(in_rate)
        };

        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => {
                let tx = tx_pkt.clone();
                let mut pipe = make_capture();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[f32], _| {
                        push_captured_iter(
                            data.iter().copied(),
                            channels,
                            ratio,
                            &mut pipe,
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
                let mut pipe = make_capture();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[i16], _| {
                        push_captured_iter(
                            data.iter().map(|&s| f32::from(s) / 32768.0),
                            channels,
                            ratio,
                            &mut pipe,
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
                let mut pipe = make_capture();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[i32], _| {
                        push_captured_iter(
                            data.iter().map(|&s| (s as f64 / 2_147_483_648.0) as f32),
                            channels,
                            ratio,
                            &mut pipe,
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
                let mut pipe = make_capture();
                dev.build_input_stream(
                    &cfg.into(),
                    move |data: &[u16], _| {
                        push_captured_iter(
                            data.iter().map(|&s| (f32::from(s) - 32768.0) / 32768.0),
                            channels,
                            ratio,
                            &mut pipe,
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
    let mic_ok = input.is_some();
    shared.mic_available.store(mic_ok, Ordering::Release);
    if !mic_ok {
        log::info!("[FreedomVoice] mic unavailable/denied — running receive-only audio");
    }

    // Playback stream supports F32, I16, I32, U16 (covers Windows WASAPI/DirectSound & Linux ALSA).
    let output = host.default_output_device().and_then(|dev| {
        let cfg = dev.default_output_config().ok()?;
        let channels = cfg.channels().max(1) as usize;
        let out_rate = cfg.sample_rate().0;
        let step = f64::from(SAMPLE_RATE) / out_rate.max(1) as f64;
        let shared_out = shared;
        let mut phase = 0.0f64;
        let mut cur = (0.0f32, 0.0f32);
        let mut mix_q = VecDeque::<(f32, f32)>::with_capacity(FRAME_SAMPLES * 2);
        let mut fill_f32 = move |out_frames: usize, write_sample: &mut dyn FnMut(usize, usize, f32)| {
            for fi in 0..out_frames {
                phase += step;
                while phase >= 1.0 {
                    phase -= 1.0;
                    if mix_q.is_empty() {
                        // Never block inside the real-time OS audio callback.
                        if let Ok(mut mixer) = shared_out.mixer.try_lock() {
                            let _ = mixer.mix_next_frame(&mut mix_q);
                        }
                    }
                    cur = mix_q.pop_front().unwrap_or((0.0, 0.0));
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
fn build_opus_encoder(rate: u32, bitrate_bps: i32) -> Option<opus_pure::OpusEncoder> {
    let mut enc = opus_pure::OpusEncoder::new(rate as i32, 1, opus_pure::Application::Voip).ok()?;
    enc.bitrate_bps = bitrate_bps;
    enc.complexity = OPUS_COMPLEXITY;
    enc.signal_type = Some(opus_pure::Signal::Voice);
    enc.use_inband_fec = true;
    enc.packet_loss_perc = OPUS_PACKET_LOSS_PERC;
    enc.use_dtx = true;
    Some(enc)
}

#[cfg(feature = "desktop-voice")]
struct CapturePipeline {
    frac: f64,
    aa_24k: AntiAliasFilter,
    aa_16k: AntiAliasFilter,
    frame_24k: Vec<i16>,
    frame_16k: Vec<i16>,
    adpcm_enc: AdpcmState,
    opus_16k: Option<opus_pure::OpusEncoder>,
    opus_24k: Option<opus_pure::OpusEncoder>,
    encoded: Vec<u8>,
    processor: PcMicProcessor,
}

#[cfg(feature = "desktop-voice")]
impl CapturePipeline {
    fn new(in_rate: u32) -> Self {
        Self {
            frac: 0.0,
            aa_24k: AntiAliasFilter::for_resample(in_rate, OPUS_SAMPLE_RATE),
            aa_16k: AntiAliasFilter::for_resample(OPUS_SAMPLE_RATE, SAMPLE_RATE),
            frame_24k: Vec::with_capacity(OPUS_FRAME_SAMPLES),
            frame_16k: Vec::with_capacity(FRAME_SAMPLES),
            adpcm_enc: AdpcmState::default(),
            opus_16k: build_opus_encoder(SAMPLE_RATE, OPUS_BITRATE_16K_BPS),
            opus_24k: build_opus_encoder(OPUS_SAMPLE_RATE, OPUS_BITRATE_24K_BPS),
            encoded: vec![0u8; 512],
            processor: PcMicProcessor::with_sample_rate(OPUS_SAMPLE_RATE),
        }
    }

    fn reset(&mut self) {
        self.aa_24k.reset();
        self.aa_16k.reset();
        self.frame_24k.clear();
        self.frame_16k.clear();
    }

    /// Downsamples a 24 kHz / 480-sample frame to 16 kHz / 320 samples (exact 3:2) with anti-aliasing.
    fn downsample_24k_to_16k(&mut self) {
        self.frame_16k.clear();
        let mut acc = 0.0f64;
        for &s in &self.frame_24k {
            let filtered = self.aa_16k.process(f32::from(s) / 32768.0).clamp(-1.0, 1.0);
            acc += 1.0;
            if acc >= 1.5 {
                acc -= 1.5;
                self.frame_16k.push((filtered * 32767.0) as i16);
                if self.frame_16k.len() >= FRAME_SAMPLES {
                    break;
                }
            }
        }
        while self.frame_16k.len() < FRAME_SAMPLES {
            let fill = self.frame_16k.last().copied().unwrap_or(0);
            self.frame_16k.push(fill);
        }
    }
}

#[cfg(feature = "desktop-voice")]
fn push_captured_iter(
    mut samples: impl Iterator<Item = f32>,
    channels: usize,
    ratio: f64,
    pipe: &mut CapturePipeline,
    tx: &std::sync::mpsc::SyncSender<Vec<u8>>,
    shared: &SharedState,
) {
    let ch = channels.max(1);
    let muted = shared.muted.load(Ordering::Relaxed);
    let active = !muted
        && (shared.open_mic.load(Ordering::Relaxed) || shared.ptt_held.load(Ordering::Relaxed));
    if !active || !shared.connected.load(Ordering::Relaxed) {
        shared.speaking.store(false, Ordering::Relaxed);
        pipe.reset();
        return;
    }
    let gain = shared.mic_gain_x100.load(Ordering::Relaxed) as f32 / 100.0;
    let gate = shared.noise_gate_x1000.load(Ordering::Relaxed) as f32 / 1000.0;
    pipe.processor
        .set_nr_mode(VoiceNrMode::from_u8(shared.nr_mode.load(Ordering::Relaxed)));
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
        let raw_mono = (sum / got as f32 * gain).clamp(-1.0, 1.0);
        // Apply 2nd-order Butterworth anti-aliasing filter before decimation.
        let mono = pipe.aa_24k.process(raw_mono).clamp(-1.0, 1.0);
        pipe.frac += 1.0;
        // Handles both downsampling (>24 kHz) and upsampling (<24 kHz, e.g., 16 kHz / 8 kHz mics).
        while pipe.frac >= ratio {
            pipe.frac -= ratio;
            pipe.frame_24k.push((mono * 32767.0) as i16);
            if pipe.frame_24k.len() >= OPUS_FRAME_SAMPLES {
                if shared.noise_cancel.load(Ordering::Relaxed) {
                    pipe.processor.process_frame(&mut pipe.frame_24k);
                }
                let rms = (pipe
                    .frame_24k
                    .iter()
                    .map(|&s| {
                        let f = f32::from(s) / 32768.0;
                        f * f
                    })
                    .sum::<f32>()
                    / pipe.frame_24k.len() as f32)
                    .sqrt();
                if rms >= gate {
                    shared.speaking.store(true, Ordering::Relaxed);
                    let room_caps = shared.room_caps.load(Ordering::Acquire);
                    let want_opus = (room_caps & CAP_OPUS_16K) != 0;
                    let want_24k = want_opus && (room_caps & CAP_OPUS_24K) != 0;
                    let mut codec_flags = 0u8;
                    let mut payload_len = 0usize;

                    if want_24k
                        && let Some(enc) = pipe.opus_24k.as_mut()
                    {
                        pipe.encoded.resize(512, 0);
                        if let Ok(n) =
                            enc.encode_s16(&pipe.frame_24k, OPUS_FRAME_SAMPLES, &mut pipe.encoded)
                            && n > 0
                        {
                            codec_flags = FLAG_OPUS | FLAG_OPUS_24K;
                            payload_len = n;
                        }
                    } else if want_opus && pipe.opus_16k.is_some() {
                        pipe.downsample_24k_to_16k();
                        if let Some(enc) = pipe.opus_16k.as_mut() {
                            pipe.encoded.resize(512, 0);
                            if let Ok(n) =
                                enc.encode_s16(&pipe.frame_16k, FRAME_SAMPLES, &mut pipe.encoded)
                                && n > 0
                            {
                                codec_flags = FLAG_OPUS;
                                payload_len = n;
                            }
                        }
                    }

                    if payload_len == 0 {
                        pipe.downsample_24k_to_16k();
                        pipe.adpcm_enc.encode_frame(&pipe.frame_16k, &mut pipe.encoded);
                        codec_flags = 0;
                        payload_len = pipe.encoded.len();
                    }

                    let seq = shared.seq.fetch_add(1, Ordering::Relaxed);
                    let mut pkt = Vec::with_capacity(12 + payload_len);
                    pkt.extend_from_slice(&MAGIC);
                    pkt.push(PKT_AUDIO_UP);
                    pkt.extend_from_slice(&seq.to_le_bytes());
                    pkt.push(shared.range_mode.load(Ordering::Relaxed));
                    let base_flags = if shared.is_admin.load(Ordering::Relaxed)
                        && shared.megaphone.load(Ordering::Relaxed)
                    {
                        FLAG_MEGAPHONE
                    } else {
                        0
                    };
                    pkt.push(base_flags | codec_flags);
                    pkt.extend_from_slice(&(payload_len as u16).to_le_bytes());
                    pkt.extend_from_slice(&pipe.encoded[..payload_len]);
                    let _ = tx.try_send(pkt);
                } else {
                    shared.speaking.store(false, Ordering::Relaxed);
                }
                pipe.frame_24k.clear();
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

    #[test]
    fn pc_noise_cancel_reduces_white_noise_and_toggle_preserves_speech() {
        let run_ratio = |mode: VoiceNrMode| -> f32 {
            let mut state: u32 = 0xCAFE_BABE;
            let mut next_noise = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 8) as f32 / 8_388_608.0 - 1.0) * 5000.0
            };
            let mut proc = PcMicProcessor::new();
            proc.set_nr_mode(mode);
            let mut in_energy = 0.0f32;
            let mut out_energy = 0.0f32;
            for i in 0..90 {
                let mut frame: Vec<i16> = (0..FRAME_SAMPLES).map(|_| next_noise() as i16).collect();
                if i >= 70 {
                    for &s in &frame {
                        in_energy += (s as f32).powi(2);
                    }
                }
                proc.process_frame(&mut frame);
                if i >= 70 {
                    for &s in &frame {
                        out_energy += (s as f32).powi(2);
                    }
                }
            }
            (out_energy / in_energy.max(1.0)).sqrt()
        };
        let clear_ratio = run_ratio(VoiceNrMode::Clear);
        let aggr_ratio = run_ratio(VoiceNrMode::Aggressive);
        assert!(
            clear_ratio < 0.55,
            "PC Clear denoiser did not suppress noise: ratio={clear_ratio}"
        );
        assert!(
            aggr_ratio < 0.35,
            "PC Aggressive denoiser did not suppress noise: ratio={aggr_ratio}"
        );
        assert!(aggr_ratio < clear_ratio);
    }

    #[test]
    fn pair_ok_auth_and_error_helpers() {
        let mut raw_pair_ok = Vec::new();
        raw_pair_ok.extend_from_slice(&[7u8; 32]);
        raw_pair_ok.push(1);
        raw_pair_ok.push(9);
        raw_pair_ok.extend_from_slice(b"DON_GAMER");
        let (tok, is_admin, name) = parse_pair_ok(&raw_pair_ok).expect("valid pair_ok");
        assert_eq!(tok, [7u8; 32]);
        assert!(is_admin);
        assert_eq!(name, "DON_GAMER");
        assert!(parse_pair_ok(&raw_pair_ok[..36]).is_none());

        let auth = encode_auth(&tok, &name);
        assert_eq!(&auth[0..4], &MAGIC);
        assert_eq!(auth[4], PKT_AUTH);
        assert_eq!(&auth[5..37], &[7u8; 32]);
        assert_eq!(auth[37], 9);
        assert_eq!(&auth[38..], b"DON_GAMER");

        let msg = b"Saved voice link is invalid. Run /voice in Minecraft and pair again.";
        let mut err_pkt = vec![1, msg.len() as u8];
        err_pkt.extend_from_slice(msg);
        let (code, text) = parse_error_packet(&err_pkt).expect("valid error");
        assert_eq!(code, 1);
        assert_eq!(classify_relay_error(&text), RelayErrorKind::BadToken);
        assert_eq!(
            classify_relay_error("[AUTH] REJECT bad token"),
            RelayErrorKind::BadToken
        );
        assert_eq!(
            classify_relay_error("Your /voice code expired. Run /voice in Minecraft again."),
            RelayErrorKind::BadPairCode
        );
        assert_eq!(
            classify_relay_error("Too many wrong codes. Wait 60s and try again."),
            RelayErrorKind::RateLimited
        );
        assert_eq!(
            classify_relay_error("Team is invite-only."),
            RelayErrorKind::Other
        );
    }

    #[test]
    fn saved_token_guard_and_needs_repair_flags() {
        let mut eng = VoiceEngine::new();
        assert!(!eng.has_saved_token_for("127.0.0.1", 24454, "DON_GAMER"));
        {
            let mut g = eng.shared.saved_token.lock().unwrap();
            *g = Some(SavedToken {
                token: [3u8; 32],
                host: "127.0.0.1".to_owned(),
                port: 24454,
                user_lower: "don_gamer".to_owned(),
            });
        }
        assert!(eng.has_saved_token_for("127.0.0.1", 24454, "DON_GAMER"));
        assert!(!eng.has_saved_token_for("127.0.0.1", 24454, "OTHER"));

        // Active pairing blocks saved-token connect so it cannot race on another UDP port.
        eng.shared.conn_state.store(STATE_PAIRING, Ordering::Release);
        assert!(!eng.connect_saved_token("127.0.0.1", 24454, "DON_GAMER", ""));

        eng.shared.needs_repair.store(true, Ordering::Release);
        assert!(eng.take_needs_repair());
        assert!(!eng.take_needs_repair());
    }

    #[test]
    fn relay_endpoint_fallback_and_pair_retry_backoff() {
        assert_eq!(
            resolve_relay_endpoint("", 0, "", 0),
            (DEFAULT_RELAY_HOST.to_owned(), DEFAULT_RELAY_PORT)
        );
        assert_eq!(
            resolve_relay_endpoint("", 0, "custom.relay.example", 24455),
            ("custom.relay.example".to_owned(), 24455)
        );
        assert_eq!(
            resolve_relay_endpoint("auth.relay.example", 30000, "custom.relay.example", 24455),
            ("auth.relay.example".to_owned(), 30000)
        );

        assert!(!pair_retry_due(Duration::from_millis(1499), 0));
        assert!(pair_retry_due(Duration::from_millis(1500), 0));
        assert!(!pair_retry_due(Duration::from_millis(3499), 1));
        assert!(pair_retry_due(Duration::from_millis(3500), 1));
        assert!(!pair_retry_due(Duration::from_secs(10), 2));

        assert_eq!(JITTER_TARGET_FRAMES, 4);
        assert_eq!(JITTER_MAX_FRAMES, 16);
        assert_eq!(PLC_MAX_FRAMES, 5);
    }

    #[test]
    fn anti_alias_and_nr_modes_are_clean() {
        let mut aa = AntiAliasFilter::for_resample(48_000, 16_000);
        // High-frequency 20 kHz tone at 48 kHz should be strongly attenuated before decimation.
        let mut in_peak = 0.0f32;
        let mut out_peak = 0.0f32;
        for i in 0..480 {
            let x = (2.0 * std::f32::consts::PI * 20_000.0 * i as f32 / 48_000.0).sin();
            let y = aa.process(x);
            if i >= 120 {
                in_peak = in_peak.max(x.abs());
                out_peak = out_peak.max(y.abs());
            }
        }
        assert!(out_peak < in_peak * 0.2, "AA filter did not attenuate 20 kHz: {out_peak}");

        assert_eq!(VoiceNrMode::default(), VoiceNrMode::Clear);
        assert_eq!(VoiceNrMode::from_u8(0), VoiceNrMode::Clear);
        assert_eq!(VoiceNrMode::from_u8(1), VoiceNrMode::Aggressive);
        assert!(VoiceNrMode::Clear.params().2 >= 0.20);
        assert!(VoiceNrMode::Aggressive.params().2 >= 0.20);
    }

    #[test]
    fn codec_caps_negotiation_and_legacy_fallback() {
        let pkt = encode_codec_caps(CAP_ADPCM_16K | CAP_OPUS_16K | CAP_OPUS_24K | CAP_INBAND_FEC);
        assert_eq!(&pkt[0..4], &MAGIC);
        assert_eq!(pkt[4], PKT_CODEC_CAPS);
        assert_eq!(
            parse_codec_caps(&[CAP_ADPCM_16K | CAP_OPUS_16K, CAP_ADPCM_16K]),
            Some((CAP_ADPCM_16K | CAP_OPUS_16K, CAP_ADPCM_16K))
        );
        assert_eq!(parse_codec_caps(&[CAP_ADPCM_16K]), None);
        // Legacy room without OPUS_16K strips all Opus/FEC/DTX bits and keeps ADPCM.
        assert_eq!(
            negotiate_room_caps(CAP_ADPCM_16K | CAP_OPUS_16K | CAP_OPUS_24K, CAP_ADPCM_16K | CAP_OPUS_24K),
            CAP_ADPCM_16K
        );
        // Modern relay + Opus room enables Opus 24k + FEC + DTX.
        let both = CAP_ADPCM_16K | CAP_OPUS_16K | CAP_OPUS_24K | CAP_INBAND_FEC | CAP_DTX;
        assert_eq!(negotiate_room_caps(both, both), both);
        // Old relay without OPUS_16K forces ADPCM even if peer advertises Opus.
        assert_eq!(negotiate_room_caps(CAP_ADPCM_16K, both), CAP_ADPCM_16K);
    }

    #[test]
    fn megaphone_requires_admin_flag() {
        let eng = VoiceEngine::new();
        assert!(!eng.toggle_megaphone());
        eng.set_megaphone(true);
        assert!(!eng.snapshot().megaphone);

        eng.shared.is_admin.store(true, Ordering::Release);
        assert!(eng.toggle_megaphone());
        assert!(eng.snapshot().megaphone);
        assert!(!eng.toggle_megaphone());
        assert!(!eng.snapshot().megaphone);
    }

    #[test]
    fn simultaneous_speakers_mix_into_single_frame_with_plc() {
        let mut mixer = PcAudioMixer::new();
        let pcm_a = vec![16_000i16; FRAME_SAMPLES];
        let pcm_b = vec![16_000i16; FRAME_SAMPLES];
        for seq in 1..=JITTER_TARGET_FRAMES as u32 {
            mixer.push_frame(seq, "PlayerA", pcm_a.clone(), 0.9, -0.8);
            mixer.push_frame(seq, "Chisa", pcm_b.clone(), 0.9, 0.8);
        }
        let mut out = VecDeque::new();
        assert_eq!(mixer.mix_next_frame(&mut out), 2);
        assert_eq!(out.len(), FRAME_SAMPLES);
        assert!(out.iter().all(|&(l, r)| l.abs() <= 1.0 && r.abs() <= 1.0 && l > 0.1 && r > 0.1));

        // Drain remaining 3 real frames, then verify PLC_MAX_FRAMES decayed PLC frames.
        for _ in 1..JITTER_TARGET_FRAMES {
            out.clear();
            assert_eq!(mixer.mix_next_frame(&mut out), 2);
        }
        for _ in 0..PLC_MAX_FRAMES {
            out.clear();
            assert_eq!(mixer.mix_next_frame(&mut out), 2);
            assert_eq!(out.len(), FRAME_SAMPLES);
        }
        out.clear();
        assert_eq!(mixer.mix_next_frame(&mut out), 0); // Re-primes after PLC exhaustion
    }
}

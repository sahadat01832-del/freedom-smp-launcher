//! Lightweight DSP, resampling, VAD, and paced IMA-ADPCM playback queue for AI NPCs.
//!
//! All math is allocation-light and safe for low-RAM ARMv7 devices (Galaxy A6+).

use std::collections::VecDeque;

use pumpkin_voice_core::codec::{AdpcmState, FRAME_SAMPLES};

pub const GEMINI_INPUT_RATE: u32 = 16_000;
#[cfg(test)]
pub const GEMINI_OUTPUT_RATE: u32 = 24_000;
/// Maximum queued 20 ms frames (~12 seconds of audio) to bound RAM on ARMv7.
pub const MAX_PLAYBACK_QUEUE_FRAMES: usize = 600;
/// Hold turn start until 4 frames (80 ms) are buffered or `TurnComplete` arrives.
/// Clients already hold an 80 ms jitter buffer + PLC, giving ~160 ms end-to-end cushion.
pub const TURN_PREBUFFER_FRAMES: usize = 4;
/// Echo-proof barge-in: require 12 consecutive loud frames (240 ms) after grace window.
pub const BARGE_IN_MIN_FRAMES: u32 = 12;
/// Grace window right after NPC starts speaking (30 * 20 ms = 600 ms).
pub const BARGE_IN_GRACE_FRAMES: u32 = 30;
/// Cooldown after a barge-in fires (25 * 20 ms = 500 ms) so playback isn't chopped repeatedly.
pub const BARGE_IN_COOLDOWN_FRAMES: u32 = 25;
/// Hard floor for echo-proof barge-in threshold.
pub const BARGE_IN_MIN_THRESHOLD: f32 = 0.12;
pub const DEFAULT_BARGE_IN_THRESHOLD: f32 = 0.14;
/// Empty-pop ticks tolerated mid-turn (~240 ms) before re-arming the 160 ms turn pre-buffer.
const MID_TURN_UNDERRUN_RESET_TICKS: u32 = 12;

/// Computes normalized RMS energy `[0.0, 1.0]` of a 16-bit PCM frame.
#[inline]
pub fn pcm_rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for &s in samples {
        let x = s as f64 / 32768.0;
        sum += x * x;
    }
    (sum / samples.len() as f64).sqrt() as f32
}

/// Decodes little-endian signed 16-bit PCM bytes into `i16` samples.
pub fn pcm_i16_from_le_bytes(bytes: &[u8], out: &mut Vec<i16>) {
    let pairs = bytes.len() / 2;
    out.reserve(pairs);
    for chunk in bytes.chunks_exact(2) {
        out.push(i16::from_le_bytes([chunk[0], chunk[1]]));
    }
}

/// Encodes `i16` samples into little-endian bytes for Gemini `realtimeInput.audio`.
pub fn pcm_i16_to_le_bytes(samples: &[i16], out: &mut Vec<u8>) {
    out.reserve(samples.len() * 2);
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
}

/// Streaming 24 kHz -> 16 kHz (3:2 ratio) downsampler with a gentle 3-tap low-pass
/// anti-aliasing filter (`[0.25, 0.5, 0.25]`) and fractional linear interpolation.
/// Preserves continuity across arbitrary Gemini WebSocket chunk boundaries.
#[derive(Clone, Debug)]
pub struct Resampler24To16 {
    prev_prev: f32,
    prev: f32,
    /// Input position within the filtered stream (advances by `1.5` per output sample).
    phase: f64,
    buf: Vec<f32>,
    primed: bool,
}

impl Default for Resampler24To16 {
    fn default() -> Self {
        Self::new()
    }
}

impl Resampler24To16 {
    pub fn new() -> Self {
        Self {
            prev_prev: 0.0,
            prev: 0.0,
            phase: 0.0,
            buf: Vec::with_capacity(1024),
            primed: false,
        }
    }

    pub fn reset(&mut self) {
        self.prev_prev = 0.0;
        self.prev = 0.0;
        self.phase = 0.0;
        self.buf.clear();
        self.primed = false;
    }

    /// Pushes 24 kHz mono PCM samples and appends resampled 16 kHz samples into `out`.
    pub fn push(&mut self, input: &[i16], out: &mut Vec<i16>) {
        if input.is_empty() {
            return;
        }
        // Apply causal 3-tap smoothing LPF to suppress energy above 8 kHz Nyquist.
        for &raw in input {
            let x = raw as f32;
            if !self.primed {
                self.prev_prev = x;
                self.prev = x;
                self.primed = true;
            }
            let y = 0.25 * self.prev_prev + 0.5 * self.prev + 0.25 * x;
            self.prev_prev = self.prev;
            self.prev = x;
            self.buf.push(y);
        }

        // Interpolate at steps of 24000/16000 = 1.5 input samples.
        let step = 1.5f64;
        while self.phase + 1.0 < self.buf.len() as f64 {
            let idx = self.phase.floor() as usize;
            let frac = (self.phase - idx as f64) as f32;
            let s0 = self.buf[idx];
            let s1 = self.buf[idx + 1];
            let interp = s0 + (s1 - s0) * frac;
            out.push(interp.round().clamp(-32768.0, 32767.0) as i16);
            self.phase += step;
        }

        // Drop consumed samples while keeping the current fractional anchor.
        let drop_count = self.phase.floor() as usize;
        if drop_count > 0 && drop_count <= self.buf.len() {
            self.buf.drain(0..drop_count);
            self.phase -= drop_count as f64;
        }
    }
}

/// Lightweight VAD & echo-proof barge-in detector operating on 20 ms 16 kHz frames.
#[derive(Clone, Debug)]
pub struct VadDetector {
    threshold: f32,
    barge_in_threshold: f32,
    hangover_frames: u32,
    hangover_remaining: u32,
    barge_in_streak: u32,
    barge_in_min_frames: u32,
    was_speaking: bool,
    grace_remaining: u32,
    barge_in_cooldown_remaining: u32,
}

impl VadDetector {
    pub fn new(threshold: f32, barge_in_threshold: f32) -> Self {
        let thr = threshold.clamp(0.003, 0.5);
        let floor = (thr * 3.0).max(BARGE_IN_MIN_THRESHOLD).min(0.6);
        Self {
            threshold: thr,
            barge_in_threshold: barge_in_threshold.max(floor).clamp(floor, 0.6),
            hangover_frames: 16, // 320 ms hold so syllables don't chop
            hangover_remaining: 0,
            barge_in_streak: 0,
            barge_in_min_frames: BARGE_IN_MIN_FRAMES,
            was_speaking: false,
            grace_remaining: 0,
            barge_in_cooldown_remaining: 0,
        }
    }

    pub fn update_thresholds(&mut self, threshold: f32, barge_in_threshold: f32) {
        self.threshold = threshold.clamp(0.003, 0.5);
        let floor = (self.threshold * 3.0).max(BARGE_IN_MIN_THRESHOLD).min(0.6);
        self.barge_in_threshold = barge_in_threshold.max(floor).clamp(floor, 0.6);
    }

    /// Evaluates one frame. Returns `(voice_active, trigger_barge_in)`.
    pub fn analyze(&mut self, pcm: &[i16], npc_is_speaking: bool) -> (bool, bool) {
        if self.barge_in_cooldown_remaining > 0 {
            self.barge_in_cooldown_remaining -= 1;
        }
        if npc_is_speaking && !self.was_speaking {
            self.grace_remaining = BARGE_IN_GRACE_FRAMES;
            self.barge_in_streak = 0;
        } else if !npc_is_speaking {
            self.grace_remaining = 0;
            self.barge_in_streak = 0;
        }
        self.was_speaking = npc_is_speaking;

        let rms = pcm_rms(pcm);
        let active_now = rms >= self.threshold;
        if active_now {
            self.hangover_remaining = self.hangover_frames;
        } else if self.hangover_remaining > 0 {
            self.hangover_remaining -= 1;
        }

        let mut trigger_barge_in = false;
        if npc_is_speaking {
            if self.grace_remaining > 0 {
                self.grace_remaining -= 1;
                self.barge_in_streak = 0;
            } else if self.barge_in_cooldown_remaining > 0 {
                self.barge_in_streak = 0;
            } else if rms >= self.barge_in_threshold {
                self.barge_in_streak = self.barge_in_streak.saturating_add(1);
                if self.barge_in_streak >= self.barge_in_min_frames {
                    trigger_barge_in = true;
                    self.barge_in_streak = 0;
                    self.barge_in_cooldown_remaining = BARGE_IN_COOLDOWN_FRAMES;
                }
            } else {
                self.barge_in_streak = 0;
            }
        }

        (active_now || self.hangover_remaining > 0, trigger_barge_in)
    }
}

/// Paced 20 ms IMA-ADPCM output queue with 160 ms turn pre-buffer and
/// generation-guarded instant barge-in flush.
pub struct PlaybackQueue {
    resampler: Resampler24To16,
    pending_pcm16: Vec<i16>,
    adpcm_enc: AdpcmState,
    frames: VecDeque<Vec<u8>>,
    generation: u64,
    seq: u32,
    turn_started: bool,
    turn_complete: bool,
    mid_turn_empty_ticks: u32,
}

impl Default for PlaybackQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackQueue {
    pub fn new() -> Self {
        Self {
            resampler: Resampler24To16::new(),
            pending_pcm16: Vec::with_capacity(FRAME_SAMPLES * 4),
            adpcm_enc: AdpcmState::new(),
            frames: VecDeque::with_capacity(64),
            generation: 0,
            seq: 1,
            turn_started: false,
            turn_complete: false,
            mid_turn_empty_ticks: 0,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Feeds 24 kHz mono PCM from Gemini and encodes complete 20 ms (320-sample) IMA-ADPCM frames.
    /// Returns the number of newly queued ADPCM frames.
    pub fn push_gemini_pcm24(&mut self, expected_gen: u64, pcm24: &[i16]) -> usize {
        if expected_gen != self.generation || pcm24.is_empty() {
            return 0;
        }
        self.resampler.push(pcm24, &mut self.pending_pcm16);
        self.drain_complete_frames()
    }

    /// Flushes any trailing partial frame (< 320 samples) at `turnComplete` with zero-padding
    /// and releases the turn pre-buffer even for short utterances (< 8 frames).
    pub fn flush_tail(&mut self, expected_gen: u64) -> usize {
        if expected_gen != self.generation {
            return 0;
        }
        self.turn_complete = true;
        if self.pending_pcm16.is_empty() {
            return 0;
        }
        if self.pending_pcm16.len() < FRAME_SAMPLES {
            self.pending_pcm16.resize(FRAME_SAMPLES, 0);
        }
        self.drain_complete_frames()
    }

    fn drain_complete_frames(&mut self) -> usize {
        let mut pushed = 0usize;
        while self.pending_pcm16.len() >= FRAME_SAMPLES {
            let mut frame_bytes = Vec::with_capacity(4 + FRAME_SAMPLES / 2);
            self.adpcm_enc
                .encode_frame(&self.pending_pcm16[..FRAME_SAMPLES], &mut frame_bytes);
            self.pending_pcm16.drain(0..FRAME_SAMPLES);
            if self.frames.len() >= MAX_PLAYBACK_QUEUE_FRAMES {
                self.frames.pop_front();
            }
            self.frames.push_back(frame_bytes);
            pushed += 1;
        }
        pushed
    }

    /// Pops the next 20 ms ADPCM frame along with its monotonic sequence number.
    /// At the start of a new turn, waits until `TURN_PREBUFFER_FRAMES` (160 ms) are
    /// queued OR `flush_tail` (`turnComplete`) has fired.
    /// During an active turn, brief chunk gaps do NOT re-arm the 160 ms pre-buffer.
    pub fn pop_frame(&mut self) -> Option<(u32, Vec<u8>)> {
        if self.frames.is_empty() {
            if self.turn_complete {
                self.turn_started = false;
                self.turn_complete = false;
                self.mid_turn_empty_ticks = 0;
            } else if self.turn_started {
                self.mid_turn_empty_ticks = self.mid_turn_empty_ticks.saturating_add(1);
                if self.mid_turn_empty_ticks >= MID_TURN_UNDERRUN_RESET_TICKS {
                    self.turn_started = false;
                    self.mid_turn_empty_ticks = 0;
                }
            }
            return None;
        }
        self.mid_turn_empty_ticks = 0;
        if !self.turn_started {
            if self.frames.len() >= TURN_PREBUFFER_FRAMES || self.turn_complete {
                self.turn_started = true;
            } else {
                return None;
            }
        }
        let frame = self.frames.pop_front()?;
        if self.frames.is_empty() && self.turn_complete {
            self.turn_started = false;
            self.turn_complete = false;
        }
        let s = self.seq;
        self.seq = self.seq.wrapping_add(1);
        Some((s, frame))
    }

    /// Immediately cancels all queued and partial audio (barge-in or `interrupted` event).
    /// Increments generation so late in-flight packets from the old turn are ignored.
    pub fn interrupt_and_flush(&mut self) -> u64 {
        self.frames.clear();
        self.pending_pcm16.clear();
        self.resampler.reset();
        self.adpcm_enc = AdpcmState::new();
        self.turn_started = false;
        self.turn_complete = false;
        self.mid_turn_empty_ticks = 0;
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_voice_core::codec::ENCODED_FRAME_BYTES;

    fn sine_wave(sample_rate: u32, freq_hz: f32, count: usize, amp: f32) -> Vec<i16> {
        (0..count)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                ((2.0 * std::f32::consts::PI * freq_hz * t).sin() * amp).clamp(-32768.0, 32767.0)
                    as i16
            })
            .collect()
    }

    #[test]
    fn resampler_24k_to_16k_ratio_and_chunk_continuity() {
        let pcm24 = sine_wave(GEMINI_OUTPUT_RATE, 440.0, 2400, 14_000.0); // 100 ms
        let mut whole = Resampler24To16::new();
        let mut out_whole = Vec::new();
        whole.push(&pcm24, &mut out_whole);

        // Expect ~1600 output samples (within 2 samples due to lookahead window).
        assert!(
            (out_whole.len() as isize - 1600).abs() <= 2,
            "unexpected output len: {}",
            out_whole.len()
        );

        // Chunked push must match whole push exactly.
        let mut chunked = Resampler24To16::new();
        let mut out_chunked = Vec::new();
        for c in pcm24.chunks(137) {
            chunked.push(c, &mut out_chunked);
        }
        assert_eq!(out_whole, out_chunked);

        // Check zero-crossings estimate ~440 Hz (88 crossings per 100 ms -> ~44 rising edges).
        let rising_edges = out_whole
            .windows(2)
            .filter(|w| w[0] < 0 && w[1] >= 0)
            .count();
        assert!(
            (rising_edges as isize - 44).abs() <= 2,
            "expected ~44 cycles in 100ms, got {rising_edges}"
        );
    }

    #[test]
    fn vad_gates_silence_and_debounces_barge_in() {
        let mut vad = VadDetector::new(0.025, DEFAULT_BARGE_IN_THRESHOLD);
        let silence = vec![0i16; FRAME_SAMPLES];
        let loud = sine_wave(GEMINI_INPUT_RATE, 300.0, FRAME_SAMPLES, 12_000.0);

        assert_eq!(vad.analyze(&silence, false), (false, false));

        // During the 600 ms grace window (30 frames), even loud echo must NOT trigger barge-in.
        for _ in 0..BARGE_IN_GRACE_FRAMES {
            let (active, barge) = vad.analyze(&loud, true);
            assert!(active);
            assert!(!barge);
        }

        // After grace window, require 12 consecutive loud frames (240 ms).
        for _ in 0..(BARGE_IN_MIN_FRAMES - 1) {
            let (active, barge) = vad.analyze(&loud, true);
            assert!(active);
            assert!(!barge);
        }
        let (active_hit, barge_hit) = vad.analyze(&loud, true);
        assert!(active_hit);
        assert!(barge_hit);

        // Cooldown suppresses repeated immediate barge-in chop storms.
        for _ in 0..BARGE_IN_MIN_FRAMES {
            let (_, barge_cd) = vad.analyze(&loud, true);
            assert!(!barge_cd);
        }

        // Hangover keeps VAD active right after speech ends.
        let (active_tail, barge_tail) = vad.analyze(&silence, false);
        assert!(active_tail);
        assert!(!barge_tail);
    }

    #[test]
    fn playback_queue_keeps_mid_turn_flow_without_reprebuffering() {
        let mut q = PlaybackQueue::new();
        let gen0 = q.generation();
        let pcm24_big = sine_wave(GEMINI_OUTPUT_RATE, 500.0, 4800, 10_000.0); // ~10 frames
        assert!(q.push_gemini_pcm24(gen0, &pcm24_big) >= TURN_PREBUFFER_FRAMES);
        while q.pop_frame().is_some() {}
        // Brief empty gap (2 ticks = 40 ms) mid-turn must NOT re-arm 160 ms pre-buffer.
        assert!(q.pop_frame().is_none());
        assert!(q.pop_frame().is_none());
        let pcm24_small = sine_wave(GEMINI_OUTPUT_RATE, 500.0, 960, 10_000.0); // ~2 frames
        assert!(q.push_gemini_pcm24(gen0, &pcm24_small) >= 1);
        assert!(q.pop_frame().is_some());
    }

    #[test]
    fn playback_queue_prebuffers_eight_frames_or_releases_on_turn_complete() {
        let mut q = PlaybackQueue::new();
        let gen0 = q.generation();
        let pcm24 = sine_wave(GEMINI_OUTPUT_RATE, 500.0, 1200, 10_000.0); // ~2 frames (< 4)
        let pushed = q.push_gemini_pcm24(gen0, &pcm24);
        assert!(pushed < TURN_PREBUFFER_FRAMES);
        // Must hold playback until 4 frames queued OR turnComplete arrives.
        assert!(q.pop_frame().is_none());

        // Reaching >= 4 frames unlocks steady 20 ms playback.
        let _ = q.push_gemini_pcm24(gen0, &pcm24);
        assert!(q.len() >= TURN_PREBUFFER_FRAMES);
        assert!(q.pop_frame().is_some());

        // Short turn released immediately by flush_tail (turnComplete).
        let gen1 = q.interrupt_and_flush();
        assert!(q.push_gemini_pcm24(gen1, &pcm24) >= 2);
        assert!(q.pop_frame().is_none());
        let _ = q.flush_tail(gen1);
        assert!(q.pop_frame().is_some());
    }

    #[test]
    fn playback_queue_paces_adpcm_frames_and_flushes_on_barge_in() {
        let mut q = PlaybackQueue::new();
        let gen0 = q.generation();

        // 60 ms at 24 kHz = 1440 samples -> ~960 samples at 16 kHz -> 2-3 complete 320-sample frames.
        let pcm24 = sine_wave(GEMINI_OUTPUT_RATE, 500.0, 1440, 10_000.0);
        let pushed = q.push_gemini_pcm24(gen0, &pcm24);
        let tail = q.flush_tail(gen0);
        assert!(pushed >= 2);
        assert_eq!(q.len(), pushed + tail);

        let (seq1, f1) = q.pop_frame().unwrap();
        assert_eq!(seq1, 1);
        assert_eq!(f1.len(), ENCODED_FRAME_BYTES);

        // Barge-in immediately flushes queue and invalidates stale generation.
        let gen1 = q.interrupt_and_flush();
        assert!(gen1 > gen0);
        assert!(q.is_empty());

        // Late chunk tagged with old generation MUST be ignored.
        assert_eq!(q.push_gemini_pcm24(gen0, &pcm24), 0);
        assert!(q.is_empty());

        // New generation resumes cleanly with monotonic sequence numbers once turn completes.
        assert!(q.push_gemini_pcm24(gen1, &pcm24) >= 2);
        let _ = q.flush_tail(gen1);
        let (seq2, f2) = q.pop_frame().unwrap();
        assert!(seq2 > seq1);
        assert_eq!(f2.len(), ENCODED_FRAME_BYTES);
    }
}

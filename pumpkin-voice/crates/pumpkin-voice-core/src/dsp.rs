//! Voice DSP pipeline for 16 kHz mono PCM:
//! - 80 Hz High-Pass Filter (cuts fan/wind rumble)
//! - Spectral noise suppression (256-point STFT, adaptive noise profile, smooth gains)
//! - Smooth Attack/Hold/Release noise gate (VAD), bypassable for PTT
//! - Gentle automatic gain control (lifts quiet voices after denoise)
//! - Soft-clipping limiter to prevent harsh shouting distortion

use std::f32::consts::PI;

const FFT_SIZE: usize = 256;
const FFT_HOP: usize = 128;
const FFT_BINS: usize = FFT_SIZE / 2 + 1;
/// Soft spectral gain floor for natural "Clear / Studio" voice (zero metallic/underwater artifacts).
pub const DENOISER_FLOOR_CLEAR: f32 = 0.22;
/// Slightly tighter spectral gain floor for "Aggressive NR" mode (kept >= 0.20 for clean consonants).
pub const DENOISER_FLOOR_AGGRESSIVE: f32 = 0.20;

/// 2nd-order Butterworth low-pass biquad filter (zero heap allocations).
/// Use before downsampling `48 kHz` audio to `24 kHz` (cutoff ~10.5 kHz) or `16 kHz` (cutoff ~7.2 kHz)
/// to suppress aliasing distortion.
#[derive(Clone, Debug)]
pub struct LowPassFilter {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl LowPassFilter {
    pub fn butterworth(sample_rate: f32, cutoff_hz: f32) -> Self {
        let fc = cutoff_hz.clamp(100.0, sample_rate * 0.45);
        let k = (PI * fc / sample_rate).tan();
        let norm = 1.0 / (1.0 + std::f32::consts::SQRT_2 * k + k * k);
        let b0 = k * k * norm;
        let b1 = 2.0 * b0;
        let b2 = b0;
        let a1 = 2.0 * (k * k - 1.0) * norm;
        let a2 = (1.0 - std::f32::consts::SQRT_2 * k + k * k) * norm;
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Anti-aliased 48 kHz -> 24 kHz (2:1) mono downsampler with a 10.5 kHz Butterworth LPF.
pub fn downsample_48k_to_24k(lpf: &mut LowPassFilter, input: &[i16], out: &mut Vec<i16>) {
    out.clear();
    out.reserve(input.len() / 2);
    let mut i = 0usize;
    while i + 1 < input.len() {
        let _ = lpf.process_sample(f32::from(input[i]) / 32768.0);
        let y = lpf.process_sample(f32::from(input[i + 1]) / 32768.0);
        out.push((y.clamp(-1.0, 1.0) * 32767.0).round() as i16);
        i += 2;
    }
}

/// Anti-aliased 48 kHz -> 16 kHz (3:1) mono downsampler with a 7.2 kHz Butterworth LPF.
pub fn downsample_48k_to_16k(lpf: &mut LowPassFilter, input: &[i16], out: &mut Vec<i16>) {
    out.clear();
    out.reserve(input.len() / 3);
    let mut i = 0usize;
    while i + 2 < input.len() {
        let _ = lpf.process_sample(f32::from(input[i]) / 32768.0);
        let _ = lpf.process_sample(f32::from(input[i + 1]) / 32768.0);
        let y = lpf.process_sample(f32::from(input[i + 2]) / 32768.0);
        out.push((y.clamp(-1.0, 1.0) * 32767.0).round() as i16);
        i += 3;
    }
}

/// Lightweight real-time spectral noise canceller (16 kHz, 20 ms frames).
/// Keeps a per-bin noise profile updated on noise-like frames (spectral flatness),
/// then applies smoothed spectral subtraction with a softened gain floor (>= 0.20).
#[derive(Clone, Debug)]
pub struct SpectralDenoiser {
    in_buf: Vec<f32>,
    out_buf: Vec<f32>,
    ola: [f32; FFT_HOP],
    window: [f32; FFT_SIZE],
    noise_psd: [f32; FFT_BINS],
    prev_gain: [f32; FFT_BINS],
    gain_floor: f32,
    initialized: bool,
}

impl SpectralDenoiser {
    pub fn new() -> Self {
        let mut window = [0.0f32; FFT_SIZE];
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 - 0.5 * (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos();
        }
        let mut den = Self {
            // 256-sample prefill keeps a steady 8 ms latency and equal input/output rate.
            in_buf: vec![0.0; FFT_SIZE],
            out_buf: Vec::with_capacity(FFT_SIZE * 3),
            ola: [0.0; FFT_HOP],
            window,
            noise_psd: [1e-8; FFT_BINS],
            prev_gain: [1.0; FFT_BINS],
            gain_floor: DENOISER_FLOOR_CLEAR,
            initialized: false,
        };
        den.reset();
        den
    }

    pub fn set_gain_floor(&mut self, floor: f32) {
        self.gain_floor = floor.clamp(DENOISER_FLOOR_AGGRESSIVE, 0.85);
    }

    pub fn gain_floor(&self) -> f32 {
        self.gain_floor
    }

    pub fn reset(&mut self) {
        self.in_buf.clear();
        self.in_buf.resize(FFT_SIZE, 0.0);
        self.out_buf.clear();
        self.ola = [0.0; FFT_HOP];
        self.noise_psd = [1e-8; FFT_BINS];
        self.prev_gain = [1.0; FFT_BINS];
        self.initialized = false;
    }

    /// Processes a 16 kHz i16 PCM frame in-place. Output length equals input length.
    pub fn process_frame(&mut self, pcm: &mut [i16]) {
        if pcm.is_empty() {
            return;
        }
        self.in_buf
            .extend(pcm.iter().map(|&s| f32::from(s) / 32768.0));
        let mut frame = [0.0f32; FFT_SIZE];
        while self.in_buf.len() >= FFT_SIZE {
            frame.copy_from_slice(&self.in_buf[..FFT_SIZE]);
            self.in_buf.drain(..FFT_HOP);
            let mut out = [0.0f32; FFT_HOP];
            self.process_band_frame(&frame, &mut out);
            self.out_buf.extend_from_slice(&out);
        }
        let n = pcm.len();
        if self.out_buf.len() >= n {
            for (i, s) in pcm.iter_mut().enumerate() {
                *s = (self.out_buf[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
            }
            self.out_buf.drain(..n);
        } else {
            let avail = self.out_buf.len();
            for (i, s) in pcm.iter_mut().enumerate() {
                *s = if i < avail {
                    (self.out_buf[i].clamp(-1.0, 1.0) * 32767.0).round() as i16
                } else {
                    0
                };
            }
            self.out_buf.clear();
        }
        // Safety valve against runaway buffering if a caller feeds odd frame sizes.
        if self.out_buf.len() > FFT_SIZE * 4 {
            let drop_n = self.out_buf.len() - FFT_SIZE;
            self.out_buf.drain(..drop_n);
        }
    }

    fn process_band_frame(&mut self, input: &[f32; FFT_SIZE], out: &mut [f32; FFT_HOP]) {
        let mut re = [0.0f32; FFT_SIZE];
        let mut im = [0.0f32; FFT_SIZE];
        for i in 0..FFT_SIZE {
            re[i] = input[i] * self.window[i];
        }
        fft_radix2(&mut re, &mut im, false);

        let mut pow = [0.0f32; FFT_BINS];
        for k in 0..FFT_BINS {
            pow[k] = re[k] * re[k] + im[k] * im[k];
        }

        // Spectral flatness over the speech band tells broadband noise from tonal speech.
        let mut log_sum = 0.0f32;
        let mut lin_sum = 0.0f32;
        let mut count = 0usize;
        for &p in &pow[2..110] {
            log_sum += (p + 1e-12).ln();
            lin_sum += p;
            count += 1;
        }
        let flatness = if count > 0 && lin_sum > 1e-12 {
            ((log_sum / count as f32).exp() / (lin_sum / count as f32)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        if !self.initialized {
            for k in 0..FFT_BINS {
                self.noise_psd[k] = (pow[k] * 0.03).max(1e-9);
                self.prev_gain[k] = 1.0;
            }
            self.initialized = true;
        }

        let noise_like = flatness > 0.30;
        let alpha = if noise_like { 0.12 } else { 0.002 };
        for k in 0..FFT_BINS {
            // Limit per-frame upward adaptation so a loud transient cannot poison the profile.
            let target = pow[k].min(self.noise_psd[k] * 4.0 + 1e-8);
            self.noise_psd[k] = ((1.0 - alpha) * self.noise_psd[k] + alpha * target).max(1e-9);
        }

        for k in 0..FFT_BINS {
            let raw_gain = if k == 0 {
                1.0
            } else {
                let p = pow[k];
                let noise = self.noise_psd[k];
                let g = (1.0 - 1.8 * noise / p.max(1e-12)).max(0.0).sqrt();
                if p <= noise * 1.9 { 0.0 } else { g }
            };
            let prev = self.prev_gain[k];
            let coeff = if raw_gain > prev { 0.55 } else { 0.25 };
            let smoothed = prev + (raw_gain - prev) * coeff;
            self.prev_gain[k] = smoothed;
            let gain = if k == 0 {
                1.0
            } else {
                smoothed.max(self.gain_floor)
            };
            re[k] *= gain;
            im[k] *= gain;
        }

        // Rebuild Hermitian symmetry for the inverse real FFT.
        for k in 1..FFT_BINS - 1 {
            let m = FFT_SIZE - k;
            re[m] = re[k];
            im[m] = -im[k];
        }
        im[0] = 0.0;
        im[FFT_BINS - 1] = 0.0;

        fft_radix2(&mut re, &mut im, true);
        for i in 0..FFT_HOP {
            out[i] = self.ola[i] + re[i];
        }
        for i in 0..FFT_HOP {
            self.ola[i] = re[FFT_HOP + i];
        }
    }
}

impl Default for SpectralDenoiser {
    fn default() -> Self {
        Self::new()
    }
}

fn fft_radix2(re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE], inverse: bool) {
    let mut j = 0usize;
    for i in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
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
    while len <= FFT_SIZE {
        let ang = 2.0 * PI / len as f32 * if inverse { 1.0 } else { -1.0 };
        let (wlen_i, wlen_r) = ang.sin_cos();
        let half = len / 2;
        let mut i = 0usize;
        while i < FFT_SIZE {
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
        let inv = 1.0 / FFT_SIZE as f32;
        for i in 0..FFT_SIZE {
            re[i] *= inv;
            im[i] *= inv;
        }
    }
}


/// True when a frame has the high zero-crossing rate typical of hiss/noise.
fn is_noise_like(pcm: &[i16]) -> bool {
    if pcm.len() < 16 {
        return false;
    }
    let mut crossings = 0usize;
    let mut prev = pcm[0];
    for &s in &pcm[1..] {
        if (s >= 0) != (prev >= 0) {
            crossings += 1;
        }
        prev = s;
    }
    crossings as f32 / pcm.len() as f32 > 0.30
}

#[derive(Clone, Debug)]
pub struct VoiceDsp {
    hpf_alpha: f32,
    hpf_prev_in: f32,
    hpf_prev_out: f32,
    gate_threshold: f32,
    gate_gain: f32,
    hold_frames: u32,
    hold_remaining: u32,
    noise_suppression: bool,
    denoiser: SpectralDenoiser,
    agc_gain: f32,
}

impl Default for VoiceDsp {
    fn default() -> Self {
        Self::new(0.025)
    }
}

impl VoiceDsp {
    pub fn new(gate_threshold: f32) -> Self {
        // 1st-order HPF at ~80 Hz for 16 kHz sample rate: alpha = RC / (RC + dt)
        Self {
            hpf_alpha: 0.9695,
            hpf_prev_in: 0.0,
            hpf_prev_out: 0.0,
            gate_threshold: gate_threshold.clamp(0.0, 0.5),
            gate_gain: 0.0,
            hold_frames: 12, // 240 ms hold at 20 ms/frame
            hold_remaining: 0,
            noise_suppression: true,
            denoiser: SpectralDenoiser::new(),
            agc_gain: 1.0,
        }
    }

    pub fn set_gate_threshold(&mut self, threshold: f32) {
        self.gate_threshold = threshold.clamp(0.0, 0.5);
    }

    pub fn set_noise_suppression(&mut self, enabled: bool) {
        if enabled && !self.noise_suppression {
            self.denoiser.reset();
        }
        self.noise_suppression = enabled;
    }

    pub fn noise_suppression(&self) -> bool {
        self.noise_suppression
    }

    /// Switches between natural "Clear / Studio" suppression (floor 0.22) and
    /// slightly stronger "Aggressive NR" (floor 0.20, still >= 0.20 to avoid artifacts).
    pub fn set_aggressive_nr(&mut self, aggressive: bool) {
        let floor = if aggressive {
            DENOISER_FLOOR_AGGRESSIVE
        } else {
            DENOISER_FLOOR_CLEAR
        };
        self.denoiser.set_gain_floor(floor);
    }

    pub fn aggressive_nr(&self) -> bool {
        self.denoiser.gain_floor() <= DENOISER_FLOOR_AGGRESSIVE + 0.001
    }

    /// Processes a 20 ms PCM frame in-place. Returns `true` if voice activity passed the gate.
    pub fn process_frame(&mut self, pcm: &mut [i16]) -> bool {
        self.process_frame_with_bypass(pcm, false)
    }

    /// Same as `process_frame`, but `bypass_gate` keeps PTT audio open without muting it
    /// while still running the high-pass filter, noise canceller and limiter.
    pub fn process_frame_with_bypass(&mut self, pcm: &mut [i16], bypass_gate: bool) -> bool {
        if pcm.is_empty() {
            return false;
        }
        let mut energy_sum = 0.0f32;
        for s in pcm.iter_mut() {
            let x = *s as f32 / 32768.0;
            let y = self.hpf_alpha * (self.hpf_prev_out + x - self.hpf_prev_in);
            self.hpf_prev_in = x;
            self.hpf_prev_out = y;
            energy_sum += y * y;
            *s = (y.clamp(-1.0, 1.0) * 32768.0) as i16;
        }
        let rms = (energy_sum / pcm.len() as f32).sqrt();
        let noise_like = is_noise_like(pcm);

        if self.noise_suppression && pcm.len() >= 320 {
            self.denoiser.process_frame(pcm);
        }

        // Clarity: gentle automatic gain control lifts quiet voices. It only runs
        // while the VAD gate is active and the frame is not noise-like (low zero
        // crossing rate), so hiss is never boosted.
        let gate_active = bypass_gate || rms >= self.gate_threshold || self.hold_remaining > 0;
        if self.gate_threshold > 0.0 && gate_active && !noise_like {
            let post_energy: f32 = pcm
                .iter()
                .map(|s| {
                    let v = *s as f32 / 32768.0;
                    v * v
                })
                .sum();
            let post_rms = (post_energy / pcm.len() as f32).sqrt();
            if post_rms > 0.0015 {
                let target = (0.11 / post_rms).clamp(0.85, 2.4);
                self.agc_gain += (target - self.agc_gain) * 0.05;
            } else {
                self.agc_gain += (1.0 - self.agc_gain) * 0.05;
            }
        } else {
            self.agc_gain += (1.0 - self.agc_gain) * 0.10;
        }

        let makeup = self.agc_gain;
        for s in pcm.iter_mut() {
            let x = *s as f32 / 32768.0 * makeup;
            let limited = (x * 1.15).tanh();
            *s = (limited * 32767.0).clamp(-32768.0, 32767.0) as i16;
        }

        if bypass_gate {
            self.hold_remaining = self.hold_frames;
            self.gate_gain = 1.0;
            return true;
        }
        if rms >= self.gate_threshold {
            self.hold_remaining = self.hold_frames;
        } else if self.hold_remaining > 0 {
            self.hold_remaining -= 1;
        }

        let target = if self.hold_remaining > 0 { 1.0 } else { 0.0 };
        let coeff = if target > self.gate_gain { 0.65 } else { 0.25 };
        for s in pcm.iter_mut() {
            self.gate_gain += (target - self.gate_gain) * coeff;
            *s = (*s as f32 * self.gate_gain) as i16;
        }
        self.hold_remaining > 0 || self.gate_gain > 0.05
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_gate_blocks_silence() {
        let mut dsp = VoiceDsp::new(0.05);
        let mut silence = vec![0i16; 320];
        assert!(!dsp.process_frame(&mut silence));
    }

    #[test]
    fn noise_gate_passes_speech() {
        let mut dsp = VoiceDsp::new(0.02);
        let mut loud: Vec<i16> = (0..320)
            .map(|i| ((i as f32 * 0.2).sin() * 10000.0) as i16)
            .collect();
        assert!(dsp.process_frame(&mut loud));
    }

    #[test]
    fn ptt_bypass_does_not_mute_audio() {
        let mut dsp = VoiceDsp::new(0.45);
        let mut quiet: Vec<i16> = (0..320)
            .map(|i| ((i as f32 * 0.25).sin() * 900.0) as i16)
            .collect();
        let out_before = quiet.clone();
        assert!(dsp.process_frame_with_bypass(&mut quiet, true));
        let rms_before = (out_before.iter().map(|&s| (s as f32).powi(2)).sum::<f32>()
            / out_before.len() as f32)
            .sqrt();
        let rms_after = (quiet.iter().map(|&s| (s as f32).powi(2)).sum::<f32>()
            / quiet.len() as f32)
            .sqrt();
        assert!(
            rms_after > rms_before * 0.35,
            "PTT bypass attenuated speech too much: {rms_after} vs {rms_before}"
        );
    }

    #[test]
    fn spectral_denoiser_reduces_noise_and_preserves_speech() {
        let mut state: u32 = 0x1234_5678;
        let mut next_noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 8) as f32 / 8_388_608.0 - 1.0) * 5000.0
        };
        let mut dsp = VoiceDsp::new(0.0);
        let mut input_energy = 0.0f32;
        let mut output_energy = 0.0f32;
        for frame_idx in 0..90 {
            let mut frame: Vec<i16> = (0..320).map(|_| next_noise() as i16).collect();
            if frame_idx >= 70 {
                for &s in &frame {
                    input_energy += (s as f32).powi(2);
                }
            }
            dsp.process_frame(&mut frame);
            if frame_idx >= 70 {
                for &s in &frame {
                    output_energy += (s as f32).powi(2);
                }
            }
        }
        let ratio = (output_energy / input_energy.max(1.0)).sqrt();
        assert!(ratio < 0.50, "white noise was not suppressed enough: ratio={ratio}");

        let mut dsp = VoiceDsp::new(0.0);
        let mut speech_in = 0.0f32;
        let mut speech_out = 0.0f32;
        let mut phase = 0.0f32;
        for frame_idx in 0..90 {
            let mut frame: Vec<i16> = (0..320)
                .map(|_| {
                    phase += 2.0 * PI * 150.0 / 16000.0;
                    let v = phase.sin() * 0.16
                        + (phase * 3.0).sin() * 0.10
                        + (phase * 8.0).sin() * 0.05;
                    (v.clamp(-1.0, 1.0) * 32767.0) as i16
                })
                .collect();
            if frame_idx >= 70 {
                for &s in &frame {
                    speech_in += (s as f32).powi(2);
                }
            }
            dsp.process_frame(&mut frame);
            if frame_idx >= 70 {
                for &s in &frame {
                    speech_out += (s as f32).powi(2);
                }
            }
        }
        let ratio = (speech_out / speech_in.max(1.0)).sqrt();
        assert!(ratio > 0.6, "speech was attenuated too much: ratio={ratio}");
    }

    #[test]
    fn noise_suppression_toggle_disables_denoiser() {
        let mut dsp = VoiceDsp::new(0.0);
        dsp.set_noise_suppression(false);
        assert!(!dsp.noise_suppression());
        let mut frame: Vec<i16> = (0..320)
            .map(|i| ((i as f32 * 0.5).sin() * 5000.0) as i16)
            .collect();
        dsp.process_frame(&mut frame);
        let rms = (frame.iter().map(|&s| (s as f32).powi(2)).sum::<f32>() / 320.0).sqrt();
        assert!(rms > 3000.0);
    }

    #[test]
    fn anti_alias_lpf_attenuates_above_nyquist_on_48k_to_24k() {
        let mut lpf = LowPassFilter::butterworth(48_000.0, 10_500.0);
        // 1 kHz passband tone should stay strong after 48k -> 24k downsampling.
        let pass: Vec<i16> = (0..960)
            .map(|i| ((2.0 * PI * 1000.0 * i as f32 / 48_000.0).sin() * 12000.0) as i16)
            .collect();
        let mut out_pass = Vec::new();
        downsample_48k_to_24k(&mut lpf, &pass, &mut out_pass);
        assert_eq!(out_pass.len(), 480);
        let pass_rms = (out_pass[80..].iter().map(|&s| (s as f32).powi(2)).sum::<f32>()
            / (out_pass.len() - 80) as f32)
            .sqrt();

        // 18 kHz stopband tone (above 12 kHz Nyquist) must be heavily attenuated.
        lpf.reset();
        let stop: Vec<i16> = (0..960)
            .map(|i| ((2.0 * PI * 18_000.0 * i as f32 / 48_000.0).sin() * 12000.0) as i16)
            .collect();
        let mut out_stop = Vec::new();
        downsample_48k_to_24k(&mut lpf, &stop, &mut out_stop);
        let stop_rms = (out_stop[80..].iter().map(|&s| (s as f32).powi(2)).sum::<f32>()
            / (out_stop.len() - 80) as f32)
            .sqrt();
        assert!(pass_rms > 6500.0, "passband attenuated too much: {pass_rms}");
        assert!(stop_rms < pass_rms * 0.45, "stopband leaked: stop={stop_rms} pass={pass_rms}");
    }

    #[test]
    fn denoiser_floor_never_drops_below_soft_minimum() {
        let mut dsp = VoiceDsp::new(0.0);
        assert!((dsp.denoiser.gain_floor() - DENOISER_FLOOR_CLEAR).abs() < 1e-4);
        assert!(dsp.denoiser.gain_floor() >= 0.20);
        dsp.set_aggressive_nr(true);
        assert!(dsp.aggressive_nr());
        assert!(dsp.denoiser.gain_floor() >= 0.20);
        dsp.denoiser.set_gain_floor(0.01);
        assert!(dsp.denoiser.gain_floor() >= 0.20);
    }
}

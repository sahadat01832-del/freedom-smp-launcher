//! Lightweight voice DSP pipeline for 16 kHz mono PCM:
//! - 80 Hz single-pole High-Pass Filter (cuts fan/wind rumble)
//! - Smooth Attack/Hold/Release Noise Gate (VAD)
//! - Soft-clipping limiter to prevent harsh shouting distortion

#[derive(Clone, Debug)]
pub struct VoiceDsp {
    hpf_alpha: f32,
    hpf_prev_in: f32,
    hpf_prev_out: f32,
    gate_threshold: f32,
    gate_gain: f32,
    hold_frames: u32,
    hold_remaining: u32,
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
        }
    }

    pub fn set_gate_threshold(&mut self, threshold: f32) {
        self.gate_threshold = threshold.clamp(0.0, 0.5);
    }

    /// Processes a 20 ms PCM frame in-place. Returns `true` if voice activity passed the gate.
    pub fn process_frame(&mut self, pcm: &mut [i16]) -> bool {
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
            let limited = (y * 1.15).tanh();
            *s = (limited * 32767.0).clamp(-32768.0, 32767.0) as i16;
        }

        let rms = (energy_sum / pcm.len() as f32).sqrt();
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
}

//! Adaptive Jitter Buffer & Multi-Speaker 3D Stereo Mixer.
//! Designed for both the Android JNI client engine and automated integration tests.

use std::collections::{BTreeMap, HashMap};
use crate::codec::{decode_frame, AdpcmState, FRAME_SAMPLES};
use crate::dsp::soft_clip;
use crate::spatial::stereo_gains;

const MAX_JITTER_FRAMES: usize = 10; // 200 ms max buffer per speaker

#[derive(Debug, Clone)]
struct QueuedFrame {
    pcm: [i16; FRAME_SAMPLES],
    gain_q8: u8,
    pan_i8: i8,
}

#[derive(Debug, Clone)]
struct SpeakerChannel {
    queue: BTreeMap<u32, QueuedFrame>,
    next_play_seq: Option<u32>,
    target_depth: usize,
    primed: bool,
    underrun_streak: u8,
    idle_ticks: u32,
    user_volume: f32, // 0.0 .. 2.0 (per-player slider in Players tab)
    local_muted: bool,
    last_pcm_sample: f32,
}

impl Default for SpeakerChannel {
    fn default() -> Self {
        Self {
            queue: BTreeMap::new(),
            next_play_seq: None,
            target_depth: 2, // 40 ms initial jitter target
            primed: false,
            underrun_streak: 0,
            idle_ticks: 0,
            user_volume: 1.0,
            local_muted: false,
            last_pcm_sample: 0.0,
        }
    }
}

#[derive(Debug, Default)]
pub struct StereoVoiceMixer {
    speakers: HashMap<u16, SpeakerChannel>,
    master_volume: f32,
}

impl StereoVoiceMixer {
    pub fn new() -> Self {
        Self {
            speakers: HashMap::new(),
            master_volume: 1.0,
        }
    }

    pub fn set_master_volume(&mut self, vol: f32) {
        self.master_volume = vol.clamp(0.0, 2.0);
    }

    pub fn set_speaker_volume(&mut self, speaker_id: u16, vol: f32) {
        self.speakers
            .entry(speaker_id)
            .or_default()
            .user_volume = vol.clamp(0.0, 2.0);
    }

    pub fn set_speaker_local_mute(&mut self, speaker_id: u16, muted: bool) {
        self.speakers
            .entry(speaker_id)
            .or_default()
            .local_muted = muted;
    }

    /// Push a received `VoiceDown` packet into that speaker's jitter buffer.
    pub fn push_packet(
        &mut self,
        speaker_id: u16,
        seq: u32,
        gain_q8: u8,
        pan_i8: i8,
        adpcm_state: AdpcmState,
        adpcm_data: &[u8],
    ) {
        let ch = self.speakers.entry(speaker_id).or_default();
        ch.idle_ticks = 0;

        // Drop stale frames that arrived after playout cursor
        if let Some(next_seq) = ch.next_play_seq {
            let diff = seq.wrapping_sub(next_seq) as i32;
            if diff < 0 && diff > -1000 {
                return;
            }
            // Large jump (speaker paused and resumed) -> reset cursor cleanly
            if diff.abs() >= 1000 {
                ch.queue.clear();
                ch.next_play_seq = Some(seq);
                ch.primed = false;
            }
        }

        let pcm = decode_frame(adpcm_state, adpcm_data);
        ch.queue.insert(
            seq,
            QueuedFrame {
                pcm,
                gain_q8,
                pan_i8,
            },
        );

        // Trim overflow so latency never drifts
        while ch.queue.len() > MAX_JITTER_FRAMES {
            if let Some((&oldest, _)) = ch.queue.iter().next() {
                ch.queue.remove(&oldest);
                ch.next_play_seq = ch.queue.keys().next().copied();
            }
        }

        if ch.next_play_seq.is_none() {
            ch.next_play_seq = ch.queue.keys().next().copied();
        }
        if !ch.primed && ch.queue.len() >= ch.target_depth {
            ch.primed = true;
        }
    }

    /// Mix one 20 ms stereo interleaved PCM frame (`FRAME_SAMPLES * 2` samples: L0, R0, L1, R1, ...).
    /// Returns number of active speakers contributing audio to this frame.
    pub fn mix_stereo_frame(&mut self, out_interleaved: &mut [i16; FRAME_SAMPLES * 2]) -> usize {
        let mut acc_l = [0.0f32; FRAME_SAMPLES];
        let mut acc_r = [0.0f32; FRAME_SAMPLES];
        let mut active_speakers = 0usize;

        let mut stale_ids = Vec::new();

        for (&speaker_id, ch) in self.speakers.iter_mut() {
            if ch.queue.is_empty() {
                ch.idle_ticks += 1;
                if ch.idle_ticks > 250 {
                    // > 5 seconds silent -> keep user mute/vol if custom, else prune
                    if !ch.local_muted && (ch.user_volume - 1.0).abs() < 1e-3 {
                        stale_ids.push(speaker_id);
                    }
                }
                if ch.primed && ch.idle_ticks > 5 {
                    ch.primed = false;
                    ch.next_play_seq = None;
                }
                continue;
            }

            if !ch.primed {
                // If packets stopped arriving before reaching target_depth, play anyway after 1 tick
                if ch.idle_ticks >= 1 {
                    ch.primed = true;
                } else {
                    ch.idle_ticks += 1;
                    continue;
                }
            }

            let play_seq = match ch.next_play_seq {
                Some(s) => s,
                None => {
                    let first = *ch.queue.keys().next().unwrap();
                    ch.next_play_seq = Some(first);
                    first
                }
            };

            if let Some(frame) = ch.queue.remove(&play_seq) {
                ch.next_play_seq = Some(play_seq.wrapping_add(1));
                ch.underrun_streak = 0;
                if ch.target_depth > 2 && ch.queue.len() >= 4 {
                    ch.target_depth -= 1;
                }

                if ch.local_muted || ch.user_volume <= 0.001 || frame.gain_q8 == 0 {
                    continue;
                }

                let (gl, gr) = stereo_gains(frame.gain_q8, frame.pan_i8);
                let vol = ch.user_volume * self.master_volume;
                let l_scale = gl * vol;
                let r_scale = gr * vol;

                for i in 0..FRAME_SAMPLES {
                    let s = (frame.pcm[i] as f32) / 32768.0;
                    acc_l[i] += s * l_scale;
                    acc_r[i] += s * r_scale;
                }
                ch.last_pcm_sample = (frame.pcm[FRAME_SAMPLES - 1] as f32) / 32768.0;
                active_speakers += 1;
            } else {
                // Packet loss concealment (gentle fade to zero, adaptive jitter target bump)
                ch.next_play_seq = Some(play_seq.wrapping_add(1));
                ch.underrun_streak = ch.underrun_streak.saturating_add(1);
                if ch.underrun_streak == 2 && ch.target_depth < 5 {
                    ch.target_depth += 1;
                }
                if ch.last_pcm_sample.abs() > 0.001 && !ch.local_muted {
                    for i in 0..FRAME_SAMPLES {
                        let decay = 1.0 - (i as f32 / FRAME_SAMPLES as f32);
                        let s = ch.last_pcm_sample * decay * 0.4;
                        acc_l[i] += s;
                        acc_r[i] += s;
                    }
                    ch.last_pcm_sample = 0.0;
                }
                if ch.underrun_streak >= 4 {
                    // Resync to next available packet
                    ch.next_play_seq = ch.queue.keys().next().copied();
                }
            }
        }

        for id in stale_ids {
            self.speakers.remove(&id);
        }

        for i in 0..FRAME_SAMPLES {
            let l = soft_clip(acc_l[i]);
            let r = soft_clip(acc_r[i]);
            out_interleaved[i * 2] = (l * 32767.0).clamp(-32768.0, 32767.0) as i16;
            out_interleaved[i * 2 + 1] = (r * 32767.0).clamp(-32768.0, 32767.0) as i16;
        }

        active_speakers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::AdpcmEncoder;

    #[test]
    fn mixer_reorders_out_of_order_packets_and_pans_stereo() {
        let mut enc = AdpcmEncoder::new();
        let mut tone = [0i16; FRAME_SAMPLES];
        for i in 0..FRAME_SAMPLES {
            tone[i] = ((i as f32 * 0.25).sin() * 12000.0) as i16;
        }
        let f1 = enc.encode_frame(&tone);
        let f2 = enc.encode_frame(&tone);

        let mut mixer = StereoVoiceMixer::new();
        // Push seq 2 before seq 1 (simulating UDP reorder), panned hard right (+127)
        mixer.push_packet(10, 2, 255, 127, f2.start_state, &f2.data);
        mixer.push_packet(10, 1, 255, 127, f1.start_state, &f1.data);

        let mut stereo = [0i16; FRAME_SAMPLES * 2];
        let active = mixer.mix_stereo_frame(&mut stereo);
        assert_eq!(active, 1);

        let mut energy_l = 0.0f64;
        let mut energy_r = 0.0f64;
        for i in 0..FRAME_SAMPLES {
            energy_l += (stereo[i * 2] as f64).powi(2);
            energy_r += (stereo[i * 2 + 1] as f64).powi(2);
        }
        assert!(energy_r > energy_l * 50.0, "Hard-right pan should put almost all energy in R");
    }
}

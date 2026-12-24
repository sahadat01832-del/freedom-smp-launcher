//! IMA-ADPCM 16 kHz mono voice codec.
//! Encodes 320 i16 PCM samples (20 ms frame) into 164 bytes (4-byte state header + 160 bytes nibbles).

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_SAMPLES: usize = 320; // 20 ms at 16 kHz
pub const ENCODED_FRAME_BYTES: usize = 4 + (FRAME_SAMPLES / 2); // 164 bytes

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
    pub fn new() -> Self {
        Self { predictor: 0, index: 0 }
    }

    pub fn encode_frame(&mut self, pcm: &[i16], out: &mut Vec<u8>) {
        out.clear();
        out.reserve(4 + pcm.len().div_ceil(2));
        let pred = self.predictor.clamp(-32768, 32767) as i16;
        let idx = self.index.clamp(0, 88) as u8;
        out.extend_from_slice(&pred.to_le_bytes());
        out.push(idx);
        out.push(0);

        let mut high = false;
        let mut cur_byte = 0u8;
        for &sample in pcm {
            let nibble = self.encode_sample(sample);
            if !high {
                cur_byte = nibble & 0x0F;
                high = true;
            } else {
                cur_byte |= (nibble & 0x0F) << 4;
                out.push(cur_byte);
                high = false;
            }
        }
        if high {
            out.push(cur_byte);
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
        for &byte in &data[4..] {
            out.push(state.decode_nibble(byte & 0x0F));
            out.push(state.decode_nibble((byte >> 4) & 0x0F));
        }
        true
    }

    #[inline]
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
        if (nibble & 8) != 0 {
            self.predictor -= vpdiff;
        } else {
            self.predictor += vpdiff;
        }
        self.predictor = self.predictor.clamp(-32768, 32767);
        self.index = (self.index + INDEX_TABLE[nibble as usize]).clamp(0, 88);
        nibble
    }

    #[inline]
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
        if (nibble & 8) != 0 {
            self.predictor -= vpdiff;
        } else {
            self.predictor += vpdiff;
        }
        self.predictor = self.predictor.clamp(-32768, 32767);
        self.index = (self.index + INDEX_TABLE[nibble as usize]).clamp(0, 88);
        self.predictor as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_sine_wave() {
        let mut pcm = Vec::with_capacity(FRAME_SAMPLES);
        for i in 0..FRAME_SAMPLES {
            let t = i as f32 / SAMPLE_RATE as f32;
            pcm.push((f32::sin(2.0 * std::f32::consts::PI * 440.0 * t) * 12000.0) as i16);
        }
        let mut enc = AdpcmState::new();
        let mut encoded = Vec::new();
        enc.encode_frame(&pcm, &mut encoded);
        assert_eq!(encoded.len(), ENCODED_FRAME_BYTES);

        let mut decoded = Vec::new();
        assert!(AdpcmState::decode_frame(&encoded, &mut decoded));
        assert_eq!(decoded.len(), FRAME_SAMPLES);

        // Skip the first ~40 samples (2.5 ms) where ADPCM step size adapts from index 0.
        let max_err = pcm[40..]
            .iter()
            .zip(decoded[40..].iter())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap();
        assert!(max_err < 1500, "max_err too high: {max_err}");
    }
}

//! Voice codecs for PumpkinVoice:
//! - Legacy IMA-ADPCM 16 kHz mono (320 i16 samples / 20 ms -> 164 bytes)
//! - Opus mono VoIP codec (`opus-pure`, 16 kHz or 24 kHz, 24-28 kbps, in-band FEC + DTX + PLC)

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_SAMPLES: usize = 320; // 20 ms at 16 kHz
pub const ENCODED_FRAME_BYTES: usize = 4 + (FRAME_SAMPLES / 2); // 164 bytes

pub const OPUS_SAMPLE_RATE_16K: u32 = 16_000;
pub const OPUS_FRAME_SAMPLES_16K: usize = 320; // 20 ms at 16 kHz
pub const OPUS_SAMPLE_RATE_24K: u32 = 24_000;
pub const OPUS_FRAME_SAMPLES_24K: usize = 480; // 20 ms at 24 kHz
pub const OPUS_BITRATE_16K: i32 = 24_000;
pub const OPUS_BITRATE_24K: i32 = 28_000;
pub const OPUS_PACKET_LOSS_PERC: i32 = 15;
pub const OPUS_COMPLEXITY_MOBILE: i32 = 6;
pub const OPUS_COMPLEXITY_PC: i32 = 8;
pub const OPUS_MAX_PACKET_BYTES: usize = 1276;

/// Returns `true` when compiled with the pure-Rust `opus` feature enabled.
#[inline]
pub const fn has_opus() -> bool {
    cfg!(feature = "opus")
}

/// Returns `true` if `packet` is a 1-byte Opus DTX (TOC-only) comfort/silence frame.
#[inline]
pub const fn is_opus_dtx_packet(packet: &[u8]) -> bool {
    packet.len() == 1
}

#[cfg(feature = "opus")]
pub mod opus {
    use super::{
        OPUS_BITRATE_16K, OPUS_BITRATE_24K, OPUS_COMPLEXITY_MOBILE, OPUS_MAX_PACKET_BYTES,
        OPUS_PACKET_LOSS_PERC,
    };
    use opus_pure::{Application, OpusDecoder, OpusEncoder, Signal};

    /// Stateful pure-Rust Opus VoIP mono encoder configured for speech + in-band FEC + DTX.
    pub struct OpusVoiceEncoder {
        inner: OpusEncoder,
        sample_rate: u32,
        frame_samples: usize,
    }

    impl OpusVoiceEncoder {
        pub fn new(sample_rate: u32, complexity: i32) -> Result<Self, String> {
            let mut inner = OpusEncoder::new(sample_rate as i32, 1, Application::Voip)
                .map_err(|e| format!("opus encoder init failed: {e}"))?;
            inner.bitrate_bps = if sample_rate >= 24_000 {
                OPUS_BITRATE_24K
            } else {
                OPUS_BITRATE_16K
            };
            inner.complexity = complexity.clamp(0, 10);
            inner.signal_type = Some(Signal::Voice);
            inner.use_inband_fec = true;
            inner.packet_loss_perc = OPUS_PACKET_LOSS_PERC;
            inner.use_dtx = true;
            let frame_samples = (sample_rate as usize) / 50; // 20 ms
            Ok(Self {
                inner,
                sample_rate,
                frame_samples,
            })
        }

        pub fn new_mobile_16k() -> Result<Self, String> {
            Self::new(16_000, OPUS_COMPLEXITY_MOBILE)
        }

        #[inline]
        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }

        #[inline]
        pub fn frame_samples(&self) -> usize {
            self.frame_samples
        }

        /// Encodes one 20 ms mono `i16` frame into `out`.
        /// Returns encoded length (may be 1 byte when DTX fires on silence).
        pub fn encode_frame(&mut self, pcm: &[i16], out: &mut Vec<u8>) -> Result<usize, String> {
            if pcm.len() < self.frame_samples {
                return Err(format!(
                    "opus encode short frame: got {} need {}",
                    pcm.len(),
                    self.frame_samples
                ));
            }
            out.resize(OPUS_MAX_PACKET_BYTES, 0);
            match self.inner.encode_s16(&pcm[..self.frame_samples], self.frame_samples, out) {
                Ok(n) => {
                    out.truncate(n);
                    Ok(n)
                }
                Err(e) => {
                    out.clear();
                    Err(format!("opus encode failed: {e}"))
                }
            }
        }
    }

    /// Stateful pure-Rust Opus mono decoder supporting normal decode, in-band FEC, and PLC.
    /// RFC 6716 decodes any NB/MB/WB/SWB/FB Opus packet to this decoder's output `sample_rate`.
    pub struct OpusVoiceDecoder {
        inner: OpusDecoder,
        sample_rate: u32,
        frame_samples: usize,
    }

    impl OpusVoiceDecoder {
        pub fn new(sample_rate: u32) -> Result<Self, String> {
            let inner = OpusDecoder::new(sample_rate as i32, 1)
                .map_err(|e| format!("opus decoder init failed: {e}"))?;
            let frame_samples = (sample_rate as usize) / 50; // 20 ms
            Ok(Self {
                inner,
                sample_rate,
                frame_samples,
            })
        }

        #[inline]
        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }

        #[inline]
        pub fn frame_samples(&self) -> usize {
            self.frame_samples
        }

        /// Decodes one Opus packet (including 1-byte DTX TOC-only packets) into `out`.
        pub fn decode_frame(&mut self, packet: &[u8], out: &mut Vec<i16>) -> bool {
            if packet.is_empty() {
                return false;
            }
            out.resize(self.frame_samples, 0);
            match self.inner.decode_s16(packet, self.frame_samples, out) {
                Ok(n) => {
                    out.truncate(n);
                    n > 0
                }
                Err(_) => {
                    out.clear();
                    false
                }
            }
        }

        /// Reconstructs a missing frame using in-band FEC from the next packet (`packet`).
        /// Falls back internally to Opus PLC if the packet carries no LBRR FEC copy.
        pub fn decode_fec_frame(&mut self, next_packet: &[u8], out: &mut Vec<i16>) -> bool {
            if next_packet.len() <= 1 {
                return self.decode_plc_frame(out);
            }
            out.resize(self.frame_samples, 0);
            match self.inner.decode_fec_s16(next_packet, self.frame_samples, out) {
                Ok(n) => {
                    out.truncate(n);
                    n > 0
                }
                Err(_) => {
                    out.clear();
                    false
                }
            }
        }

        /// Synthesizes one concealed 20 ms frame via native Opus PLC.
        pub fn decode_plc_frame(&mut self, out: &mut Vec<i16>) -> bool {
            out.resize(self.frame_samples, 0);
            match self.inner.decode_s16(&[], self.frame_samples, out) {
                Ok(n) => {
                    out.truncate(n);
                    n > 0
                }
                Err(_) => {
                    out.clear();
                    false
                }
            }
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

    #[cfg(feature = "opus")]
    #[test]
    fn opus_16k_and_24k_roundtrip_with_fec_and_plc() {
        let mut enc16 = opus::OpusVoiceEncoder::new_mobile_16k().unwrap();
        let mut dec16 = opus::OpusVoiceDecoder::new(OPUS_SAMPLE_RATE_16K).unwrap();
        let mut pcm: Vec<i16> = (0..OPUS_FRAME_SAMPLES_16K)
            .map(|i| ((2.0 * std::f32::consts::PI * 300.0 * i as f32 / 16_000.0).sin() * 12000.0) as i16)
            .collect();
        let mut pkt = Vec::new();
        let mut out = Vec::new();
        // Encode a couple frames so SILK converges.
        for _ in 0..4 {
            let n = enc16.encode_frame(&pcm, &mut pkt).unwrap();
            assert!(n >= 1 && n <= OPUS_MAX_PACKET_BYTES);
            assert!(dec16.decode_frame(&pkt, &mut out));
            assert_eq!(out.len(), OPUS_FRAME_SAMPLES_16K);
        }
        // FEC recovery from next frame and PLC from empty frame must succeed.
        assert!(dec16.decode_fec_frame(&pkt, &mut out));
        assert_eq!(out.len(), OPUS_FRAME_SAMPLES_16K);
        assert!(dec16.decode_plc_frame(&mut out));
        assert_eq!(out.len(), OPUS_FRAME_SAMPLES_16K);

        // Cross-rate decode: 24 kHz encoder packet decoded cleanly by 16 kHz decoder.
        let mut enc24 = opus::OpusVoiceEncoder::new(OPUS_SAMPLE_RATE_24K, OPUS_COMPLEXITY_MOBILE).unwrap();
        pcm = (0..OPUS_FRAME_SAMPLES_24K)
            .map(|i| ((2.0 * std::f32::consts::PI * 440.0 * i as f32 / 24_000.0).sin() * 10000.0) as i16)
            .collect();
        let n24 = enc24.encode_frame(&pcm, &mut pkt).unwrap();
        assert!(n24 >= 1);
        assert!(dec16.decode_frame(&pkt, &mut out));
        assert_eq!(out.len(), OPUS_FRAME_SAMPLES_16K);
    }
}

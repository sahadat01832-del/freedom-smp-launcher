//! Shared pure-Rust core for PumpkinVoice:
//! - Binary UDP protocol (`PV01`) with HMAC-SHA256 session tokens
//! - IMA-ADPCM 16 kHz voice codec (20 ms frames = 320 PCM samples -> ~160 bytes)
//! - Voice DSP pipeline (80 Hz HPF, smooth attack/hold/release noise gate, soft limiter)
//! - 3D proximity attenuation (Whisper / Normal / Shout) & stereo panning math

pub mod codec;
pub mod dsp;
pub mod protocol;
pub mod spatial;

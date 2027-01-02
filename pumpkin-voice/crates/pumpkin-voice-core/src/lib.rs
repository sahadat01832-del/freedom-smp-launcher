//! Shared pure-Rust core for PumpkinVoice:
//! - Binary UDP protocol (`PV01`) with HMAC-SHA256 session tokens & codec negotiation (`PKT_CODEC_CAPS`)
//! - Opus 16 kHz / 24 kHz mono VoIP codec (`opus-pure`, in-band FEC + DTX + PLC) with IMA-ADPCM 16 kHz fallback
//! - Voice DSP pipeline (80 Hz HPF, anti-aliasing LPF downsampler, softened STFT denoiser, smooth gate, soft limiter)
//! - 3D proximity attenuation (Whisper / Normal / Shout) & stereo panning math

pub mod codec;
pub mod dsp;
pub mod protocol;
pub mod spatial;

//! 3D Proximity voice attenuation and stereo panning math.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VoiceRange {
    Whisper = 0, // 8 blocks
    Normal = 1,  // 32 blocks
    Shout = 2,   // 64 blocks
}

impl VoiceRange {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Whisper,
            2 => Self::Shout,
            _ => Self::Normal,
        }
    }

    pub fn max_distance(self) -> f32 {
        match self {
            Self::Whisper => 8.0,
            Self::Normal => 32.0,
            Self::Shout => 64.0,
        }
    }

    pub fn full_distance(self) -> f32 {
        match self {
            Self::Whisper => 3.0,
            Self::Normal => 6.0,
            Self::Shout => 10.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerPos {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw_deg: f32,
    pub dim: u8, // 0 = overworld, 1 = nether, 2 = end
}

/// Computes `(gain 0.0..=1.0, pan -1.0..=1.0, distance_blocks)` between speaker and listener.
pub fn compute_spatial(speaker: PlayerPos, listener: PlayerPos, range: VoiceRange) -> (f32, f32, f32) {
    if speaker.dim != listener.dim {
        return (0.0, 0.0, f32::INFINITY);
    }
    let dx = speaker.x - listener.x;
    let dy = speaker.y - listener.y;
    let dz = speaker.z - listener.z;
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let max_d = range.max_distance();
    if dist >= max_d {
        return (0.0, 0.0, dist);
    }
    let full_d = range.full_distance();
    let gain = if dist <= full_d {
        1.0
    } else {
        // Smooth quadratic falloff for natural Minecraft proximity feel
        let t = (dist - full_d) / (max_d - full_d);
        (1.0 - t) * (1.0 - t)
    };

    // Minecraft yaw: 0 = +Z (South), 90 = -X (West), 180 = -Z (North), 270 = +X (East)
    let pan = if dist < 0.25 {
        0.0
    } else {
        let yaw_rad = listener.yaw_deg.to_radians();
        let right_x = -yaw_rad.cos();
        let right_z = -yaw_rad.sin();
        let inv = 1.0 / dist;
        ((dx * inv) * right_x + (dz * inv) * right_z).clamp(-1.0, 1.0)
    };
    (gain, pan, dist)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimension_isolation() {
        let a = PlayerPos { x: 0.0, y: 64.0, z: 0.0, yaw_deg: 0.0, dim: 0 };
        let b = PlayerPos { x: 1.0, y: 64.0, z: 0.0, yaw_deg: 0.0, dim: 1 };
        let (gain, _, _) = compute_spatial(a, b, VoiceRange::Normal);
        assert_eq!(gain, 0.0);
    }

    #[test]
    fn attenuation_ranges() {
        let a = PlayerPos { x: 0.0, y: 64.0, z: 0.0, yaw_deg: 0.0, dim: 0 };
        let near = PlayerPos { x: 2.0, y: 64.0, z: 0.0, yaw_deg: 0.0, dim: 0 };
        let far_whisper = PlayerPos { x: 10.0, y: 64.0, z: 0.0, yaw_deg: 0.0, dim: 0 };
        assert_eq!(compute_spatial(a, near, VoiceRange::Whisper).0, 1.0);
        assert_eq!(compute_spatial(a, far_whisper, VoiceRange::Whisper).0, 0.0);
        assert!(compute_spatial(a, far_whisper, VoiceRange::Normal).0 > 0.5);
    }
}

//! Hybrid animation controller:
//! 1. Samples embedded glTF clips (`idle`, `walk`, `run`, `jump`, `attack`,
//!    `sneak`, plus matching gesture clips) when the `.glb` has animations.
//! 2. Procedural passive animation fallback when `clips.is_empty()`: applies a
//!    natural relaxed-arm rest pose (fixing A-pose/T-pose stiffness) with slight
//!    elbow bend, breathing sway, smooth walk/run opposite arm-leg swing,
//!    head+neck look-at tracking, dual-arm swing (right mainhand & left offhand),
//!    and expressive gesture overlays.
//! 3. Expressive gesture overlays also layer cleanly on top of embedded
//!    locomotion clips when no dedicated gesture clip exists in the `.glb`.
//! 4. When the model has 0 joints (unrigged static mesh), returns no joints and
//!    `static_model_motion` supplies subtle, strictly clamped upright breathing,
//!    walk bob, and turn lean.

use std::f32::consts::{PI, TAU};

use glam::{EulerRot, Mat4, Quat, Vec3};

use super::mesh::{ChannelValues, GltfModel, MAX_JOINTS};

/// Relaxed-arm rest pose constants (prevents stiff A-pose / T-pose silhouettes).
pub const RELAXED_SHOULDER_DROP_Z: f32 = 0.06;
pub const RELAXED_ARM_DROP_Z: f32 = 0.72;
pub const RELAXED_ARM_FWD_X: f32 = -0.06;
pub const RELAXED_ELBOW_BEND_X: f32 = -0.22;

/// Strict upright tilt limits for unrigged static `.glb` models.
pub const STATIC_MAX_BOB_Y: f32 = 0.10;
pub const STATIC_MIN_BOB_Y: f32 = -0.08;
pub const STATIC_MAX_PITCH_RAD: f32 = 0.14;
pub const STATIC_MAX_ROLL_RAD: f32 = 0.10;
pub const STATIC_MAX_YAW_RAD: f32 = 0.22;

/// Supported expressive gestures (server-synced via `freedom_gesture` profile
/// property or local/custom-name tokens).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Gesture {
    #[default]
    None,
    Wave,
    Point,
    Guard,
    Surrender,
    Clap,
    HighFive,
    Nod,
    ShakeHead,
    PunchL,
    PunchR,
    Bow,
    Cheer,
    Think,
}

impl Gesture {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let key = raw.trim().to_ascii_lowercase().replace('-', "_");
        match key.as_str() {
            "" | "none" | "idle" | "stop" | "clear" => Some(Self::None),
            "wave" | "greet" | "hello" => Some(Self::Wave),
            "point" | "pointing" => Some(Self::Point),
            "guard" | "block" | "defend" | "shield" => Some(Self::Guard),
            "surrender" | "hands_up" | "handsup" | "yield" => Some(Self::Surrender),
            "clap" | "applause" | "applaud" => Some(Self::Clap),
            "high_five" | "highfive" | "hi5" | "hi_five" => Some(Self::HighFive),
            "nod" | "yes" | "agree" => Some(Self::Nod),
            "shake_head" | "shakehead" | "shake" | "no" | "disagree" => Some(Self::ShakeHead),
            "punch_l" | "punch_left" | "attack_l" | "jab_l" => Some(Self::PunchL),
            "punch_r" | "punch_right" | "attack_r" | "jab_r" | "punch" => Some(Self::PunchR),
            "bow" | "greet_bow" | "respect" | "apologize" => Some(Self::Bow),
            "cheer" | "celebrate" | "hooray" | "yay" | "victory" => Some(Self::Cheer),
            "think" | "thinking" | "ponder" | "hmm" | "wonder" => Some(Self::Think),
            _ => None,
        }
    }

    /// Parses server wire value `"<gesture>:<seq>"` (or bare `"<gesture>"`).
    #[must_use]
    pub fn parse_wire(raw: &str) -> Option<(Self, Option<u64>)> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some((name, seq_s)) = trimmed.split_once(':') {
            let gesture = Self::parse(name)?;
            let seq = seq_s.trim().parse::<u64>().ok();
            Some((gesture, seq))
        } else {
            Some((Self::parse(trimmed)?, None))
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Wave => "wave",
            Self::Point => "point",
            Self::Guard => "guard",
            Self::Surrender => "surrender",
            Self::Clap => "clap",
            Self::HighFive => "high_five",
            Self::Nod => "nod",
            Self::ShakeHead => "shake_head",
            Self::PunchL => "punch_l",
            Self::PunchR => "punch_r",
            Self::Bow => "bow",
            Self::Cheer => "cheer",
            Self::Think => "think",
        }
    }

    #[must_use]
    pub const fn clip_name(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Wave => Some("wave"),
            Self::Point => Some("point"),
            Self::Guard => Some("guard"),
            Self::Surrender => Some("surrender"),
            Self::Clap => Some("clap"),
            Self::HighFive => Some("high_five"),
            Self::Nod => Some("nod"),
            Self::ShakeHead => Some("shake_head"),
            Self::PunchL => Some("punch_l"),
            Self::PunchR => Some("punch_r"),
            Self::Bow => Some("bow"),
            Self::Cheer => Some("cheer"),
            Self::Think => Some("think"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AnimInput {
    /// Horizontal speed in blocks per second.
    pub speed: f32,
    pub airborne: bool,
    pub sneaking: bool,
    /// Right-hand (mainhand) attack swing progress (1.0 just started -> 0.0 finished).
    pub swing: f32,
    /// Left-hand (offhand) attack swing progress (1.0 just started -> 0.0 finished).
    pub swing_left: f32,
    pub head_yaw: f32,
    pub head_pitch: f32,
    /// Horizontal body turn rate in degrees per second (for subtle turn lean).
    pub turn_rate: f32,
    /// Hurt / recoil intensity (0.0 -> 1.0).
    pub hurt: f32,
    /// Active expressive gesture overlay.
    pub gesture: Gesture,
    /// Elapsed seconds inside the active gesture.
    pub gesture_time: f32,
    /// Monotonic animation clock (seconds).
    pub time: f32,
}

/// Strictly clamped upright motion for unrigged static `.glb` models (`skins=0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticMotion {
    pub bob_y: f32,
    pub pitch_x: f32,
    pub roll_z: f32,
    pub yaw_y: f32,
    pub breathe_scale: f32,
}

/// Computes subtle upright breathing, walk-bob, turn-lean, and gentle gesture
/// feedback for static unrigged meshes without ever tipping the statue sideways.
#[must_use]
pub fn static_model_motion(input: &AnimInput) -> StaticMotion {
    let t = if input.time.is_finite() { input.time } else { 0.0 };
    let gt = if input.gesture_time.is_finite() {
        input.gesture_time.max(0.0)
    } else {
        0.0
    };
    let speed = if input.speed.is_finite() {
        input.speed.clamp(0.0, 12.0)
    } else {
        0.0
    };
    let speed_amt = (speed / 4.3).clamp(0.0, 1.5);
    let turn_rate = if input.turn_rate.is_finite() {
        input.turn_rate
    } else {
        0.0
    };
    let hurt = if input.hurt.is_finite() {
        input.hurt.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let idle_bob = 0.022 * (t * 2.0).sin() + 0.008 * (t * 1.1).sin();
    let walk_bob = if input.airborne {
        0.02
    } else {
        let phase = t * (3.2 + speed * 1.4);
        phase.sin().abs() * 0.045 * speed_amt
    };
    let sneak_dip = if input.sneaking { -0.055 } else { 0.0 };
    let mut bob_y = idle_bob + walk_bob + sneak_dip;
    let mut pitch_x = (speed * 0.018).clamp(0.0, 0.075) + if input.sneaking { 0.04 } else { 0.0 };
    let mut roll_z = (turn_rate * 0.0005).clamp(-0.06, 0.06);
    let mut yaw_y = 0.0;
    let mut breathe_scale = 1.0 + 0.006 * (t * 1.7).sin();

    // Subtle clamped recoil nudge during hurt frames.
    if hurt > 0.0 {
        pitch_x -= hurt * 0.06;
        roll_z += (t * 28.0).sin() * hurt * 0.03;
    }

    // Subtle swing feedback.
    let sr = input.swing.clamp(0.0, 1.0);
    let sl = input.swing_left.clamp(0.0, 1.0);
    if sr > 0.0 {
        let arc = (sr * PI).sin();
        pitch_x += arc * 0.045;
        yaw_y += arc * 0.10;
    }
    if sl > 0.0 {
        let arc = (sl * PI).sin();
        pitch_x += arc * 0.045;
        yaw_y -= arc * 0.10;
    }

    // Gentle upright feedback for expressive gestures on static meshes.
    match input.gesture {
        Gesture::None => {}
        Gesture::Wave => {
            roll_z += (gt * 7.5).sin() * 0.04;
            yaw_y += (gt * 3.75).sin() * 0.05;
        }
        Gesture::Point => {
            pitch_x += 0.04;
            yaw_y += (input.head_yaw.to_radians() * 0.25).clamp(-0.14, 0.14);
        }
        Gesture::Guard => {
            bob_y -= 0.025;
            pitch_x += 0.045;
            breathe_scale *= 0.992;
        }
        Gesture::Surrender => {
            bob_y += 0.02 + (gt * 4.0).sin() * 0.01;
            pitch_x -= 0.04;
        }
        Gesture::Clap => {
            let beat = (gt * 8.0).sin().abs();
            bob_y += beat * 0.018;
            breathe_scale *= 1.0 + beat * 0.01;
        }
        Gesture::HighFive => {
            bob_y += 0.025;
            pitch_x -= 0.03;
        }
        Gesture::Nod => {
            pitch_x += (gt * 9.0).sin() * 0.065;
        }
        Gesture::ShakeHead => {
            yaw_y += (gt * 10.0).sin() * 0.14;
        }
        Gesture::PunchL => {
            let env = (gt * 6.0).sin().max(0.0);
            pitch_x += env * 0.06;
            yaw_y -= env * 0.16;
        }
        Gesture::PunchR => {
            let env = (gt * 6.0).sin().max(0.0);
            pitch_x += env * 0.06;
            yaw_y += env * 0.16;
        }
        Gesture::Bow => {
            pitch_x += 0.11;
            bob_y -= 0.03;
        }
        Gesture::Cheer => {
            let bounce = (gt * 8.5).sin().abs();
            bob_y += bounce * 0.045;
            roll_z += (gt * 4.25).sin() * 0.04;
            breathe_scale *= 1.0 + bounce * 0.012;
        }
        Gesture::Think => {
            pitch_x += 0.03;
            roll_z += 0.045 + (gt * 1.4).sin() * 0.015;
            yaw_y += (gt * 0.9).sin() * 0.05;
        }
    }

    StaticMotion {
        bob_y: bob_y.clamp(STATIC_MIN_BOB_Y, STATIC_MAX_BOB_Y),
        pitch_x: pitch_x.clamp(-STATIC_MAX_PITCH_RAD, STATIC_MAX_PITCH_RAD),
        roll_z: roll_z.clamp(-STATIC_MAX_ROLL_RAD, STATIC_MAX_ROLL_RAD),
        yaw_y: yaw_y.clamp(-STATIC_MAX_YAW_RAD, STATIC_MAX_YAW_RAD),
        breathe_scale: breathe_scale.clamp(0.97, 1.03),
    }
}

fn sample_channel_f32(times: &[f32], values: &[[f32; 3]], t: f32) -> Option<[f32; 3]> {
    if times.is_empty() || values.is_empty() {
        return None;
    }
    if t <= times[0] || times.len() == 1 {
        return Some(values[0]);
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return Some(values[last.min(values.len() - 1)]);
    }
    let mut i = 0usize;
    while i + 1 < times.len() && times[i + 1] < t {
        i += 1;
    }
    let t0 = times[i];
    let t1 = times[i + 1];
    let f = if t1 > t0 {
        ((t - t0) / (t1 - t0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let a = values[i.min(values.len() - 1)];
    let b = values[(i + 1).min(values.len() - 1)];
    Some([
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ])
}

fn sample_channel_quat(times: &[f32], values: &[[f32; 4]], t: f32) -> Option<Quat> {
    if times.is_empty() || values.is_empty() {
        return None;
    }
    let q = |v: [f32; 4]| {
        let raw = Quat::from_xyzw(v[0], v[1], v[2], v[3]);
        if raw.length_squared() > 1e-12 {
            raw.normalize()
        } else {
            Quat::IDENTITY
        }
    };
    if t <= times[0] || times.len() == 1 {
        return Some(q(values[0]));
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return Some(q(values[last.min(values.len() - 1)]));
    }
    let mut i = 0usize;
    while i + 1 < times.len() && times[i + 1] < t {
        i += 1;
    }
    let t0 = times[i];
    let t1 = times[i + 1];
    let f = if t1 > t0 {
        ((t - t0) / (t1 - t0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let a = q(values[i.min(values.len() - 1)]);
    let b = q(values[(i + 1).min(values.len() - 1)]);
    Some(a.slerp(b, f))
}

fn compute_globals(model: &GltfModel, locals: &[Mat4]) -> Vec<Mat4> {
    let n = locals.len();
    let mut globals: Vec<Option<Mat4>> = vec![None; n];
    fn resolve(
        j: usize,
        parents: &[i32],
        prefixes: &[Mat4],
        locals: &[Mat4],
        out: &mut Vec<Option<Mat4>>,
    ) -> Mat4 {
        if let Some(m) = out[j] {
            return m;
        }
        let prefix = prefixes.get(j).copied().unwrap_or(Mat4::IDENTITY);
        let local_with_prefix = prefix * locals[j];
        let m = {
            let p = parents.get(j).copied().unwrap_or(-1);
            if p >= 0 && (p as usize) < locals.len() {
                let parent = resolve(p as usize, parents, prefixes, locals, out);
                parent * local_with_prefix
            } else {
                local_with_prefix
            }
        };
        out[j] = Some(m);
        m
    }
    for j in 0..n {
        let _ = resolve(j, &model.joint_parent, &model.joint_prefix, locals, &mut globals);
    }
    globals
        .into_iter()
        .map(|m| m.unwrap_or(Mat4::IDENTITY))
        .collect()
}

fn skin_matrices(model: &GltfModel, locals: &[Mat4]) -> Vec<Mat4> {
    let globals = compute_globals(model, locals);
    globals
        .iter()
        .enumerate()
        .map(|(j, g)| {
            let ib = model
                .inverse_bind
                .get(j)
                .copied()
                .unwrap_or(Mat4::IDENTITY);
            *g * ib
        })
        .collect()
}

fn find_clip<'a>(model: &'a GltfModel, wanted: &str) -> Option<&'a super::mesh::AnimClip> {
    let want = wanted.to_ascii_lowercase();
    model
        .clips
        .iter()
        .find(|c| c.name.to_ascii_lowercase() == want)
        .or_else(|| {
            model
                .clips
                .iter()
                .find(|c| c.name.to_ascii_lowercase().contains(&want))
        })
}

fn preferred_state(input: &AnimInput) -> &'static str {
    if input.swing > 0.05 || input.swing_left > 0.05 {
        "attack"
    } else if input.sneaking {
        "sneak"
    } else if input.airborne {
        "jump"
    } else if input.speed > 4.2 {
        "run"
    } else if input.speed > 0.25 {
        "walk"
    } else {
        "idle"
    }
}

fn rotate_bone(locals: &mut [Mat4], idx: Option<usize>, x: f32, y: f32, z: f32) {
    if let Some(i) = idx
        && i < locals.len()
    {
        let delta = Mat4::from_quat(Quat::from_euler(EulerRot::XYZ, x, y, z));
        locals[i] *= delta;
    }
}

fn apply_head_look(model: &GltfModel, locals: &mut [Mat4], head_yaw: f32, head_pitch: f32) {
    let bones = model.bone_map;
    let yaw = head_yaw.clamp(-75.0, 75.0).to_radians();
    let pitch = head_pitch.clamp(-60.0, 60.0).to_radians();
    if bones.neck.is_some() {
        rotate_bone(locals, bones.neck, -pitch * 0.22, yaw * 0.30, 0.0);
        rotate_bone(locals, bones.head, -pitch * 0.38, yaw * 0.50, 0.0);
    } else {
        rotate_bone(locals, bones.head, -pitch * 0.55, yaw * 0.70, 0.0);
    }
}

fn apply_arm_swings(model: &GltfModel, locals: &mut [Mat4], swing_r: f32, swing_l: f32) {
    let bones = model.bone_map;
    let sr = swing_r.clamp(0.0, 1.0);
    let sl = swing_l.clamp(0.0, 1.0);
    if sr > 0.0 {
        let arc = (sr * PI).sin();
        rotate_bone(locals, bones.shoulder_r, -arc * 0.14, 0.0, 0.0);
        rotate_bone(locals, bones.arm_r, -arc * 1.25, -arc * 0.18, 0.0);
        rotate_bone(locals, bones.forearm_r, -arc * 0.55, 0.0, 0.0);
        rotate_bone(locals, bones.hand_r, -arc * 0.25, 0.0, arc * 0.18);
        rotate_bone(locals, bones.chest, 0.0, arc * 0.28, 0.0);
    }
    if sl > 0.0 {
        let arc = (sl * PI).sin();
        rotate_bone(locals, bones.shoulder_l, -arc * 0.14, 0.0, 0.0);
        rotate_bone(locals, bones.arm_l, -arc * 1.25, arc * 0.18, 0.0);
        rotate_bone(locals, bones.forearm_l, -arc * 0.55, 0.0, 0.0);
        rotate_bone(locals, bones.hand_l, -arc * 0.25, 0.0, -arc * 0.18);
        rotate_bone(locals, bones.chest, 0.0, -arc * 0.28, 0.0);
    }
}

#[inline]
fn rot_bone_opt(
    locals: &mut [Mat4],
    rest_rots: Option<&[Quat]>,
    idx: Option<usize>,
    x: f32,
    y: f32,
    z: f32,
) {
    if let Some(rr) = rest_rots {
        rotate_bone_char(locals, rr, idx, x, y, z);
    } else {
        rotate_bone(locals, idx, x, y, z);
    }
}

fn apply_gesture_overlay(
    model: &GltfModel,
    locals: &mut [Mat4],
    input: &AnimInput,
    rest_rots: Option<&[Quat]>,
) {
    let bones = model.bone_map;
    let gt = input.gesture_time.max(0.0);
    let look_yaw = input.head_yaw.clamp(-60.0, 60.0).to_radians();
    let look_pitch = input.head_pitch.clamp(-45.0, 45.0).to_radians();
    let mut r = |idx: Option<usize>, x: f32, y: f32, z: f32| {
        rot_bone_opt(locals, rest_rots, idx, x, y, z);
    };

    match input.gesture {
        Gesture::None => {}
        Gesture::Wave => {
            // Raise right arm & forearm high and wave side-to-side.
            let sway = (gt * 8.0).sin();
            r(bones.shoulder_r, -0.10, 0.0, -0.22);
            r(bones.arm_r, -0.35, 0.15, -1.75);
            r(bones.forearm_r, -0.95, 0.0, sway * 0.42);
            r(bones.hand_r, -0.15, 0.0, sway * 0.38);
            r(bones.chest, -0.04, -0.10, 0.0);
            r(bones.head, -0.04, 0.0, 0.10);
        }
        Gesture::Point => {
            // Extend right arm & forearm forward toward look target.
            r(bones.shoulder_r, -0.12, -look_yaw * 0.2, -0.10);
            r(bones.arm_r, -1.48 + look_pitch * 0.55, look_yaw * 0.55, -0.68);
            r(bones.forearm_r, 0.18, 0.0, 0.0);
            r(bones.hand_r, 0.08, 0.0, 0.0);
            r(bones.chest, 0.04, look_yaw * 0.25, 0.0);
        }
        Gesture::Guard => {
            // Both forearms raised defensively in front of the chest.
            r(bones.hips, 0.10, 0.0, 0.0);
            r(bones.spine, 0.10, 0.0, 0.0);
            r(bones.chest, 0.08, -0.12, 0.0);
            r(bones.shoulder_l, -0.12, 0.12, 0.0);
            r(bones.shoulder_r, -0.12, -0.12, 0.0);
            r(bones.arm_l, -0.92, -0.45, 0.28);
            r(bones.arm_r, -0.98, 0.48, -0.28);
            r(bones.forearm_l, -1.25, 0.0, 0.45);
            r(bones.forearm_r, -1.30, 0.0, -0.45);
            r(bones.hand_l, -0.25, 0.0, 0.18);
            r(bones.hand_r, -0.25, 0.0, -0.18);
            r(bones.shin_l, 0.18, 0.0, 0.0);
            r(bones.shin_r, 0.22, 0.0, 0.0);
        }
        Gesture::Surrender => {
            // Both arms raised high overhead while retreating.
            let tremor = (gt * 5.2).sin() * 0.06;
            r(bones.shoulder_l, -0.15, 0.0, 0.26);
            r(bones.shoulder_r, -0.15, 0.0, -0.26);
            r(bones.arm_l, -0.40, 0.0, 2.05 + tremor);
            r(bones.arm_r, -0.40, 0.0, -2.05 - tremor);
            r(bones.forearm_l, -0.45, 0.0, 0.18);
            r(bones.forearm_r, -0.45, 0.0, -0.18);
            r(bones.hand_l, 0.20, 0.0, 0.0);
            r(bones.hand_r, 0.20, 0.0, 0.0);
            r(bones.spine, -0.06, 0.0, tremor * 0.4);
        }
        Gesture::Clap => {
            // Rhythmic dual-forearm clap in front of chest.
            let clap = ((gt * TAU * 2.2).sin() * 0.5 + 0.5).powi(2);
            r(bones.shoulder_l, -0.10, 0.16, 0.0);
            r(bones.shoulder_r, -0.10, -0.16, 0.0);
            r(bones.arm_l, -0.98, -0.42 - clap * 0.22, 0.35);
            r(bones.arm_r, -0.98, 0.42 + clap * 0.22, -0.35);
            r(bones.forearm_l, -0.82, -0.38 - clap * 0.40, 0.0);
            r(bones.forearm_r, -0.82, 0.38 + clap * 0.40, 0.0);
            r(bones.hand_l, 0.0, -0.22 - clap * 0.18, 0.0);
            r(bones.hand_r, 0.0, 0.22 + clap * 0.18, 0.0);
            r(bones.chest, 0.04 + clap * 0.03, 0.0, 0.0);
        }
        Gesture::HighFive => {
            // Right hand raised forward-high toward interacting player.
            let bounce = (gt * 6.0).sin().max(0.0) * 0.08;
            r(bones.shoulder_r, -0.16, 0.0, -0.18);
            r(bones.arm_r, -1.65 - bounce, 0.12, -1.05);
            r(bones.forearm_r, -0.68, 0.0, -0.15);
            r(bones.hand_r, 0.32, 0.0, 0.0);
            r(bones.chest, 0.06, -0.16, 0.0);
            r(bones.head, -0.08, 0.0, 0.05);
        }
        Gesture::Nod => {
            // Expressive affirmative double-nod on neck & head.
            let wave = (gt * 9.5).sin();
            r(bones.neck, 0.12 + wave * 0.18, 0.0, 0.0);
            r(bones.head, 0.10 + wave * 0.30, 0.0, 0.0);
        }
        Gesture::ShakeHead => {
            // Expressive horizontal head shake.
            let wave = (gt * 10.5).sin();
            r(bones.neck, 0.0, wave * 0.22, 0.0);
            r(bones.head, 0.0, wave * 0.44, 0.0);
        }
        Gesture::PunchL => {
            // Crisp left punch with torso counter-twist.
            let p = ((gt * 7.0) % 1.0 * PI).sin();
            r(bones.hips, 0.05, -p * 0.22, 0.0);
            r(bones.spine, 0.08, -p * 0.22, 0.0);
            r(bones.chest, 0.06, -p * 0.35, 0.0);
            r(bones.shoulder_l, -p * 0.24, p * 0.18, 0.0);
            r(bones.arm_l, -1.45 * p, p * 0.22, 0.55 * p);
            r(bones.forearm_l, -0.15 - (1.0 - p) * 0.95, 0.0, 0.0);
            r(bones.hand_l, -p * 0.20, 0.0, 0.0);
            r(bones.arm_r, -0.55 * p, 0.0, 0.0);
            r(bones.forearm_r, -0.95 * p, 0.0, 0.0);
        }
        Gesture::PunchR => {
            // Crisp right punch with torso counter-twist.
            let p = ((gt * 7.0) % 1.0 * PI).sin();
            r(bones.hips, 0.05, p * 0.22, 0.0);
            r(bones.spine, 0.08, p * 0.22, 0.0);
            r(bones.chest, 0.06, p * 0.35, 0.0);
            r(bones.shoulder_r, -p * 0.24, -p * 0.18, 0.0);
            r(bones.arm_r, -1.45 * p, -p * 0.22, -0.55 * p);
            r(bones.forearm_r, -0.15 - (1.0 - p) * 0.95, 0.0, 0.0);
            r(bones.hand_r, -p * 0.20, 0.0, 0.0);
            r(bones.arm_l, -0.55 * p, 0.0, 0.0);
            r(bones.forearm_l, -0.95 * p, 0.0, 0.0);
        }
        Gesture::Bow => {
            // Polite forward bow from hips/spine/chest with lowered head.
            let hold = (gt * 1.8).min(1.0);
            let env = hold * (2.0 - hold);
            r(bones.hips, 0.22 * env, 0.0, 0.0);
            r(bones.spine, 0.30 * env, 0.0, 0.0);
            r(bones.chest, 0.26 * env, 0.0, 0.0);
            r(bones.neck, 0.14 * env, 0.0, 0.0);
            r(bones.head, 0.22 * env, 0.0, 0.0);
            r(bones.arm_l, 0.18 * env, -0.12 * env, 0.0);
            r(bones.arm_r, 0.18 * env, 0.12 * env, 0.0);
            r(bones.forearm_l, -0.18 * env, 0.0, 0.0);
            r(bones.forearm_r, -0.18 * env, 0.0, 0.0);
        }
        Gesture::Cheer => {
            // Energetic double-arm cheer pump with gentle bounce.
            let pump = (gt * 8.5).sin();
            let bounce = pump.abs();
            r(bones.shoulder_l, -0.14, 0.0, 0.24);
            r(bones.shoulder_r, -0.14, 0.0, -0.24);
            r(bones.arm_l, -0.35 - bounce * 0.18, 0.0, 1.95 + pump * 0.18);
            r(bones.arm_r, -0.35 - bounce * 0.18, 0.0, -1.95 - pump * 0.18);
            r(bones.forearm_l, -0.38 - bounce * 0.32, 0.0, 0.18);
            r(bones.forearm_r, -0.38 - bounce * 0.32, 0.0, -0.18);
            r(bones.hand_l, 0.22, 0.0, pump * 0.18);
            r(bones.hand_r, 0.22, 0.0, -pump * 0.18);
            r(bones.chest, -0.10 - bounce * 0.05, 0.0, 0.0);
            r(bones.head, -0.12, 0.0, (gt * 4.25).sin() * 0.08);
            r(bones.shin_l, bounce * 0.18, 0.0, 0.0);
            r(bones.shin_r, bounce * 0.18, 0.0, 0.0);
        }
        Gesture::Think => {
            // Right hand raised thoughtfully to chin, left arm supporting elbow, tilted head.
            let sway = (gt * 1.4).sin() * 0.04;
            r(bones.shoulder_r, -0.10, -0.12, 0.0);
            r(bones.arm_r, -1.05, 0.35, -0.28);
            r(bones.forearm_r, -1.48, 0.0, -0.18);
            r(bones.hand_r, -0.22, 0.18, 0.12);
            r(bones.arm_l, -0.62, -0.45, 0.24);
            r(bones.forearm_l, -1.05, -0.22, 0.0);
            r(bones.chest, 0.04, -0.08, sway);
            r(bones.neck, 0.08, 0.0, 0.12 + sway * 0.5);
            r(bones.head, 0.12, -0.14 + sway, 0.18);
        }
    }
}

/// Zero-alloc 2-axis damped spring state for secondary hair & skirt flow.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring2 {
    pub pitch: f32,
    pub roll: f32,
    pub v_pitch: f32,
    pub v_roll: f32,
}

impl Spring2 {
    #[inline]
    fn step(&mut self, target_pitch: f32, target_roll: f32, stiffness: f32, damping: f32, dt: f32, max_angle: f32) {
        let sub_dt = dt.clamp(0.0, 0.05) * 0.5;
        if sub_dt <= 1e-6 {
            return;
        }
        // Two semi-implicit Euler sub-steps keep low-FPS ARMv7 devices rock-stable.
        for _ in 0..2 {
            let ap = (target_pitch - self.pitch) * stiffness - self.v_pitch * damping;
            let ar = (target_roll - self.roll) * stiffness - self.v_roll * damping;
            self.v_pitch += ap * sub_dt;
            self.v_roll += ar * sub_dt;
            self.pitch = (self.pitch + self.v_pitch * sub_dt).clamp(-max_angle, max_angle);
            self.roll = (self.roll + self.v_roll * sub_dt).clamp(-max_angle, max_angle);
        }
        if !self.pitch.is_finite() || !self.v_pitch.is_finite() {
            self.pitch = 0.0;
            self.v_pitch = 0.0;
        }
        if !self.roll.is_finite() || !self.v_roll.is_finite() {
            self.roll = 0.0;
            self.v_roll = 0.0;
        }
    }
}

/// Per-entity secondary physics state (hair flow + skirt flow). Zero heap allocs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SecondaryFlowState {
    pub hair: Spring2,
    pub skirt: Spring2,
    pub last_time: f32,
    pub initialized: bool,
}

fn secondary_targets(input: &AnimInput) -> ((f32, f32), (f32, f32)) {
    let t = if input.time.is_finite() { input.time } else { 0.0 };
    let speed = if input.speed.is_finite() {
        input.speed.clamp(0.0, 12.0)
    } else {
        0.0
    };
    let turn = if input.turn_rate.is_finite() {
        input.turn_rate.clamp(-360.0, 360.0)
    } else {
        0.0
    };
    let hurt = if input.hurt.is_finite() {
        input.hurt.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let speed_amt = (speed / 4.3).clamp(0.0, 1.5);
    let air_lift = if input.airborne { 0.22 } else { 0.0 };
    let sneak_drape = if input.sneaking { -0.10 } else { 0.0 };
    let wind_p = (t * 2.1).sin() * 0.045 + (t * 3.7).sin() * 0.015;
    let wind_r = (t * 1.65).cos() * 0.04;

    let hair_pitch = (speed_amt * 0.28 + air_lift + sneak_drape + wind_p + hurt * 0.16).clamp(-0.52, 0.52);
    let hair_roll = (-turn * 0.0011 + wind_r).clamp(-0.42, 0.42);
    let skirt_pitch = (speed_amt * 0.22 + air_lift * 0.8 + sneak_drape * 0.6 + (t * 1.9 - 0.5).sin() * 0.035 + hurt * 0.12).clamp(-0.42, 0.42);
    let skirt_roll = (-turn * 0.0009 + (t * 1.5 - 0.4).cos() * 0.03).clamp(-0.36, 0.36);
    ((hair_pitch, hair_roll), (skirt_pitch, skirt_roll))
}

/// Steps the damped spring solver for hair flow and skirt flow.
pub fn step_secondary_flow(state: &mut SecondaryFlowState, input: &AnimInput) {
    let t = if input.time.is_finite() { input.time } else { 0.0 };
    let ((hp, hr), (sp, sr)) = secondary_targets(input);
    if !state.initialized || t < state.last_time || (t - state.last_time) > 1.0 {
        state.hair = Spring2 {
            pitch: hp,
            roll: hr,
            v_pitch: 0.0,
            v_roll: 0.0,
        };
        state.skirt = Spring2 {
            pitch: sp,
            roll: sr,
            v_pitch: 0.0,
            v_roll: 0.0,
        };
        state.last_time = t;
        state.initialized = true;
        return;
    }
    let dt = (t - state.last_time).clamp(0.0, 0.05);
    state.last_time = t;
    state.hair.step(hp, hr, 42.0, 7.2, dt, 0.52);
    state.skirt.step(sp, sr, 34.0, 6.4, dt, 0.42);
}

fn is_bip001_rig(model: &GltfModel) -> bool {
    model
        .joint_names
        .iter()
        .any(|n| n.to_ascii_lowercase().contains("bip001"))
}

/// Applies a character-space Euler delta (`x`=pitch, `y`=yaw, `z`=roll) to bone `idx`
/// by conjugating through its rest global orientation: `r^-1 * q_char * r`.
/// Works cleanly on Blender/Mixamo/VRM AND 3ds Max `Bip001` (WuWa) rigs.
fn rotate_bone_char(
    locals: &mut [Mat4],
    rest_rots: &[Quat],
    idx: Option<usize>,
    x: f32,
    y: f32,
    z: f32,
) {
    if let Some(i) = idx
        && i < locals.len()
    {
        let q_char = Quat::from_euler(EulerRot::XYZ, x, y, z);
        let q_local = if let Some(&r) = rest_rots.get(i) {
            r.inverse() * q_char * r
        } else {
            q_char
        };
        locals[i] *= Mat4::from_quat(q_local);
    }
}

fn rest_global_rotations(model: &GltfModel) -> Vec<Quat> {
    compute_globals(model, &model.rest_local)
        .into_iter()
        .map(|m| {
            let (_, rot, _) = m.to_scale_rotation_translation();
            if rot.is_finite() && rot.length_squared() > 1e-8 {
                rot.normalize()
            } else {
                Quat::IDENTITY
            }
        })
        .collect()
}

fn apply_secondary_flow(
    model: &GltfModel,
    locals: &mut [Mat4],
    input: &AnimInput,
    flow: Option<&SecondaryFlowState>,
) {
    if !model.bone_map.has_secondary_flow() {
        return;
    }
    let ((def_hp, def_hr), (def_sp, def_sr)) = secondary_targets(input);
    let (hp, hr, sp, sr) = match flow {
        Some(f) if f.initialized => (f.hair.pitch, f.hair.roll, f.skirt.pitch, f.skirt.roll),
        _ => (def_hp, def_hr, def_sp, def_sr),
    };
    let t = if input.time.is_finite() { input.time } else { 0.0 };
    let bip = is_bip001_rig(model);
    let rest_rots = if bip {
        Some(rest_global_rotations(model))
    } else {
        None
    };
    let scale = if bip { 0.42 } else { 1.0 };
    for (slot, bone) in model.bone_map.hair_bones().iter().enumerate() {
        let gain = (0.72 + (slot as f32) * 0.04).min(1.0) * scale;
        let flutter = (t * 2.8 + slot as f32 * 0.9).sin() * 0.025 * scale;
        if let Some(rr) = &rest_rots {
            rotate_bone_char(locals, rr, *bone, hp * gain + flutter, 0.0, hr * gain);
        } else {
            rotate_bone(locals, *bone, hp * gain + flutter, 0.0, hr * gain);
        }
    }
    for (slot, bone) in model.bone_map.skirt_bones().iter().enumerate() {
        let gain = (0.68 + (slot as f32) * 0.04).min(1.0) * scale;
        let flutter = (t * 2.4 + slot as f32 * 1.1).sin() * 0.022 * scale;
        if let Some(rr) = &rest_rots {
            rotate_bone_char(locals, rr, *bone, sp * gain + flutter, 0.0, sr * gain);
        } else {
            rotate_bone(locals, *bone, sp * gain + flutter, 0.0, sr * gain);
        }
    }
}

/// Samples animation clips (or runs the procedural fallback) and returns one
/// model-space skin matrix per kept joint (`global_pose * inverse_bind`).
#[must_use]
pub fn sample_joint_matrices(model: &GltfModel, input: &AnimInput) -> Vec<Mat4> {
    sample_joint_matrices_with_flow(model, input, None)
}

/// Samples animation clips / procedural pose with optional per-entity damped
/// spring `SecondaryFlowState` for zero-alloc hair & skirt flow.
#[must_use]
pub fn sample_joint_matrices_with_flow(
    model: &GltfModel,
    input: &AnimInput,
    flow: Option<&SecondaryFlowState>,
) -> Vec<Mat4> {
    let n = model.joint_nodes.len().min(MAX_JOINTS);
    if n == 0 || !model.has_skin {
        return Vec::new();
    }
    let mut locals: Vec<Mat4> = (0..n)
        .map(|j| model.rest_local.get(j).copied().unwrap_or(Mat4::IDENTITY))
        .collect();

    if !model.clips.is_empty() {
        let gesture_clip = input
            .gesture
            .clip_name()
            .and_then(|name| find_clip(model, name));
        let matched_gesture_clip = gesture_clip.is_some();
        let clip = gesture_clip
            .or_else(|| find_clip(model, preferred_state(input)))
            .or_else(|| model.clips.first());
        if let Some(clip) = clip {
            let dur = clip.duration.max(0.001);
            let sample_t = if matched_gesture_clip {
                input.gesture_time.max(0.0).rem_euclid(dur)
            } else {
                input.time.rem_euclid(dur)
            };
            let mut trs: Vec<(Vec3, Quat, Vec3)> = locals
                .iter()
                .map(|m| {
                    let (s, r, tr) = m.to_scale_rotation_translation();
                    (tr, r, s)
                })
                .collect();
            for ch in &clip.channels {
                let Some(j) = model.joint_nodes.iter().position(|&node| node == ch.node) else {
                    continue;
                };
                if j >= trs.len() {
                    continue;
                }
                match &ch.values {
                    ChannelValues::Translation(vals) => {
                        if let Some(t) = sample_channel_f32(&ch.times, vals, sample_t) {
                            trs[j].0 = Vec3::from(t);
                        }
                    }
                    ChannelValues::Rotation(vals) => {
                        if let Some(q) = sample_channel_quat(&ch.times, vals, sample_t) {
                            trs[j].1 = q;
                        }
                    }
                    ChannelValues::Scale(vals) => {
                        if let Some(s) = sample_channel_f32(&ch.times, vals, sample_t) {
                            trs[j].2 = Vec3::from(s);
                        }
                    }
                }
            }
            for (j, (tr, r, s)) in trs.into_iter().enumerate() {
                locals[j] = Mat4::from_scale_rotation_translation(s, r, tr);
            }
            apply_head_look(model, &mut locals, input.head_yaw, input.head_pitch);
            if !matched_gesture_clip && input.gesture != Gesture::None {
                let rr = is_bip001_rig(model).then(|| rest_global_rotations(model));
                apply_gesture_overlay(model, &mut locals, input, rr.as_deref());
            }
            if input.swing > 0.0 || input.swing_left > 0.0 {
                apply_arm_swings(model, &mut locals, input.swing, input.swing_left);
            }
            apply_secondary_flow(model, &mut locals, input, flow);
            return skin_matrices(model, &locals);
        }
    }

    // --- Procedural passive animation fallback (no glTF clips) ---
    let bones = model.bone_map;
    let t = input.time;
    let breathe = (t * 1.7).sin() * 0.025;
    let arm_breathe = (t * 1.7 - 0.5).sin() * 0.032;
    let speed = input.speed.max(0.0);
    let speed_amt = (speed / 4.3).clamp(0.0, 1.6);
    let phase = t * (3.2 + speed * 1.4);
    let stride = phase.sin() * 0.62 * speed_amt;
    let arm_swing = phase.sin() * 0.52 * speed_amt;
    let torso_twist = phase.sin() * 0.08 * speed_amt;

    let bip001 = is_bip001_rig(model);
    if bip001 {
        // Character-space retargeting for Bip001 (3ds Max / WuWa) rigs so
        // walking leg swing, arm swing, sword sweep, head look & hair/skirt
        // flow rotate around true world axes without twisting or folding legs.
        let rr = rest_global_rotations(model);
        let knee_l = stride.max(0.0) * 0.55;
        let knee_r = (-stride).max(0.0) * 0.55;
        rotate_bone_char(&mut locals, &rr, bones.leg_l, stride * 0.85, 0.0, 0.0);
        rotate_bone_char(&mut locals, &rr, bones.leg_r, -stride * 0.85, 0.0, 0.0);
        rotate_bone_char(&mut locals, &rr, bones.shin_l, knee_l, 0.0, 0.0);
        rotate_bone_char(&mut locals, &rr, bones.shin_r, knee_r, 0.0, 0.0);
        rotate_bone_char(&mut locals, &rr, bones.arm_l, -arm_swing * 0.85, 0.0, 0.0);
        rotate_bone_char(&mut locals, &rr, bones.arm_r, arm_swing * 0.85, 0.0, 0.0);
        if input.swing > 0.0 {
            let s = (input.swing.clamp(0.0, 1.0) * std::f32::consts::PI).sin();
            // Crisp sword sweep across character space (forward raise + cross-body swing).
            rotate_bone_char(&mut locals, &rr, bones.chest, 0.0, -s * 0.35, 0.0);
            rotate_bone_char(&mut locals, &rr, bones.arm_r, -s * 1.35, -s * 0.32, 0.0);
            rotate_bone_char(&mut locals, &rr, bones.forearm_r, -s * 0.45, 0.0, 0.0);
        }
        if input.swing_left > 0.0 {
            let s = (input.swing_left.clamp(0.0, 1.0) * std::f32::consts::PI).sin();
            rotate_bone_char(&mut locals, &rr, bones.arm_l, -s * 1.25, s * 0.28, 0.0);
            rotate_bone_char(&mut locals, &rr, bones.forearm_l, -s * 0.40, 0.0, 0.0);
        }
        let yaw = input.head_yaw.clamp(-65.0, 65.0).to_radians();
        let pitch = input.head_pitch.clamp(-45.0, 45.0).to_radians();
        rotate_bone_char(&mut locals, &rr, bones.neck, -pitch * 0.20, yaw * 0.30, 0.0);
        rotate_bone_char(&mut locals, &rr, bones.head, -pitch * 0.35, yaw * 0.50, 0.0);
        rotate_bone_char(&mut locals, &rr, bones.spine, breathe * 0.6, torso_twist * 0.4, 0.0);
        if input.gesture != Gesture::None {
            apply_gesture_overlay(model, &mut locals, input, Some(&rr));
        }
        apply_secondary_flow(model, &mut locals, input, flow);
        return skin_matrices(model, &locals);
    }

    // 1. Natural relaxed-arm rest offset (replaces stiff A-pose / T-pose).
    rotate_bone(&mut locals, bones.shoulder_l, 0.0, 0.0, -RELAXED_SHOULDER_DROP_Z);
    rotate_bone(&mut locals, bones.shoulder_r, 0.0, 0.0, RELAXED_SHOULDER_DROP_Z);
    rotate_bone(
        &mut locals,
        bones.arm_l,
        RELAXED_ARM_FWD_X,
        0.0,
        -RELAXED_ARM_DROP_Z - arm_breathe,
    );
    rotate_bone(
        &mut locals,
        bones.arm_r,
        RELAXED_ARM_FWD_X,
        0.0,
        RELAXED_ARM_DROP_Z + arm_breathe,
    );
    rotate_bone(&mut locals, bones.forearm_l, RELAXED_ELBOW_BEND_X, 0.0, 0.0);
    rotate_bone(&mut locals, bones.forearm_r, RELAXED_ELBOW_BEND_X, 0.0, 0.0);

    // 2. Idle breathing / subtle hip & torso sway.
    rotate_bone(&mut locals, bones.spine, breathe, torso_twist * 0.5, breathe * 0.45);
    rotate_bone(&mut locals, bones.chest, breathe * 0.85, torso_twist, 0.0);
    rotate_bone(
        &mut locals,
        bones.hips,
        0.0,
        (t * 0.7).sin() * 0.015 - torso_twist * 0.35,
        (phase * 0.5).sin() * 0.02 * speed_amt,
    );

    // 3. Crouch / sneak posture.
    if input.sneaking {
        rotate_bone(&mut locals, bones.hips, 0.26, 0.0, 0.0);
        rotate_bone(&mut locals, bones.spine, 0.16, 0.0, 0.0);
        rotate_bone(&mut locals, bones.leg_l, -0.32, 0.0, 0.0);
        rotate_bone(&mut locals, bones.leg_r, -0.32, 0.0, 0.0);
        rotate_bone(&mut locals, bones.shin_l, 0.42, 0.0, 0.0);
        rotate_bone(&mut locals, bones.shin_r, 0.42, 0.0, 0.0);
        rotate_bone(&mut locals, bones.foot_l, -0.14, 0.0, 0.0);
        rotate_bone(&mut locals, bones.foot_r, -0.14, 0.0, 0.0);
    }

    // 4. Locomotion (airborne balance vs smooth walk/run opposite arm-leg swing).
    if input.airborne {
        rotate_bone(&mut locals, bones.leg_l, -0.42, 0.0, 0.0);
        rotate_bone(&mut locals, bones.leg_r, -0.20, 0.0, 0.0);
        rotate_bone(&mut locals, bones.shin_l, 0.52, 0.0, 0.0);
        rotate_bone(&mut locals, bones.shin_r, 0.28, 0.0, 0.0);
        rotate_bone(&mut locals, bones.arm_l, -0.12, 0.0, 0.24);
        rotate_bone(&mut locals, bones.arm_r, -0.12, 0.0, -0.24);
        rotate_bone(&mut locals, bones.spine, -0.10, 0.0, 0.0);
    } else {
        let knee_l = stride.max(0.0) * 0.65;
        let knee_r = (-stride).max(0.0) * 0.65;
        let elbow_l = (-arm_swing).max(0.0) * 0.38;
        let elbow_r = arm_swing.max(0.0) * 0.38;
        rotate_bone(&mut locals, bones.leg_l, stride, 0.0, 0.0);
        rotate_bone(&mut locals, bones.leg_r, -stride, 0.0, 0.0);
        rotate_bone(&mut locals, bones.shin_l, knee_l, 0.0, 0.0);
        rotate_bone(&mut locals, bones.shin_r, knee_r, 0.0, 0.0);
        rotate_bone(&mut locals, bones.foot_l, -knee_l * 0.45, 0.0, 0.0);
        rotate_bone(&mut locals, bones.foot_r, -knee_r * 0.45, 0.0, 0.0);
        rotate_bone(&mut locals, bones.arm_l, -arm_swing, 0.0, 0.0);
        rotate_bone(&mut locals, bones.arm_r, arm_swing, 0.0, 0.0);
        rotate_bone(&mut locals, bones.forearm_l, -elbow_l, 0.0, 0.0);
        rotate_bone(&mut locals, bones.forearm_r, -elbow_r, 0.0, 0.0);
        if speed_amt > 0.3 {
            rotate_bone(&mut locals, bones.spine, speed_amt * 0.08, 0.0, 0.0);
        }
    }

    // 5. Subtle hurt recoil.
    if input.hurt > 0.0 {
        let h = input.hurt.clamp(0.0, 1.0);
        rotate_bone(&mut locals, bones.spine, -h * 0.18, 0.0, 0.0);
        rotate_bone(&mut locals, bones.chest, -h * 0.14, 0.0, 0.0);
    }

    // 6. Head + neck look-at tracking layered cleanly on top.
    apply_head_look(model, &mut locals, input.head_yaw, input.head_pitch);

    // 7. Expressive gesture overlay.
    if input.gesture != Gesture::None {
        apply_gesture_overlay(model, &mut locals, input, None);
    }

    // 8. Dual-arm swing (right mainhand & left offhand).
    if input.swing > 0.0 || input.swing_left > 0.0 {
        apply_arm_swings(model, &mut locals, input.swing, input.swing_left);
    }

    // 9. Secondary hair & skirt flow (zero-alloc damped spring/inertia).
    apply_secondary_flow(model, &mut locals, input, flow);

    skin_matrices(model, &locals)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glb_models::mesh::{AnimChannel, AnimClip, BoneMap, TextureData, fuzzy_bone_map};

    fn make_humanoid_rig() -> GltfModel {
        let joint_names: Vec<String> = [
            "Hips",
            "Spine",
            "Chest",
            "Neck",
            "Head",
            "Shoulder.L",
            "UpperArm.L",
            "ForeArm.L",
            "Hand.L",
            "Shoulder.R",
            "UpperArm.R",
            "ForeArm.R",
            "Hand.R",
            "Thigh.L",
            "Shin.L",
            "Foot.L",
            "Thigh.R",
            "Shin.R",
            "Foot.R",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        let n = joint_names.len();
        let joint_parent = vec![
            -1, // 0 Hips
            0,  // 1 Spine
            1,  // 2 Chest
            2,  // 3 Neck
            3,  // 4 Head
            2,  // 5 Shoulder.L
            5,  // 6 UpperArm.L
            6,  // 7 ForeArm.L
            7,  // 8 Hand.L
            2,  // 9 Shoulder.R
            9,  // 10 UpperArm.R
            10, // 11 ForeArm.R
            11, // 12 Hand.R
            0,  // 13 Thigh.L
            13, // 14 Shin.L
            14, // 15 Foot.L
            0,  // 16 Thigh.R
            16, // 17 Shin.R
            17, // 18 Foot.R
        ];
        let bone_map = fuzzy_bone_map(&joint_names);
        GltfModel {
            vertices: Vec::new(),
            indices: Vec::new(),
            texture: TextureData::white(),
            joint_nodes: (0..n).collect(),
            joint_parent,
            joint_prefix: vec![Mat4::IDENTITY; n],
            rest_local: vec![Mat4::IDENTITY; n],
            inverse_bind: vec![Mat4::IDENTITY; n],
            joint_names,
            clips: Vec::new(),
            has_skin: true,
            bone_map,
        }
    }

    fn make_static_model() -> GltfModel {
        GltfModel {
            vertices: Vec::new(),
            indices: Vec::new(),
            texture: TextureData::white(),
            joint_nodes: Vec::new(),
            joint_parent: Vec::new(),
            joint_prefix: Vec::new(),
            rest_local: Vec::new(),
            inverse_bind: Vec::new(),
            joint_names: Vec::new(),
            clips: Vec::new(),
            has_skin: false,
            bone_map: BoneMap::default(),
        }
    }

    fn mat_diff(a: Mat4, b: Mat4) -> f32 {
        let ca = a.to_cols_array();
        let cb = b.to_cols_array();
        ca.iter()
            .zip(cb.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max)
    }

    #[test]
    fn relaxed_rest_pose_differs_from_t_pose() {
        let model = make_humanoid_rig();
        let b = model.bone_map;
        let mats = sample_joint_matrices(&model, &AnimInput::default());
        assert_eq!(mats.len(), model.joint_nodes.len());
        assert!(mat_diff(mats[b.arm_l.unwrap()], Mat4::IDENTITY) > 0.25);
        assert!(mat_diff(mats[b.arm_r.unwrap()], Mat4::IDENTITY) > 0.25);
        assert!(mat_diff(mats[b.forearm_l.unwrap()], Mat4::IDENTITY) > 0.15);
        assert!(mat_diff(mats[b.forearm_r.unwrap()], Mat4::IDENTITY) > 0.15);
    }

    #[test]
    fn walk_moves_legs_arms_shins_and_forearms() {
        let model = make_humanoid_rig();
        let b = model.bone_map;
        let idle = sample_joint_matrices(
            &model,
            &AnimInput {
                time: 0.4,
                ..Default::default()
            },
        );
        let walk = sample_joint_matrices(
            &model,
            &AnimInput {
                speed: 4.3,
                time: 0.4,
                ..Default::default()
            },
        );
        assert!(mat_diff(walk[b.leg_l.unwrap()], idle[b.leg_l.unwrap()]) > 0.1);
        assert!(mat_diff(walk[b.leg_r.unwrap()], idle[b.leg_r.unwrap()]) > 0.1);
        assert!(mat_diff(walk[b.arm_l.unwrap()], idle[b.arm_l.unwrap()]) > 0.1);
        assert!(mat_diff(walk[b.arm_r.unwrap()], idle[b.arm_r.unwrap()]) > 0.1);
        assert!(mat_diff(walk[b.shin_l.unwrap()], idle[b.shin_l.unwrap()]) > 0.05
            || mat_diff(walk[b.shin_r.unwrap()], idle[b.shin_r.unwrap()]) > 0.05);
    }

    #[test]
    fn dual_arm_swing_moves_expected_arm() {
        let model = make_humanoid_rig();
        let b = model.bone_map;
        let base = sample_joint_matrices(&model, &AnimInput::default());
        let right = sample_joint_matrices(
            &model,
            &AnimInput {
                swing: 0.5,
                ..Default::default()
            },
        );
        let left = sample_joint_matrices(
            &model,
            &AnimInput {
                swing_left: 0.5,
                ..Default::default()
            },
        );
        assert!(mat_diff(right[b.arm_r.unwrap()], base[b.arm_r.unwrap()]) > 0.3);
        assert!(mat_diff(right[b.forearm_r.unwrap()], base[b.forearm_r.unwrap()]) > 0.2);
        assert!(mat_diff(left[b.arm_l.unwrap()], base[b.arm_l.unwrap()]) > 0.3);
        assert!(mat_diff(left[b.forearm_l.unwrap()], base[b.forearm_l.unwrap()]) > 0.2);
    }

    #[test]
    fn every_gesture_changes_expected_bones_cleanly() {
        let model = make_humanoid_rig();
        let b = model.bone_map;
        let base = sample_joint_matrices(
            &model,
            &AnimInput {
                time: 0.0,
                ..Default::default()
            },
        );

        let check = |g: Gesture, gt: f32, expected: &[Option<usize>]| {
            let pose = sample_joint_matrices(
                &model,
                &AnimInput {
                    gesture: g,
                    gesture_time: gt,
                    head_yaw: 20.0,
                    head_pitch: -10.0,
                    time: 0.0,
                    ..Default::default()
                },
            );
            for m in &pose {
                assert!(m.is_finite(), "non-finite matrix in gesture {:?}", g);
            }
            for idx in expected {
                let i = idx.expect("expected bone present");
                assert!(
                    mat_diff(pose[i], base[i]) > 0.05,
                    "gesture {:?} did not move bone {}",
                    g,
                    model.joint_names[i]
                );
            }
        };

        check(Gesture::Wave, 0.2, &[b.arm_r, b.forearm_r, b.hand_r]);
        check(Gesture::Point, 0.2, &[b.arm_r, b.forearm_r]);
        check(Gesture::Guard, 0.2, &[b.arm_l, b.arm_r, b.forearm_l, b.forearm_r]);
        check(Gesture::Surrender, 0.2, &[b.arm_l, b.arm_r, b.forearm_l, b.forearm_r]);
        check(Gesture::Clap, 0.12, &[b.arm_l, b.arm_r, b.forearm_l, b.forearm_r, b.hand_l, b.hand_r]);
        check(Gesture::HighFive, 0.15, &[b.arm_r, b.forearm_r, b.hand_r]);
        check(Gesture::Nod, 0.18, &[b.neck, b.head]);
        check(Gesture::ShakeHead, 0.15, &[b.neck, b.head]);
        check(Gesture::PunchL, 0.07, &[b.arm_l, b.forearm_l, b.chest]);
        check(Gesture::PunchR, 0.07, &[b.arm_r, b.forearm_r, b.chest]);
        check(Gesture::Bow, 0.4, &[b.hips, b.spine, b.chest, b.head]);
        check(Gesture::Cheer, 0.12, &[b.arm_l, b.arm_r, b.forearm_l, b.forearm_r, b.head]);
        check(Gesture::Think, 0.25, &[b.arm_r, b.forearm_r, b.arm_l, b.forearm_l, b.head]);
    }

    #[test]
    fn secondary_hair_and_skirt_spring_flow_stays_finite_and_reactive() {
        let joint_names: Vec<String> = [
            "Hips",
            "Spine",
            "Chest",
            "Head",
            "Hair_01",
            "Hair_02",
            "Skirt_01",
            "Ribbon_01",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        let n = joint_names.len();
        let model = GltfModel {
            vertices: Vec::new(),
            indices: Vec::new(),
            texture: TextureData::white(),
            joint_nodes: (0..n).collect(),
            joint_parent: vec![-1, 0, 1, 2, 3, 4, 0, 0],
            joint_prefix: vec![Mat4::IDENTITY; n],
            rest_local: vec![Mat4::IDENTITY; n],
            inverse_bind: vec![Mat4::IDENTITY; n],
            bone_map: fuzzy_bone_map(&joint_names),
            joint_names,
            clips: Vec::new(),
            has_skin: true,
        };
        assert!(model.bone_map.has_secondary_flow());
        let mut state = SecondaryFlowState::default();
        let idle = AnimInput {
            time: 0.0,
            ..Default::default()
        };
        step_secondary_flow(&mut state, &idle);
        let m_idle = sample_joint_matrices_with_flow(&model, &idle, Some(&state));

        let mut run_input = AnimInput {
            speed: 5.5,
            turn_rate: 180.0,
            airborne: true,
            time: 0.04,
            ..Default::default()
        };
        for step in 1..=10 {
            run_input.time = step as f32 * 0.04;
            step_secondary_flow(&mut state, &run_input);
        }
        assert!(state.hair.pitch.is_finite() && state.hair.roll.is_finite());
        assert!(state.skirt.pitch.is_finite() && state.skirt.roll.is_finite());
        assert!(state.hair.pitch.abs() <= 0.52 + 1e-5);
        assert!(state.skirt.pitch.abs() <= 0.42 + 1e-5);
        let m_run = sample_joint_matrices_with_flow(&model, &run_input, Some(&state));
        assert!(mat_diff(m_run[4], m_idle[4]) > 0.08, "hair did not flow");
        assert!(mat_diff(m_run[6], m_idle[6]) > 0.06, "skirt did not flow");
    }

    #[test]
    fn gesture_wire_parser_supports_seq_and_aliases() {
        assert_eq!(Gesture::parse_wire("wave:12"), Some((Gesture::Wave, Some(12))));
        assert_eq!(Gesture::parse_wire("high_five:99"), Some((Gesture::HighFive, Some(99))));
        assert_eq!(Gesture::parse_wire("none:22"), Some((Gesture::None, Some(22))));
        assert_eq!(Gesture::parse_wire("block"), Some((Gesture::Guard, None)));
        assert_eq!(Gesture::parse_wire("hands-up:3"), Some((Gesture::Surrender, Some(3))));
        assert_eq!(Gesture::parse_wire("bow:4"), Some((Gesture::Bow, Some(4))));
        assert_eq!(Gesture::parse_wire("cheer:5"), Some((Gesture::Cheer, Some(5))));
        assert_eq!(Gesture::parse_wire("think:6"), Some((Gesture::Think, Some(6))));
        assert_eq!(Gesture::parse_wire("unknown_move:1"), None);
    }

    #[test]
    fn embedded_clip_layers_gesture_when_no_gesture_clip_exists() {
        let mut model = make_humanoid_rig();
        model.clips.push(AnimClip {
            name: "idle".to_string(),
            duration: 1.0,
            channels: vec![AnimChannel {
                node: model.bone_map.hips.unwrap(),
                times: vec![0.0, 1.0],
                values: ChannelValues::Rotation(vec![[0.0, 0.0, 0.0, 1.0]; 2]),
            }],
        });
        let base = sample_joint_matrices(&model, &AnimInput::default());
        let wave = sample_joint_matrices(
            &model,
            &AnimInput {
                gesture: Gesture::Wave,
                gesture_time: 0.25,
                ..Default::default()
            },
        );
        assert!(mat_diff(wave[model.bone_map.arm_r.unwrap()], base[model.bone_map.arm_r.unwrap()]) > 0.3);
        assert!(mat_diff(wave[model.bone_map.hand_r.unwrap()], base[model.bone_map.hand_r.unwrap()]) > 0.2);
    }

    #[test]
    fn static_unrigged_model_is_strictly_clamped() {
        let model = make_static_model();
        let joints = sample_joint_matrices(&model, &AnimInput::default());
        assert!(joints.is_empty());

        for g in [
            Gesture::None,
            Gesture::Wave,
            Gesture::Point,
            Gesture::Guard,
            Gesture::Surrender,
            Gesture::Clap,
            Gesture::HighFive,
            Gesture::Nod,
            Gesture::ShakeHead,
            Gesture::PunchL,
            Gesture::PunchR,
            Gesture::Bow,
            Gesture::Cheer,
            Gesture::Think,
        ] {
            let m = static_model_motion(&AnimInput {
                speed: 999.0,
                hurt: 5.0,
                turn_rate: 9999.0,
                sneaking: false,
                airborne: false,
                swing: 1.0,
                swing_left: 1.0,
                head_yaw: 180.0,
                head_pitch: -90.0,
                gesture: g,
                gesture_time: 0.17,
                time: 1.23,
            });
            assert!((STATIC_MIN_BOB_Y..=STATIC_MAX_BOB_Y).contains(&m.bob_y));
            assert!(m.pitch_x.abs() <= STATIC_MAX_PITCH_RAD + 1e-6);
            assert!(m.roll_z.abs() <= STATIC_MAX_ROLL_RAD + 1e-6);
            assert!(m.yaw_y.abs() <= STATIC_MAX_YAW_RAD + 1e-6);
            assert!((0.97..=1.03).contains(&m.breathe_scale));
        }
    }

    #[test]
    fn bip001_rig_applies_all_gestures_and_stays_finite() {
        let mut model = make_humanoid_rig();
        model.joint_names = vec![
            "Bip001Pelvis_0115",
            "Bip001Spine_0223",
            "Bip001Spine2_0321",
            "Bip001Neck_0332",
            "Bip001Head_0343",
            "Bip001LClavicle_067",
            "Bip001LUpperArm_068",
            "Bip001LForearm_069",
            "Bip001LHand_070",
            "Bip001RClavicle_0119",
            "Bip001RUpperArm_0120",
            "Bip001RForearm_0121",
            "Bip001RHand_0122",
            "Bip001LThigh_0278",
            "Bip001LCalf_0280",
            "Bip001LFoot_0281",
            "Bip001RThigh_0293",
            "Bip001RCalf_0294",
            "Bip001RFoot_0295",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        // Rotate rest poses to simulate 3ds Max Bip001 X-down local bone axes.
        for m in &mut model.rest_local {
            *m = Mat4::from_quat(Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2));
        }
        model.bone_map = fuzzy_bone_map(&model.joint_names);
        let base = sample_joint_matrices(&model, &AnimInput::default());
        for g in [
            Gesture::Wave,
            Gesture::Point,
            Gesture::Guard,
            Gesture::Surrender,
            Gesture::Clap,
            Gesture::HighFive,
            Gesture::Nod,
            Gesture::ShakeHead,
            Gesture::PunchL,
            Gesture::PunchR,
            Gesture::Bow,
            Gesture::Cheer,
            Gesture::Think,
        ] {
            let mats = sample_joint_matrices(
                &model,
                &AnimInput {
                    gesture: g,
                    gesture_time: 0.35,
                    time: 0.35,
                    ..AnimInput::default()
                },
            );
            assert_eq!(mats.len(), base.len());
            assert!(mats.iter().all(|m| m.is_finite()), "non-finite matrix for {g:?}");
            assert!(
                mats.iter().zip(base.iter()).any(|(a, b)| !a.abs_diff_eq(*b, 1e-3)),
                "gesture {g:?} did not move any Bip001 bone"
            );
        }
    }

    #[test]
    fn joint_prefix_preserves_fbx_centimeter_root_scale() {
        // Simulates Sketchfab / FBX cm->m ancestor scale (0.01) above _rootJoint.
        let mut model = make_humanoid_rig();
        model.joint_prefix[0] = Mat4::from_scale(Vec3::splat(0.01));
        let mats = sample_joint_matrices(&model, &AnimInput::default());
        assert!(!mats.is_empty());
        // A vertex at 152 cm (152.0) must land around 1.52 blocks, not 152 blocks.
        let head_pt = mats[0].transform_point3(Vec3::new(0.0, 152.0, 0.0));
        assert!(
            (head_pt.y - 1.52).abs() < 0.05,
            "expected ~1.52m height after 0.01 root prefix, got {:?}",
            head_pt
        );
    }
}

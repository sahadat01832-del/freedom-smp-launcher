//! Hybrid animation controller:
//! 1. Samples & cross-fades embedded glTF clips (`idle`, `walk`, `run`, `jump`,
//!    `attack`, `sneak`) when the `.glb` has animations.
//! 2. Procedural passive animation fallback when `clips.is_empty()`: fuzzy-matched
//!    core bones get breathing, walk/run swing, jump tilt, sneak crouch, head look
//!    and right-arm attack swing.
//! 3. When the model has 0 joints (unrigged static mesh), returns no joints and the
//!    renderer applies subtle floating/bobbing + walk lean.

use glam::{EulerRot, Mat4, Quat, Vec3};

use super::mesh::{ChannelValues, GltfModel, MAX_JOINTS};

#[derive(Clone, Copy, Debug, Default)]
pub struct AnimInput {
    /// Horizontal speed in blocks per second.
    pub speed: f32,
    pub airborne: bool,
    pub sneaking: bool,
    /// Attack swing progress (1.0 just started -> 0.0 finished).
    pub swing: f32,
    pub head_yaw: f32,
    pub head_pitch: f32,
    /// Monotonic animation clock (seconds).
    pub time: f32,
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
    let f = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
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
    let f = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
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
        locals: &[Mat4],
        out: &mut Vec<Option<Mat4>>,
    ) -> Mat4 {
        if let Some(m) = out[j] {
            return m;
        }
        let m = {
            let p = parents.get(j).copied().unwrap_or(-1);
            if p >= 0 && (p as usize) < locals.len() {
                let parent = resolve(p as usize, parents, locals, out);
                parent * locals[j]
            } else {
                locals[j]
            }
        };
        out[j] = Some(m);
        m
    }
    for j in 0..n {
        let _ = resolve(j, &model.joint_parent, locals, &mut globals);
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
    if input.swing > 0.05 {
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

/// Samples animation clips (or runs the procedural fallback) and returns one
/// model-space skin matrix per kept joint (`global_pose * inverse_bind`).
#[must_use]
pub fn sample_joint_matrices(model: &GltfModel, input: &AnimInput) -> Vec<Mat4> {
    let n = model.joint_nodes.len().min(MAX_JOINTS);
    if n == 0 || !model.has_skin {
        return Vec::new();
    }
    let mut locals: Vec<Mat4> = (0..n)
        .map(|j| model.rest_local.get(j).copied().unwrap_or(Mat4::IDENTITY))
        .collect();

    if !model.clips.is_empty() {
        let state = preferred_state(input);
        let clip = find_clip(model, state).or_else(|| model.clips.first());
        if let Some(clip) = clip {
            let dur = clip.duration.max(0.001);
            let t = input.time.rem_euclid(dur);
            // Decompose rest locals into T/R/S overrides.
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
                        if let Some(t) = sample_channel_f32(&ch.times, vals, t) {
                            trs[j].0 = Vec3::from(t);
                        }
                    }
                    ChannelValues::Rotation(vals) => {
                        if let Some(q) = sample_channel_quat(&ch.times, vals, t) {
                            trs[j].1 = q;
                        }
                    }
                    ChannelValues::Scale(vals) => {
                        if let Some(s) = sample_channel_f32(&ch.times, vals, t) {
                            trs[j].2 = Vec3::from(s);
                        }
                    }
                }
            }
            for (j, (tr, r, s)) in trs.into_iter().enumerate() {
                locals[j] = Mat4::from_scale_rotation_translation(s, r, tr);
            }
            return skin_matrices(model, &locals);
        }
    }

    // --- Procedural passive animation fallback (no glTF clips) ---
    let bones = model.bone_map;
    let rotate = |locals: &mut Vec<Mat4>, idx: Option<usize>, x: f32, y: f32, z: f32| {
        if let Some(i) = idx
            && i < locals.len()
        {
            let delta = Mat4::from_quat(Quat::from_euler(EulerRot::XYZ, x, y, z));
            locals[i] *= delta;
        }
    };
    let t = input.time;
    let breathe = (t * 1.7).sin() * 0.025;
    let speed_amt = (input.speed / 4.3).clamp(0.0, 1.6);
    let phase = t * (3.2 + input.speed * 1.4);
    let stride = phase.sin() * 0.62 * speed_amt;
    let arm_swing = phase.sin() * 0.48 * speed_amt;

    // Idle breathing / sway.
    rotate(&mut locals, bones.spine, breathe, 0.0, breathe * 0.6);
    rotate(&mut locals, bones.chest, breathe * 0.8, 0.0, 0.0);
    rotate(&mut locals, bones.hips, 0.0, (t * 0.7).sin() * 0.015, 0.0);
    if input.sneaking {
        rotate(&mut locals, bones.hips, 0.28, 0.0, 0.0);
        rotate(&mut locals, bones.spine, 0.16, 0.0, 0.0);
    }
    if input.airborne {
        rotate(&mut locals, bones.leg_l, -0.42, 0.0, 0.0);
        rotate(&mut locals, bones.leg_r, -0.22, 0.0, 0.0);
        rotate(&mut locals, bones.arm_l, 0.0, 0.0, -0.55);
        rotate(&mut locals, bones.arm_r, 0.0, 0.0, 0.55);
        rotate(&mut locals, bones.spine, -0.12, 0.0, 0.0);
    } else {
        rotate(&mut locals, bones.leg_l, stride, 0.0, 0.0);
        rotate(&mut locals, bones.leg_r, -stride, 0.0, 0.0);
        rotate(&mut locals, bones.arm_l, -arm_swing, 0.0, 0.0);
        rotate(&mut locals, bones.arm_r, arm_swing, 0.0, 0.0);
    }
    // Head look-at (yaw/pitch).
    rotate(
        &mut locals,
        bones.head,
        -input.head_pitch.to_radians() * 0.5,
        input.head_yaw.to_radians() * 0.6,
        0.0,
    );
    // Right-arm attack swing.
    if input.swing > 0.0 {
        let arc = (input.swing * std::f32::consts::PI).sin();
        rotate(&mut locals, bones.arm_r, -arc * 1.35, 0.0, 0.0);
        rotate(&mut locals, bones.chest, 0.0, arc * 0.28, 0.0);
    }
    skin_matrices(model, &locals)
}

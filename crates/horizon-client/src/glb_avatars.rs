//! Game-side runtime integration for the Auto-LOD 3D `.glb` avatar system.
//!
//! The render crate owns the store, downloader, parser and wgpu pipeline. This
//! module turns Minecraft mobs (remote players, mannequins/NPCs) and the local
//! third-person player into `AvatarDraw` submissions, enforcing per-tier avatar
//! and distance budgets. When a model is not ready yet, or is outside budget, the
//! call returns `false` and the normal 2D skin is drawn.
//!
//! Gesture sync wire format (matches `pumpkin-core` Parts 1.4 & 2.2):
//! 1. `profile.properties` entry `name = "freedom_gesture"`,
//!    `value = "<gesture>:<seq>"` (e.g. `"wave:12"`, `"none:22"`).
//! 2. Fallback optional `custom_name` token: `glb_<model_id>:<gesture>` or `[g:<gesture>]`.
//! 3. Fallback optional `ModelStore::entity_gesture` map.
//! 4. Vanilla state fallback: `blocking` -> `Gesture::Guard`, `pose` -> crouch,
//!    and dual-arm `swing_right_arm` / `main_arm_left()`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, RwLock};

use glam::{DVec3, Mat4};
use horizon_client_render::glb_models::{
    self, AvatarDraw, Gesture, TIER_MAX_AVATARS, TIER_MAX_DISTANCE,
};

use crate::mobs::{self, Mob};

/// Profile property name sent by `pumpkin-core` for synced NPC gestures.
pub const GESTURE_PROPERTY_NAME: &str = "freedom_gesture";

const MAX_GESTURE_TRACKED: usize = 256;

static INIT: OnceLock<()> = OnceLock::new();
static LOCAL_USERNAME: RwLock<String> = RwLock::new(String::new());
static FRAME_AVATARS: AtomicUsize = AtomicUsize::new(0);
static GESTURE_CLOCK: LazyLock<Mutex<HashMap<u32, (Gesture, Option<u64>, f32)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Initialises the process-wide GLB runtime once and applies the quality pref.
pub fn init_runtime(home: &Path, gpu_name: &str, total_ram_mb: u64, quality: u8) {
    if INIT.set(()).is_ok() {
        glb_models::set_game_home(home.to_path_buf());
    }
    glb_models::set_device_profile(total_ram_mb, gpu_name);
    glb_models::set_quality(quality);
    glb_models::refresh_manifest();
}

/// Live "3D Models Quality" change (Auto / Low / Med / High / Off).
pub fn set_quality(quality: u8) {
    glb_models::set_quality(quality);
}

/// Remembers the local player name for remote-map lookups.
pub fn set_local_username(username: &str) {
    if let Ok(mut guard) = LOCAL_USERNAME.write() {
        *guard = username.trim().to_string();
    }
}

/// Sets the local player's active 3D `.glb` model id (`""` restores 2D skin).
pub fn set_local_model(model_id: &str) {
    glb_models::set_local_model(model_id);
}

/// Clears this frame's avatar submissions (called at the start of entity extraction).
pub fn begin_extract() {
    glb_models::begin_frame();
    FRAME_AVATARS.store(0, Ordering::Relaxed);
}

fn valid_model_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

fn dashed_uuid(u: u128) -> String {
    let hex = format!("{u:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// Parses `glb_<model_id>` or `glb_<model_id>:<gesture>` (also supports `|` / `#`).
fn parse_glb_custom_name(raw: &str) -> (Option<String>, Option<Gesture>) {
    let trimmed = raw.trim();
    let mut name_gesture = None;
    // Check inline `[g:<gesture>]` token anywhere in custom name.
    if let Some(start) = trimmed.find("[g:")
        && let Some(end_rel) = trimmed[start + 3..].find(']')
    {
        let token = &trimmed[start + 3..start + 3 + end_rel];
        name_gesture = Gesture::parse(token);
    }
    let Some(rest) = trimmed.strip_prefix("glb_") else {
        return (None, name_gesture);
    };
    let (id_part, tail_gesture) = if let Some((id, g)) = rest.split_once([':', '|', '#']) {
        let g_tok = g.split_whitespace().next().unwrap_or(g);
        let parsed = Gesture::parse_wire(g_tok).map(|(gst, _)| gst);
        (id, parsed)
    } else {
        (rest.split_whitespace().next().unwrap_or(rest), None)
    };
    let model_id = if valid_model_id(id_part) {
        Some(id_part.trim().to_ascii_lowercase())
    } else {
        None
    };
    (model_id, tail_gesture.or(name_gesture))
}

/// Extracts `(gesture, seq)` from a `freedom_gesture` profile property value.
fn parse_profile_gesture(mob: &Mob) -> Option<(Gesture, Option<u64>)> {
    let profile = mob.profile.as_ref()?;
    let prop = profile
        .properties
        .iter()
        .find(|p| p.name == GESTURE_PROPERTY_NAME)?;
    Gesture::parse_wire(&prop.value)
}

/// Resolves the active gesture and sequence number for a mob.
fn resolve_gesture(mob: &Mob) -> (Gesture, Option<u64>) {
    // 1. Primary server wire format: `profile.properties["freedom_gesture"] = "<gesture>:<seq>"`.
    if let Some((g, seq)) = parse_profile_gesture(mob) {
        if g == Gesture::None && mob.extra.blocking {
            return (Gesture::Guard, seq);
        }
        return (g, seq);
    }
    // 2. Fallback custom_name token (`glb_<id>:<gesture>` or `[g:<gesture>]`).
    if let Some(name) = mob.custom_name.as_deref()
        && let (_, Some(g)) = parse_glb_custom_name(name)
        && g != Gesture::None
    {
        return (g, None);
    }
    // 3. Fallback optional store map (by entity UUID, profile UUID, or profile name).
    let store = glb_models::global();
    if let Some(entity_uuid) = mob.entity_uuid
        && let Some((g, seq)) = store.entity_gesture(&dashed_uuid(entity_uuid))
    {
        return (g, Some(seq));
    }
    if let Some(profile) = &mob.profile {
        if let Some(uuid) = profile.uuid
            && let Some((g, seq)) = store.entity_gesture(&dashed_uuid(uuid))
        {
            return (g, Some(seq));
        }
        if let Some(name) = profile.name.as_deref()
            && let Some((g, seq)) = store.entity_gesture(name)
        {
            return (g, Some(seq));
        }
    }
    // 4. Vanilla state fallback (blocking shield/sword -> defensive guard).
    if mob.extra.blocking {
        return (Gesture::Guard, None);
    }
    (Gesture::None, None)
}

/// Tracks elapsed seconds inside the current gesture so `seq` changes restart phase at `0.0`.
fn track_gesture_time(mob_id: u32, gesture: Gesture, seq: Option<u64>, now: f32) -> f32 {
    if gesture == Gesture::None {
        if let Ok(mut map) = GESTURE_CLOCK.lock() {
            map.remove(&mob_id);
        }
        return 0.0;
    }
    let Ok(mut map) = GESTURE_CLOCK.lock() else {
        return now;
    };
    if map.len() > MAX_GESTURE_TRACKED {
        map.retain(|_, (_, _, started)| (now - *started).abs() < 600.0);
        if map.len() > MAX_GESTURE_TRACKED {
            map.clear();
        }
    }
    match map.get(&mob_id).copied() {
        Some((prev_g, prev_seq, started)) if prev_g == gesture && prev_seq == seq && now >= started => {
            now - started
        }
        _ => {
            map.insert(mob_id, (gesture, seq, now));
            0.0
        }
    }
}

/// Splits raw `attack_anim` into `(right_main_swing, left_off_swing)`.
fn resolve_swing_pair(raw_swing: f32, swing_right_arm: Option<bool>, main_arm_left: bool) -> (f32, f32) {
    let s = raw_swing.clamp(0.0, 1.0);
    if s <= 0.0 {
        return (0.0, 0.0);
    }
    let is_left = swing_right_arm.map_or(main_arm_left, |r| !r);
    if is_left { (0.0, s) } else { (s, 0.0) }
}

/// Resolves a mob's assigned 3D model id:
/// 1. custom name prefix `glb_<model_id>` (or `glb_<model_id>:<gesture>`),
/// 2. synced server player map by profile name / profile uuid,
/// 3. synced server NPC map by entity UUID (`mob.entity_uuid` from `AddEntity`).
pub fn mob_model_id(mob: &Mob) -> Option<String> {
    if let Some(name) = mob.custom_name.as_deref()
        && let (Some(id), _) = parse_glb_custom_name(name)
    {
        return Some(id);
    }
    let store = glb_models::global();
    if let Some(profile) = &mob.profile {
        let uuid = profile.uuid.map(dashed_uuid);
        if let Some(name) = profile.name.as_deref() {
            if let Some(id) = store.assignment_for(name, uuid.as_deref()) {
                return Some(id);
            }
        } else if let Some(id) = store.assignment_for("", uuid.as_deref()) {
            return Some(id);
        }
    }
    if let Some(entity_uuid) = mob.entity_uuid {
        let uuid = dashed_uuid(entity_uuid);
        if let Some(id) = store.assignment_for("", Some(&uuid)) {
            return Some(id);
        }
    }
    None
}

fn wrap_delta_deg(prev: f32, cur: f32) -> f32 {
    let mut delta = (cur - prev) % 360.0;
    if delta > 180.0 {
        delta -= 360.0;
    } else if delta < -180.0 {
        delta += 360.0;
    }
    delta
}

fn lerp_angle(prev: f32, cur: f32, alpha: f32) -> f32 {
    prev + wrap_delta_deg(prev, cur) * alpha
}

fn push_common(
    model_id: &str,
    mob: &Mob,
    alpha: f64,
    camera: DVec3,
    packed_light: u32,
    yaw_override: Option<f32>,
) -> bool {
    if mob.invisible {
        return false;
    }
    let store = glb_models::global();
    let Some(tier) = store.effective_tier() else {
        return false;
    };
    let tier_idx = (tier as usize).min(2);
    if FRAME_AVATARS.load(Ordering::Relaxed) >= TIER_MAX_AVATARS[tier_idx] {
        return false;
    }
    let at = DVec3::new(
        mob.previous.x + (mob.position.x - mob.previous.x) * alpha,
        mob.previous.y + (mob.position.y - mob.previous.y) * alpha,
        mob.previous.z + (mob.position.z - mob.previous.z) * alpha,
    );
    let dist = (at - camera).length();
    if !dist.is_finite() || dist > f64::from(TIER_MAX_DISTANCE[tier_idx]) {
        return false;
    }
    // Auto 2D fallback: only replace the vanilla body once the .glb is parsed.
    if store.ready_model(model_id).is_none() {
        return false;
    }
    let entry = store.entry_for(model_id);
    let scale = entry.as_ref().map_or(1.0, |e| e.scale);
    let y_offset = entry.as_ref().map_or(0.0, |e| e.y_offset);
    let yaw_offset_deg = entry.as_ref().map_or(0.0, |e| e.yaw_offset_deg);
    let body_yaw = lerp_angle(mob.previous_body_yaw, mob.body_yaw, alpha as f32);
    let yaw = yaw_override.unwrap_or(body_yaw);
    let head_yaw = wrap_delta_deg(body_yaw, mob.head_yaw);
    let turn_rate = wrap_delta_deg(mob.previous_body_yaw, mob.body_yaw) * 20.0;
    let speed = (mob.velocity.x * mob.velocity.x + mob.velocity.z * mob.velocity.z).sqrt() as f32;
    let (swing, swing_left) = resolve_swing_pair(
        mob.anim.attack_anim,
        mob.extra.swing_right_arm,
        mob.main_arm_left(),
    );
    let sneaking = mob.extra.crouching
        || mob.extra.pose == mobs::sync::CROUCHING
        || mob.extra.synced_pose == mobs::sync::CROUCHING;
    let hurt = (mob.hurt_time.max(0) as f32 / 10.0).clamp(0.0, 1.0);
    let time = (mob.age as f32) / 20.0 + (mob.id as f32) * 0.013;
    let (gesture, seq) = resolve_gesture(mob);
    let gesture_time = track_gesture_time(mob.id, gesture, seq, time);
    let block = ((packed_light >> 8) & 0xFF) as f32 / 240.0;
    let sky = (packed_light & 0xFF) as f32 / 240.0;
    let light = (0.18 + 0.62 * block + 0.20 * sky).clamp(0.05, 1.0);
    glb_models::push_avatar(AvatarDraw {
        entity_key: mob.id,
        model_id: model_id.trim().to_ascii_lowercase(),
        position: [
            (at.x - camera.x) as f32,
            (at.y - camera.y) as f32,
            (at.z - camera.z) as f32,
        ],
        yaw,
        head_yaw,
        head_pitch: mob.head_pitch,
        scale,
        y_offset,
        yaw_offset_deg,
        light,
        speed,
        airborne: !mob.on_ground,
        sneaking,
        swing,
        swing_left,
        turn_rate,
        hurt,
        gesture,
        gesture_time,
        time,
    });
    FRAME_AVATARS.fetch_add(1, Ordering::Relaxed);
    true
}

/// Objective 4: when the rigged `.glb` exposed this hand bone last frame,
/// move the held item to the real hand position. Vanilla rotation/scale
/// (swing arc, display transform) is kept; only the translation follows the
/// 3D hand. Unrigged models and first frames keep the vanilla side anchor.
pub fn glb_hand_item_transform(
    mob: &Mob,
    alpha: f64,
    camera: DVec3,
    left: bool,
    vanilla: Mat4,
) -> Mat4 {
    let Some(offset) = glb_models::global().hand_offset(mob.id, left) else {
        return vanilla;
    };
    let at = DVec3::new(
        mob.previous.x + (mob.position.x - mob.previous.x) * alpha,
        mob.previous.y + (mob.position.y - mob.previous.y) * alpha,
        mob.previous.z + (mob.position.z - mob.previous.z) * alpha,
    );
    let hand_rel = (at - camera)
        + DVec3::new(
            f64::from(offset[0]),
            f64::from(offset[1]),
            f64::from(offset[2]),
        );
    // Keep vanilla rotation/scale (swing arc + display), swap translation.
    let mut cols = vanilla.to_cols_array_2d();
    cols[3] = [0.0, 0.0, 0.0, 1.0];
    Mat4::from_translation(hand_rel.as_vec3()) * Mat4::from_cols_array_2d(&cols)
}

/// Submits a remote player / mannequin / NPC as a 3D `.glb` avatar when ready.
/// Returns `true` when the vanilla 2D body must be skipped for this mob.
pub fn try_push_mob(mob: &Mob, alpha: f64, camera: DVec3, packed_light: u32) -> bool {
    let Some(model_id) = mob_model_id(mob) else {
        return false;
    };
    push_common(&model_id, mob, alpha, camera, packed_light, None)
}

/// Submits the local player (third-person view only) as a 3D `.glb` avatar.
/// First-person view never calls this, so the camera never clips inside the head.
pub fn try_push_local(mob: &Mob, alpha: f64, camera: DVec3, packed_light: u32) -> bool {
    let store = glb_models::global();
    let local = store.local_model();
    let model_id = if local.is_empty() {
        let username = LOCAL_USERNAME
            .read()
            .map(|u| u.clone())
            .unwrap_or_default();
        let Some(id) = store.assignment_for(&username, None) else {
            return false;
        };
        id
    } else {
        local
    };
    push_common(&model_id, mob, alpha, camera, packed_light, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_name_parses_model_and_optional_gesture() {
        assert_eq!(
            parse_glb_custom_name("glb_chisa"),
            (Some("chisa".to_string()), None)
        );
        assert_eq!(
            parse_glb_custom_name("glb_chisa:wave"),
            (Some("chisa".to_string()), Some(Gesture::Wave))
        );
        assert_eq!(
            parse_glb_custom_name("glb_raiden|high_five"),
            (Some("raiden".to_string()), Some(Gesture::HighFive))
        );
        assert_eq!(
            parse_glb_custom_name("Chisa [g:point]"),
            (None, Some(Gesture::Point))
        );
    }

    #[test]
    fn dual_arm_swing_split_matches_hand() {
        assert_eq!(resolve_swing_pair(0.6, Some(true), false), (0.6, 0.0));
        assert_eq!(resolve_swing_pair(0.6, Some(false), false), (0.0, 0.6));
        assert_eq!(resolve_swing_pair(0.6, None, true), (0.0, 0.6));
        assert_eq!(resolve_swing_pair(0.6, None, false), (0.6, 0.0));
        assert_eq!(resolve_swing_pair(0.0, Some(false), false), (0.0, 0.0));
    }

    #[test]
    fn gesture_clock_resets_when_seq_changes() {
        let id = 999_991;
        assert_eq!(track_gesture_time(id, Gesture::Wave, Some(1), 10.0), 0.0);
        assert!((track_gesture_time(id, Gesture::Wave, Some(1), 10.4) - 0.4).abs() < 1e-4);
        assert_eq!(track_gesture_time(id, Gesture::Wave, Some(2), 10.5), 0.0);
        assert_eq!(track_gesture_time(id, Gesture::None, Some(3), 11.0), 0.0);
    }
}

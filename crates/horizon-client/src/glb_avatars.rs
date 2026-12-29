//! Game-side runtime integration for the Auto-LOD 3D `.glb` avatar system.
//!
//! The render crate owns the store, downloader, parser and wgpu pipeline. This
//! module turns Minecraft mobs (remote players, mannequins/NPCs) and the local
//! third-person player into `AvatarDraw` submissions, enforcing per-tier avatar
//! and distance budgets. When a model is not ready yet, or is outside budget, the
//! call returns `false` and the normal 2D skin is drawn.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};

use glam::DVec3;
use horizon_client_render::glb_models::{self, AvatarDraw, TIER_MAX_AVATARS, TIER_MAX_DISTANCE};

use crate::mobs::Mob;

static INIT: OnceLock<()> = OnceLock::new();
static LOCAL_USERNAME: RwLock<String> = RwLock::new(String::new());
static FRAME_AVATARS: AtomicUsize = AtomicUsize::new(0);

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

/// Resolves a mob's assigned 3D model id:
/// 1. custom name prefix `glb_<model_id>` (stage waifus / NPC mannequins),
/// 2. synced server player map by profile name / profile uuid,
/// 3. synced server NPC map by entity UUID (`mob.entity_uuid` from `AddEntity`).
pub fn mob_model_id(mob: &Mob) -> Option<String> {
    if let Some(name) = mob.custom_name.as_deref()
        && let Some(id) = name.trim().strip_prefix("glb_")
        && valid_model_id(id)
    {
        return Some(id.trim().to_ascii_lowercase());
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

fn lerp_angle(prev: f32, cur: f32, alpha: f32) -> f32 {
    let mut delta = (cur - prev) % 360.0;
    if delta > 180.0 {
        delta -= 360.0;
    } else if delta < -180.0 {
        delta += 360.0;
    }
    prev + delta * alpha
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
    let head_yaw = mob.head_yaw - body_yaw;
    let speed = (mob.velocity.x * mob.velocity.x + mob.velocity.z * mob.velocity.z).sqrt() as f32;
    let swing = mob.anim.attack_anim.clamp(0.0, 1.0);
    let time = (mob.age as f32) / 20.0 + (mob.id as f32) * 0.013;
    let block = ((packed_light >> 8) & 0xFF) as f32 / 240.0;
    let sky = (packed_light & 0xFF) as f32 / 240.0;
    let light = (0.18 + 0.62 * block + 0.20 * sky).clamp(0.05, 1.0);
    glb_models::push_avatar(AvatarDraw {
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
        sneaking: mob.extra.crouching,
        swing,
        time,
    });
    FRAME_AVATARS.fetch_add(1, Ordering::Relaxed);
    true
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

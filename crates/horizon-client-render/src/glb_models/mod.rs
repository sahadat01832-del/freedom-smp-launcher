//! Auto-LOD 3D `.glb` avatar model system (shared runtime + wgpu renderer).
//!
//! Layered design:
//! 1. Tiny model-id sync from the server (`username == model_id`, NPC uuid map).
//! 2. `models_manifest.json` from `freedom-smp-config` selects the `low` / `med` /
//!    `high` tier from device RAM + GPU.
//! 3. Background downloader + disk cache + SHA-256 verification (`loader.rs`).
//! 4. CPU parsing (`mesh.rs`), hybrid clip/procedural animation (`anim.rs`) and a
//!    dedicated skinned wgpu pipeline (`renderer.rs`).
//!
//! Automatic 2D fallback: an entity renders as a `.glb` avatar ONLY when a cached
//! model file is already parsed and within the tier's avatar/distance budget.
//! While downloading, on any error, when the tier is `Off`, or outside the budget,
//! the vanilla 2D skin stays visible.

pub mod anim;
pub mod loader;
pub mod manifest;
pub mod mesh;
pub mod renderer;

pub use anim::{Gesture, SecondaryFlowState, StaticMotion};
pub use manifest::{LodSpec, Manifest, ManifestAnimations, ManifestLod, ModelEntry};
pub use mesh::{BoneMap, GltfModel, Vertex};
pub use renderer::{AvatarDraw, GlbRenderer};

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

pub const MAX_JOINTS: usize = mesh::MAX_JOINTS;

/// 3D Models Quality preference values.
pub const QUALITY_AUTO: u8 = 0;
pub const QUALITY_LOW: u8 = 1;
pub const QUALITY_MED: u8 = 2;
pub const QUALITY_HIGH: u8 = 3;
pub const QUALITY_OFF: u8 = 4;

/// Tier ids: 0 = low, 1 = med, 2 = high.
pub const TIER_LOW: u8 = 0;
pub const TIER_MED: u8 = 1;
pub const TIER_HIGH: u8 = 2;

/// Maximum simultaneous 3D avatars per tier (further players stay 2D).
pub const TIER_MAX_AVATARS: [usize; 3] = [4, 8, 16];
/// LOD render distance in blocks per tier.
pub const TIER_MAX_DISTANCE: [f32; 3] = [24.0, 40.0, 64.0];

#[must_use]
pub fn tier_name(tier: u8) -> &'static str {
    match tier {
        TIER_LOW => "low",
        TIER_MED => "med",
        _ => "high",
    }
}

#[must_use]
pub fn tier_short_label(tier: u8) -> &'static str {
    match tier {
        TIER_LOW => "LOW",
        TIER_MED => "MED",
        _ => "HIGH",
    }
}

#[must_use]
pub fn format_tier(tier: u8) -> &'static str {
    match tier {
        TIER_LOW => "LOW",
        TIER_MED => "MED",
        _ => "HIGH",
    }
}

#[must_use]
pub fn quality_label(quality: u8) -> &'static str {
    match quality {
        QUALITY_LOW => "Low",
        QUALITY_MED => "Med",
        QUALITY_HIGH => "High",
        QUALITY_OFF => "Off",
        _ => "Auto",
    }
}

pub struct ModelStore {
    home: Mutex<Option<PathBuf>>,
    manifest: RwLock<Option<Manifest>>,
    manifest_loading: AtomicBool,
    models: Mutex<HashMap<String, Arc<GltfModel>>>,
    loading: Mutex<HashSet<String>>,
    failed: Mutex<HashSet<String>>,
    remote_models: RwLock<HashMap<String, String>>,
    remote_npcs: RwLock<HashMap<String, String>>,
    remote_gestures: RwLock<HashMap<String, (Gesture, u64)>>,
    local_model: RwLock<String>,
    quality: AtomicU8,
    auto_tier: AtomicU8,
    frame: AtomicU64,
    avatars: Mutex<Vec<AvatarDraw>>,
    avatar_count: std::sync::atomic::AtomicUsize,
    gpu_trim: AtomicBool,
    /// Objective 4: per-entity hand offsets (world-axis, from entity origin)
    /// computed by the renderer from `BoneMap.hand_r/hand_l` last frame.
    hand_offsets: Mutex<HashMap<u32, (Option<[f32; 3]>, Option<[f32; 3]>)>>,
}

static STORE: LazyLock<ModelStore> = LazyLock::new(ModelStore::new);

/// The process-wide GLB model store.
#[must_use]
pub fn global() -> &'static ModelStore {
    &STORE
}

fn spawn_manifest_fetch() {
    if global().manifest_loading.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("glb-manifest".into())
        .spawn(|| {
            let store = global();
            let home = store.home.lock().ok().and_then(|h| h.clone());
            if let Some(home) = home {
                match loader::load_manifest(&home) {
                    Ok(manifest) => {
                        log::info!(
                            "3D models manifest loaded: version={} entries={}",
                            manifest.manifest_version,
                            manifest.models.len()
                        );
                        if let Ok(mut guard) = store.manifest.write() {
                            *guard = Some(manifest);
                        }
                        if let Ok(mut failed) = store.failed.lock() {
                            failed.clear();
                        }
                    }
                    Err(err) => log::warn!("3D models manifest unavailable: {err}"),
                }
            }
            store.manifest_loading.store(false, Ordering::Release);
        });
}

fn spawn_model_load(model_id: String, tier: u8, spec: LodSpec) {
    let key = format!("{}|{}", model_id.to_ascii_lowercase(), tier);
    {
        let store = global();
        let Ok(mut loading) = store.loading.lock() else {
            return;
        };
        if loading.contains(&key) {
            return;
        }
        loading.insert(key.clone());
    }
    let _ = std::thread::Builder::new()
        .name("glb-download".into())
        .spawn(move || {
            let store = global();
            let home = store.home.lock().ok().and_then(|h| h.clone());
            let result = (|| -> Result<Arc<GltfModel>, String> {
                let home = home.ok_or_else(|| "game home not set".to_string())?;
                let bytes = loader::load_model_bytes(&home, &model_id, tier, &spec)?;
                let model = mesh::parse_glb(&bytes)?;
                Ok(Arc::new(model))
            })();
            match result {
                Ok(model) => {
                    if let Ok(mut models) = store.models.lock() {
                        models.insert(key.clone(), model);
                    }
                }
                Err(err) => {
                    log::warn!("3D model load failed for {key}: {err}");
                    if let Ok(mut failed) = store.failed.lock() {
                        failed.insert(key.clone());
                    }
                }
            }
            if let Ok(mut loading) = store.loading.lock() {
                loading.remove(&key);
            }
        });
}

impl ModelStore {
    fn new() -> Self {
        Self {
            home: Mutex::new(None),
            manifest: RwLock::new(None),
            manifest_loading: AtomicBool::new(false),
            models: Mutex::new(HashMap::new()),
            loading: Mutex::new(HashSet::new()),
            failed: Mutex::new(HashSet::new()),
            remote_models: RwLock::new(HashMap::new()),
            remote_npcs: RwLock::new(HashMap::new()),
            remote_gestures: RwLock::new(HashMap::new()),
            local_model: RwLock::new(String::new()),
            quality: AtomicU8::new(QUALITY_AUTO),
            auto_tier: AtomicU8::new(TIER_HIGH),
            frame: AtomicU64::new(0),
            avatars: Mutex::new(Vec::new()),
            avatar_count: std::sync::atomic::AtomicUsize::new(0),
            gpu_trim: AtomicBool::new(false),
            hand_offsets: Mutex::new(HashMap::new()),
        }
    }

    /// Replaces last frame's hand-offset table (renderer calls once per prepare).
    pub fn store_hand_offsets(
        &self,
        offsets: HashMap<u32, (Option<[f32; 3]>, Option<[f32; 3]>)>,
    ) {
        if let Ok(mut guard) = self.hand_offsets.lock() {
            *guard = offsets;
        }
    }

    /// World-axis offset of one hand from the entity origin, if the rigged
    /// model exposed that hand bone last frame (`left=false` -> `hand_r`).
    #[must_use]
    pub fn hand_offset(&self, entity_key: u32, left: bool) -> Option<[f32; 3]> {
        let guard = self.hand_offsets.lock().ok()?;
        let (right, left_hand) = guard.get(&entity_key)?;
        if left { *left_hand } else { *right }
    }

    /// Sets the game home directory once (used for `<game_home>/models_cache/`).
    pub fn set_game_home(&self, home: PathBuf) {
        let changed = match self.home.lock() {
            Ok(mut guard) => {
                if guard.as_ref() == Some(&home) {
                    false
                } else {
                    *guard = Some(home.clone());
                    true
                }
            }
            Err(_) => false,
        };
        if changed {
            // Parse any already-cached `.glb` eagerly only when assigned later.
            spawn_manifest_fetch();
        }
    }

    /// Computes the automatic tier from total RAM (MB) and the GPU renderer name:
    /// * `low`:  <= 4 GB RAM OR PowerVR / Mali-G52 (<= 4 GB class)
    /// * `med`:  6-8 GB Android (or 4-12 GB PC without low-end GPU)
    /// * `high`: >= 12 GB RAM or PC x64
    pub fn set_device_profile(&self, total_ram_mb: u64, gpu_name: &str) {
        let gpu = gpu_name.to_ascii_lowercase();
        let weak_gpu = gpu.contains("powervr")
            || gpu.contains("mali-g52")
            || gpu.contains("mali-g51")
            || gpu.contains("mali-g57")
            || gpu.contains("mali-g31")
            || gpu.contains("mali-t")
            || gpu.contains("adreno 61")
            || gpu.contains("adreno (tm) 61");
        let tier = if weak_gpu || (total_ram_mb > 0 && total_ram_mb <= 4096) {
            TIER_LOW
        } else if cfg!(any(target_os = "android", target_os = "ios")) {
            if total_ram_mb == 0 || total_ram_mb <= 8192 {
                TIER_MED
            } else {
                TIER_HIGH
            }
        } else if total_ram_mb >= 12 * 1024 || total_ram_mb == 0 {
            TIER_HIGH
        } else {
            TIER_MED
        };
        self.auto_tier.store(tier, Ordering::Relaxed);
    }

    pub fn set_quality(&self, quality: u8) {
        let q = quality.min(QUALITY_OFF);
        let prev_tier = self.effective_tier();
        self.quality.store(q, Ordering::Relaxed);
        if self.effective_tier() != prev_tier
            && let Ok(mut failed) = self.failed.lock()
        {
            failed.clear();
        }
    }

    #[must_use]
    pub fn quality(&self) -> u8 {
        self.quality.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn auto_tier(&self) -> u8 {
        self.auto_tier.load(Ordering::Relaxed)
    }

    /// Active tier (`Some(0..=2)`), or `None` when 3D Models Quality is Off.
    #[must_use]
    pub fn effective_tier(&self) -> Option<u8> {
        match self.quality() {
            QUALITY_OFF => None,
            QUALITY_LOW => Some(TIER_LOW),
            QUALITY_MED => Some(TIER_MED),
            QUALITY_HIGH => Some(TIER_HIGH),
            _ => Some(self.auto_tier()),
        }
    }

    /// UI badge text, e.g. `Auto: HIGH` or `Low` or `Off`.
    #[must_use]
    pub fn quality_badge(&self) -> String {
        let q = self.quality();
        match q {
            QUALITY_OFF => "OFF".to_string(),
            QUALITY_AUTO => format!("Auto: {}", tier_short_label(self.auto_tier())),
            _ => tier_short_label(self.effective_tier().unwrap_or(self.auto_tier())).to_string(),
        }
    }

    pub fn refresh_manifest(&self) {
        spawn_manifest_fetch();
    }

    #[must_use]
    pub fn manifest_clone(&self) -> Option<Manifest> {
        if self.manifest.read().ok().is_none_or(|m| m.is_none()) {
            spawn_manifest_fetch();
        }
        self.manifest.read().ok().and_then(|m| m.clone())
    }

    #[must_use]
    pub fn manifest_version(&self) -> String {
        self.manifest_clone()
            .map_or_else(|| "unknown".to_string(), |m| m.manifest_version)
    }

    #[must_use]
    pub fn manifest_entries(&self) -> Vec<ModelEntry> {
        self.manifest_clone().map_or_else(Vec::new, |m| m.models)
    }

    /// Avatar/NPC models shown in the Skins tab "3D Avatars (.glb)" section.
    #[must_use]
    pub fn avatar_entries(&self) -> Vec<ModelEntry> {
        self.manifest_entries()
            .into_iter()
            .filter(|m| m.category != "weapon")
            .collect()
    }

    #[must_use]
    pub fn entry_for(&self, model_id: &str) -> Option<ModelEntry> {
        let manifest = self.manifest_clone()?;
        manifest.entry(model_id).cloned()
    }

    /// Replaces the active server model-id sync map from `GET /api/features/models/list`.
    pub fn set_remote_models_json(&self, json: &str) {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(json) else {
            return;
        };
        if let Ok(mut map) = self.remote_models.write() {
            map.clear();
            if let Some(models) = val.get("models").and_then(serde_json::Value::as_object) {
                for (key, entry) in models {
                    let username = entry
                        .get("username")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(key)
                        .trim();
                    let model_id = entry
                        .get("model_id")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| entry.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    if !username.is_empty() && !model_id.is_empty() {
                        map.insert(username.to_ascii_lowercase(), model_id);
                    }
                }
            }
            // Single-assignment response shape `{ username, model_id }`.
            if let (Some(username), Some(model_id)) = (
                val.get("username").and_then(serde_json::Value::as_str),
                val.get("model_id").and_then(serde_json::Value::as_str),
            ) {
                let u = username.trim().to_ascii_lowercase();
                let m = model_id.trim().to_ascii_lowercase();
                if !u.is_empty() && !m.is_empty() {
                    map.insert(u, m);
                }
            }
        }
        if let Ok(mut npcs) = self.remote_npcs.write() {
            npcs.clear();
            if let Some(map) = val.get("npcs").and_then(serde_json::Value::as_object) {
                for (uuid, model_id) in map {
                    let id = model_id
                        .as_str()
                        .or_else(|| model_id.get("model_id").and_then(serde_json::Value::as_str))
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    if !id.is_empty() {
                        npcs.insert(uuid.trim().to_ascii_lowercase(), id);
                    }
                }
            }
        }
        // Optional gesture sync map (backwards-compatible with older servers).
        if let Some(map) = val.get("gestures").and_then(serde_json::Value::as_object)
            && let Ok(mut gestures) = self.remote_gestures.write()
        {
            gestures.clear();
            for (entity_key, raw) in map {
                let wire = raw
                    .as_str()
                    .or_else(|| raw.get("gesture").and_then(serde_json::Value::as_str));
                if let Some(w) = wire
                    && let Some((g, seq)) = Gesture::parse_wire(w)
                {
                    let key = entity_key.trim().to_ascii_lowercase();
                    if !key.is_empty() {
                        gestures.insert(key, (g, seq.unwrap_or(0)));
                    }
                }
            }
        }
    }

    /// Sets a synced gesture entry for an entity UUID or username.
    pub fn set_entity_gesture(&self, key: &str, gesture: Gesture, seq: u64) {
        let k = key.trim().to_ascii_lowercase();
        if k.is_empty() {
            return;
        }
        if let Ok(mut gestures) = self.remote_gestures.write() {
            if gesture == Gesture::None {
                gestures.remove(&k);
            } else {
                gestures.insert(k, (gesture, seq));
            }
        }
    }

    /// Reads an optional synced gesture entry for an entity UUID or username.
    #[must_use]
    pub fn entity_gesture(&self, key: &str) -> Option<(Gesture, u64)> {
        let k = key.trim().to_ascii_lowercase();
        if k.is_empty() {
            return None;
        }
        self.remote_gestures
            .read()
            .ok()
            .and_then(|g| g.get(&k).copied())
    }

    /// Updates one player's remote model id (`""` clears it).
    pub fn set_remote_model(&self, username: &str, model_id: &str) {
        let key = username.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if let Ok(mut map) = self.remote_models.write() {
            let id = model_id.trim().to_ascii_lowercase();
            if id.is_empty() {
                map.remove(&key);
            } else {
                map.insert(key, id);
            }
        }
    }

    /// Local player's selected 3D model (`""` = none / 2D skin).
    pub fn set_local_model(&self, model_id: &str) {
        if let Ok(mut guard) = self.local_model.write() {
            *guard = model_id.trim().to_ascii_lowercase();
        }
    }

    #[must_use]
    pub fn local_model(&self) -> String {
        self.local_model
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Resolves an entity's model id from the synced player/NPC maps.
    #[must_use]
    pub fn assignment_for(&self, username: &str, uuid: Option<&str>) -> Option<String> {
        let key = username.trim().to_ascii_lowercase();
        if !key.is_empty()
            && let Ok(map) = self.remote_models.read()
            && let Some(id) = map.get(&key)
        {
            return Some(id.clone());
        }
        if let Some(uuid) = uuid
            && let Ok(npcs) = self.remote_npcs.read()
            && let Some(id) = npcs.get(&uuid.trim().to_ascii_lowercase())
        {
            return Some(id.clone());
        }
        None
    }

    /// Returns the parsed model only if it is already cached in CPU memory for the
    /// active tier (otherwise triggers a background load and returns `None` so the
    /// caller keeps drawing the 2D skin until the `.glb` is ready).
    #[must_use]
    pub fn ready_model(&self, model_id: &str) -> Option<Arc<GltfModel>> {
        let id = model_id.trim().to_ascii_lowercase();
        if id.is_empty() {
            return None;
        }
        let tier = self.effective_tier()?;
        let key = format!("{id}|{tier}");
        if let Ok(models) = self.models.lock()
            && let Some(model) = models.get(&key)
        {
            return Some(model.clone());
        }
        if self.failed.lock().ok().is_some_and(|f| f.contains(&key)) {
            return None;
        }
        if self.loading.lock().ok().is_some_and(|l| l.contains(&key)) {
            return None;
        }
        let Some(entry) = self.entry_for(&id) else {
            spawn_manifest_fetch();
            return None;
        };
        let Some(spec) = entry.lod_spec(tier).cloned() else {
            return None;
        };
        // Respect the tier's GPU-safe joint cap even if a raw model slips through.
        let _ = spec.max_bones;
        spawn_model_load(id, tier, spec);
        None
    }

    pub fn begin_frame(&self) {
        self.frame.fetch_add(1, Ordering::Relaxed);
        self.avatar_count.store(0, Ordering::Release);
        if let Ok(mut avatars) = self.avatars.lock() {
            avatars.clear();
        }
    }

    /// Queues a ready avatar for this frame's wgpu draw (capped to 16 slots).
    pub fn push_avatar(&self, draw: AvatarDraw) {
        if let Ok(mut avatars) = self.avatars.lock()
            && avatars.len() < 16
        {
            avatars.push(draw);
            self.avatar_count.store(avatars.len(), Ordering::Release);
        }
    }

    #[must_use]
    pub fn avatar_count(&self) -> usize {
        self.avatar_count.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn current_avatars(&self) -> Vec<AvatarDraw> {
        self.avatars
            .lock()
            .map(|a| a.clone())
            .unwrap_or_default()
    }

    /// Requests GPU buffer eviction on the next frame (`trim_gpu_memory()`).
    pub fn request_gpu_trim(&self) {
        self.gpu_trim.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn take_gpu_trim(&self) -> bool {
        self.gpu_trim.swap(false, Ordering::AcqRel)
    }

    /// Under memory pressure, drops parsed CPU models not used this frame.
    pub fn trim_cpu(&self, aggressive: bool) {
        if aggressive && let Ok(mut models) = self.models.lock() {
            models.clear();
        }
        if aggressive && let Ok(mut failed) = self.failed.lock() {
            failed.clear();
        }
    }
}

// ---------------------------------------------------------------------------
// Convenience free functions for the game runtime (Android Java JNI + PC net sync)
// ---------------------------------------------------------------------------

pub fn set_game_home(home: PathBuf) {
    global().set_game_home(home);
}

pub fn set_device_profile(total_ram_mb: u64, gpu_name: &str) {
    global().set_device_profile(total_ram_mb, gpu_name);
}

pub fn set_quality(quality: u8) {
    global().set_quality(quality);
}

#[must_use]
pub fn active_quality_label() -> String {
    global().quality_badge()
}

#[must_use]
pub fn active_tier() -> Option<u8> {
    global().effective_tier()
}

pub fn refresh_manifest() {
    global().refresh_manifest();
}

pub fn set_remote_models_json(json: &str) {
    global().set_remote_models_json(json);
}

pub fn set_remote_model(username: &str, model_id: &str) {
    global().set_remote_model(username, model_id);
}

pub fn set_entity_gesture(key: &str, gesture: Gesture, seq: u64) {
    global().set_entity_gesture(key, gesture, seq);
}

pub fn set_local_model(model_id: &str) {
    global().set_local_model(model_id);
}

pub fn begin_frame() {
    global().begin_frame();
}

pub fn push_avatar(draw: AvatarDraw) {
    global().push_avatar(draw);
}

pub fn request_gpu_trim() {
    global().request_gpu_trim();
}

pub fn trim_cpu(aggressive: bool) {
    global().trim_cpu(aggressive);
}

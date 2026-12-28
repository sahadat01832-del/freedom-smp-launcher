//! `models_manifest.json` schema v1 (shared with `freedom-smp-config`).

use serde::{Deserialize, Serialize};

fn default_category() -> String {
    "avatar".to_string()
}

fn default_scale() -> f32 {
    1.0
}

fn default_max_bones() -> u32 {
    64
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Manifest {
    pub schema_version: u32,
    pub manifest_version: String,
    pub release_tag: String,
    pub cache_root: String,
    pub models: Vec<ModelEntry>,
}

impl Manifest {
    #[must_use]
    pub fn entry(&self, id: &str) -> Option<&ModelEntry> {
        let want = id.trim().to_ascii_lowercase();
        self.models
            .iter()
            .find(|m| m.id.trim().to_ascii_lowercase() == want)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub scale: f32,
    pub y_offset: f32,
    pub yaw_offset_deg: f32,
    pub fallback_2d_skin: String,
    pub fallback_2d_texture: String,
    pub lod: ManifestLod,
    pub animations: ManifestAnimations,
}

impl Default for ModelEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            category: default_category(),
            scale: default_scale(),
            y_offset: 0.0,
            yaw_offset_deg: 0.0,
            fallback_2d_skin: String::new(),
            fallback_2d_texture: String::new(),
            lod: ManifestLod::default(),
            animations: ManifestAnimations::default(),
        }
    }
}

impl ModelEntry {
    #[must_use]
    pub fn lod_spec(&self, tier: u8) -> Option<&LodSpec> {
        match tier {
            0 => self.lod.low.as_ref(),
            1 => self.lod.med.as_ref(),
            2 => self.lod.high.as_ref(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ManifestLod {
    pub low: Option<LodSpec>,
    pub med: Option<LodSpec>,
    pub high: Option<LodSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LodSpec {
    pub url: String,
    pub sha256: String,
    pub max_tris: u32,
    pub tex_px: u32,
    pub max_bones: u32,
}

impl Default for LodSpec {
    fn default() -> Self {
        Self {
            url: String::new(),
            sha256: String::new(),
            max_tris: 0,
            tex_px: 0,
            max_bones: default_max_bones(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ManifestAnimations {
    pub idle: Option<String>,
    pub walk: Option<String>,
    pub run: Option<String>,
    pub jump: Option<String>,
    pub attack: Option<String>,
    pub sneak: Option<String>,
    pub procedural_fallback: bool,
}

impl Default for ManifestAnimations {
    fn default() -> Self {
        Self {
            idle: Some("idle".to_string()),
            walk: Some("walk".to_string()),
            run: Some("run".to_string()),
            jump: Some("jump".to_string()),
            attack: Some("attack".to_string()),
            sneak: Some("sneak".to_string()),
            procedural_fallback: true,
        }
    }
}

impl ManifestAnimations {
    /// Preferred glTF clip name for an animation state, if configured.
    #[must_use]
    pub fn clip_for_state(&self, state: &str) -> Option<&str> {
        match state {
            "idle" => self.idle.as_deref(),
            "walk" => self.walk.as_deref(),
            "run" => self.run.as_deref(),
            "jump" => self.jump.as_deref(),
            "attack" => self.attack.as_deref(),
            "sneak" => self.sneak.as_deref(),
            _ => None,
        }
    }
}

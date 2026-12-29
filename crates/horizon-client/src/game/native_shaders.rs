//! Horizon's own shader packs in the game (docs/shaders.md): the pick in `shaderpacks/` (a
//! folder with `horizon-shaders.toml`, or a `.hshader`; `game/shader_packs.rs`) runs once it
//! passes `horizon_shader_api::check`. The pack is looked at twice a second: a saved file (or
//! saved option values) is checked and the pack rebuilt, and a
//! pack that fails is refused with its problems in the chat while the last good one keeps
//! drawing.

use std::{
    hash::{Hash, Hasher},
    path::Path,
    time::{Duration, Instant},
};

use horizon_client::text::Text;
use horizon_shader_api::{Pack, check};

use super::Game;

const LOOK_EVERY: Duration = Duration::from_millis(500);
const RED: u32 = 0xFF5555;

#[derive(Default)]
pub(super) struct NativeShaders {
    /// The pack's name in `shaderpacks/`, of either kind (`game/shader_packs.rs`); empty: none.
    pub picked: String,
    /// The pack's files when it was last read (`fingerprint`).
    stamp: Option<u64>,
    looked: Option<Instant>,
    /// True once we've already attempted loading a missing pack (prevents None == None skip).
    attempted: bool,
    /// True when the last attempt succeeded and the pack is expected to run.
    applied: bool,
}

impl NativeShaders {
    pub fn picking(name: &str) -> Self {
        Self {
            picked: name.to_owned(),
            ..Self::default()
        }
    }
}

impl Game<'_> {
    /// Builds the pack at `path` when its files changed since it was last read.
    pub(super) fn tick_native_shader_pack(&mut self, path: &Path) {
        let now = Instant::now();
        let state = &mut self.native_shaders;
        if state.looked.is_some_and(|t| now - t < LOOK_EVERY) {
            return;
        }
        state.looked = Some(now);
        let stamp = fingerprint(path);
        // A pack that was applied is re-applied whenever the renderer no
        // longer runs it (for example after a resource reload rebuilt the
        // renderer): never stay stuck on `attempted && stamp == state.stamp`.
        let active = self
            .renderer
            .as_ref()
            .is_some_and(|r| r.has_native_shader_pack());
        let settled = state.attempted
            && stamp == state.stamp
            && (stamp.is_none() || !state.applied || active);
        if settled {
            return;
        }
        let reload = state.stamp.is_some();
        state.stamp = stamp;
        state.attempted = true;
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let result = Pack::read(path).map_err(|e| vec![e]).and_then(|pack| {
            let report = check(&pack)
                .map_err(|p| p.iter().map(ToString::to_string).collect::<Vec<String>>())?;
            // The player's values (the pack's Shader Options page), else the defaults.
            let options = &pack.manifest.options;
            let mut values = horizon_client::shader_pack_list::load_values(path, options);
            // Freedom Native Shader: keep shadow & planar mirror options locked to `perf_tier`
            // (0=Fast shadowless, 1=Balanced 512px/56m shadows, 2=Ultra 1024px/96m shadows + mirror).
            if pack.manifest.id == "freedom_native" {
                let tier = options
                    .iter()
                    .position(|o| o.id == "perf_tier")
                    .and_then(|i| values.get(i).copied())
                    .map(|v| v.round().clamp(0.0, 2.0) as u32)
                    .unwrap_or(0);
                let set_opt = |vals: &mut Vec<f64>, id: &str, v: f64| {
                    if let Some(idx) = options.iter().position(|o| o.id == id)
                        && let Some(slot) = vals.get_mut(idx)
                    {
                        *slot = v;
                    }
                };
                match tier {
                    0 => {
                        set_opt(&mut values, "shadow_mode", 0.0);
                        set_opt(&mut values, "water_mirror", 0.0);
                        set_opt(&mut values, "bloom", 0.0);
                    }
                    1 => {
                        set_opt(&mut values, "shadow_mode", 1.0);
                        set_opt(&mut values, "shadow_res", 0.0); // "512"
                        set_opt(&mut values, "shadow_dist", 0.0); // "56"
                        set_opt(&mut values, "water_mirror", 0.0);
                    }
                    _ => {
                        set_opt(&mut values, "shadow_mode", 1.0);
                        set_opt(&mut values, "shadow_res", 1.0); // "1024"
                        set_opt(&mut values, "shadow_dist", 1.0); // "96"
                        set_opt(&mut values, "water_mirror", 1.0);
                    }
                }
            }
            let constants = options.iter().map(|o| o.id.clone()).zip(values).collect();
            let sprites = || {
                let layers = self.pack.render.sprite_layers.iter();
                layers.map(|(name, layer)| (name.as_str(), *layer))
            };
            let tags = pack.manifest.sprite_tags(sprites());
            let materials = pack.manifest.sprite_materials(sprites());
            // Each light-giving block state's `[[lights]]` colour, with its level.
            let mut lights = horizon_client::gfx::block_light::LightTable::default();
            if !pack.manifest.lights.is_empty() {
                for (id, state) in self.res.facts().states.iter().enumerate() {
                    if state.emission == 0 {
                        continue;
                    }
                    if let Some(color) = pack.manifest.light_of(&state.name) {
                        lights.insert(id as u32, (color, state.emission));
                    }
                }
            }
            let labels = renderer
                .set_native_shader_pack(Some((report, constants, tags, materials, lights)))
                .map_err(|e| vec![e])?;
            Ok((pack.manifest, labels))
        });
        // The resources were loaded without a native pack, so without the resource packs'
        // LabPBR maps its material stage reads: load them once, now that one runs.
        // Only reload when a resource pack is installed: with none there are no
        // LabPBR maps to read, and reloading would rebuild the renderer for nothing.
        let has_resource_packs = !self.settings.resource_packs.is_empty()
            || !self.server_packs.active.is_empty();
        if result.as_ref().is_ok_and(|(m, _)| m.material.is_some())
            && !horizon_client::sprites::labpbr_maps()
            && has_resource_packs
        {
            horizon_client::sprites::set_labpbr_maps(true);
            log::info!("Freedom: reloading resources for the LabPBR maps a native pack reads");
            // The resource reload builds a new renderer: mark the pack for
            // re-application so it comes back on the new renderer at once.
            self.native_shaders.applied = false;
            self.reload_packs();
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match result {
            Ok((m, labels)) => {
                self.native_shaders.applied = true;
                log::info!(
                    "[FreedomShaders] ACTIVE (Native WGSL) pack={} path={} stages=[{}] ({} ms)",
                    m.id,
                    path.display(),
                    labels.join(", "),
                    now.elapsed().as_millis()
                );
                horizon_client::freedom_bridge::set_shader_runtime_status("Active (Native WGSL)");
                let err_file = path
                    .parent()
                    .map(|d| d.join(horizon_client::freedom_bridge::SHADER_ERROR_FILE));
                if let Some(err_file) = err_file {
                    let _ = std::fs::remove_file(err_file);
                }
                if reload {
                    self.system_message(Text::literal(format!(
                        "Shader {} active (Native WGSL)",
                        m.name
                    )));
                }
            }
            Err(problems) => {
                self.native_shaders.applied = false;
                let err_summary = problems.join("; ");
                log::warn!(
                    "[FreedomShaders] Native WGSL rejected for pack={name} path={}: {err_summary}",
                    path.display()
                );
                for p in &problems {
                    log::warn!("[FreedomShaders]   detail: {p}");
                }
                let first_err = problems
                    .first()
                    .map(|s| s.chars().take(80).collect::<String>())
                    .unwrap_or_else(|| "invalid shader pack".to_owned());
                // Never silently masquerade a failed `.hshader` pack as a
                // single-pass filter look: revert cleanly to Vanilla OFF and
                // report the exact shader error.
                if let Some(renderer) = &mut self.renderer {
                    renderer.drop_shader_packs();
                    renderer.set_builtin_shader_style(0);
                }
                self.settings.horizon.shader_pack.clear();
                self.native_shaders.picked.clear();
                let status = format!("Shader Error: {first_err}");
                horizon_client::freedom_bridge::set_shader_runtime_status(&status);
                let err_file = path
                    .parent()
                    .map(|d| d.join(horizon_client::freedom_bridge::SHADER_ERROR_FILE));
                if let Some(err_file) = err_file {
                    let _ = std::fs::write(
                        &err_file,
                        format!("{name}: {}", err_summary.chars().take(700).collect::<String>()),
                    );
                }
                self.system_message(Text::literal(format!(
                    "Shader pack {name} failed: {first_err}"
                )));
            }
        }
    }
}

/// A hash of the names, sizes and modification times of the pack's files and of its saved
/// option values (`None` when the pack is unreadable).
fn fingerprint(path: &Path) -> Option<u64> {
    fn walk(path: &Path, hasher: &mut std::hash::DefaultHasher) -> Option<()> {
        let meta = std::fs::metadata(path).ok()?;
        path.hash(hasher);
        if meta.is_dir() {
            let mut entries: Vec<_> = std::fs::read_dir(path)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .collect();
            entries.sort();
            for entry in entries {
                walk(&entry, hasher)?;
            }
        } else {
            meta.len().hash(hasher);
            meta.modified().ok()?.hash(hasher);
        }
        Some(())
    }
    let mut hasher = std::hash::DefaultHasher::new();
    walk(path, &mut hasher)?;
    // The player's option values, when there are any.
    let values = horizon_client::shader_pack_list::values_path(path);
    let _ = walk(&values, &mut hasher);
    Some(hasher.finish())
}

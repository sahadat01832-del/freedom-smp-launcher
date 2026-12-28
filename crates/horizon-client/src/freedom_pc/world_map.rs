//! Per-server sandboxed 2D (pixel-sharp, hill-shaded) & 2.5D Isometric World Map +
//! Waypoints store for Freedom SMP PC Edition.
//!
//! Strict memory safety: bounded LRU region cache (max 64 tiles of 128x128), zero leaks across
//! servers (reset cleanly whenever `server_id` changes).
//!
//! Rendering is GPU-cached: the minimap tile is baked into one small RGBA texture (64x64)
//! only when the snapshot revision or view mode changes, then drawn as a single textured
//! quad by `ui_theme::Ui::map_texture`. No per-frame CPU `Ui::fill` quad flood.

use crate::freedom_bridge;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

pub const TILE_SIZE: usize = freedom_bridge::MINIMAP_TEX_SIZE; // 128
const MAX_TILES: usize = 64;
const MAP_TEX: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Waypoint {
    pub id: u64,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub dim: u8, // 0=Overworld, 1=Nether, 2=End
    pub color: u32,
}

#[derive(Clone)]
pub struct MapTile {
    pub argb: Vec<u32>,
    pub height: Vec<i16>,
    pub origin_x: i32,
    pub origin_z: i32,
    pub dim: u8,
    pub seq: u32,
}

pub struct WorldMapState {
    pub server_id: String,
    pub waypoints: Vec<Waypoint>,
    pub last_snapshot: Option<MapTile>,
    pub tiles: HashMap<(u8, i32, i32), MapTile>,
    pub last_seen_seq: u32,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_z: f32,
    pub iso_3d: bool,
    pub next_wp_id: u64,
    argb_scratch: Vec<i32>,
    height_scratch: Vec<i16>,
    map_rgba: Vec<u8>,
    map_revision: u32,
    map_baked: u32,
    map_baked_iso: bool,
}

impl Default for WorldMapState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldMapState {
    pub fn new() -> Self {
        Self {
            server_id: "freedom_smp".to_owned(),
            waypoints: Vec::new(),
            last_snapshot: None,
            tiles: HashMap::new(),
            last_seen_seq: 0,
            zoom: 1.5,
            pan_x: 0.0,
            pan_z: 0.0,
            iso_3d: false,
            next_wp_id: 1,
            argb_scratch: vec![0i32; freedom_bridge::MINIMAP_TEX_LEN],
            height_scratch: vec![0i16; freedom_bridge::MINIMAP_TEX_LEN],
            map_rgba: vec![0u8; MAP_TEX * MAP_TEX * 4],
            map_revision: 0,
            map_baked: u32::MAX,
            map_baked_iso: false,
        }
    }

    pub fn switch_server(&mut self, home: &Path, server_id: &str) {
        let clean = if server_id.trim().is_empty() {
            "local"
        } else {
            server_id.trim()
        };
        if self.server_id == clean {
            return;
        }
        self.server_id = clean.to_owned();
        self.tiles.clear();
        self.last_snapshot = None;
        self.last_seen_seq = 0;
        self.map_revision = 0;
        self.map_baked = u32::MAX;
        self.pan_x = 0.0;
        self.pan_z = 0.0;
        self.load_waypoints(home);
    }

    fn waypoints_path(&self, home: &Path) -> std::path::PathBuf {
        let safe: String = self
            .server_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            .take(48)
            .collect();
        let name = if safe.is_empty() { "local" } else { &safe };
        home.join(format!("freedom_waypoints_{name}.json"))
    }

    pub fn load_waypoints(&mut self, home: &Path) {
        let path = self.waypoints_path(home);
        self.waypoints = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        self.next_wp_id = self
            .waypoints
            .iter()
            .map(|w| w.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
    }

    pub fn save_waypoints(&self, home: &Path) {
        let path = self.waypoints_path(home);
        let tmp = path.with_extension("json.tmp");
        if let Ok(json) = serde_json::to_string_pretty(&self.waypoints) {
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    pub fn add_waypoint(&mut self, home: &Path, name: &str, x: i32, y: i32, z: i32, dim: u8) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let palette = [0xF59E0B, 0x10B981, 0x38BDF8, 0xF43F5E, 0xA855F7];
        let color = palette[(self.next_wp_id as usize) % palette.len()];
        let id = self.next_wp_id;
        self.next_wp_id += 1;
        self.waypoints.push(Waypoint {
            id,
            name: trimmed.chars().take(28).collect(),
            x,
            y,
            z,
            dim,
            color,
        });
        self.save_waypoints(home);
    }

    pub fn delete_waypoint(&mut self, home: &Path, id: u64) {
        self.waypoints.retain(|w| w.id != id);
        self.save_waypoints(home);
    }

    pub fn poll_snapshot(&mut self) {
        let rev = freedom_bridge::minimap_revision();
        if rev == 0 || rev == self.last_seen_seq {
            return;
        }
        let mut meta = [0i64; 4];
        let tag = freedom_bridge::copy_minimap_snapshot_with_meta(
            &mut self.argb_scratch,
            &mut self.height_scratch,
            Some(&mut meta),
        );
        if tag == 0 {
            return;
        }
        let seq = (tag as u32) & 0x3fff_ffff;
        self.last_seen_seq = seq;
        let origin_x = meta[0] as i32;
        let origin_z = meta[1] as i32;
        let dim = (meta[2].clamp(0, 2)) as u8;
        let argb: Vec<u32> = self.argb_scratch.iter().map(|&v| v as u32).collect();
        let tile = MapTile {
            argb,
            height: self.height_scratch.clone(),
            origin_x,
            origin_z,
            dim,
            seq,
        };
        let key = (dim, origin_x >> 6, origin_z >> 6);
        if self.tiles.len() >= MAX_TILES && !self.tiles.contains_key(&key) {
            if let Some(oldest) = self.tiles.iter().min_by_key(|(_, t)| t.seq).map(|(k, _)| *k) {
                self.tiles.remove(&oldest);
            }
        }
        self.tiles.insert(key, tile.clone());
        self.last_snapshot = Some(tile);
        self.map_revision = self.map_revision.wrapping_add(1).max(1);
    }

    /// Facing cardinal string from Minecraft yaw degrees.
    pub fn facing_cardinal(yaw_deg: f32) -> &'static str {
        let norm = yaw_deg.rem_euclid(360.0);
        if norm < 22.5 || norm >= 337.5 {
            "S"
        } else if norm < 67.5 {
            "SW"
        } else if norm < 112.5 {
            "W"
        } else if norm < 157.5 {
            "NW"
        } else if norm < 202.5 {
            "N"
        } else if norm < 247.5 {
            "NE"
        } else if norm < 292.5 {
            "E"
        } else {
            "SE"
        }
    }

    /// Bakes the current snapshot into the cached 64x64 RGBA texture (only on change).
    fn bake_map_texture(&mut self, iso: bool) {
        if self.map_baked == self.map_revision && self.map_baked_iso == iso {
            return;
        }
        self.map_rgba.fill(0);
        if let Some(tile) = &self.last_snapshot {
            if iso {
                // 2.5D isometric diamonds, painter's order (back to front).
                let base_h = tile.height[TILE_SIZE * (TILE_SIZE / 2) + (TILE_SIZE / 2)] as f32;
                for gz in 0..32usize {
                    for gx in 0..32usize {
                        let x = (gx * 4).min(TILE_SIZE - 1);
                        let z = (gz * 4).min(TILE_SIZE - 1);
                        let idx = z * TILE_SIZE + x;
                        let raw = tile.argb[idx];
                        if ((raw >> 24) & 0xFF) == 0 {
                            continue;
                        }
                        let h = (tile.height[idx] as f32 - base_h).clamp(-24.0, 24.0);
                        let col = shade_argb(raw, h * 0.9);
                        let sx = 30 + gx as i32 - gz as i32;
                        let sy = 8 + ((gx + gz) as i32) / 2 - (h * 0.3) as i32;
                        for dy in 0..2i32 {
                            for dx in 0..2i32 {
                                let px = sx + dx;
                                let py = sy + dy;
                                if (0..MAP_TEX as i32).contains(&px) && (0..MAP_TEX as i32).contains(&py) {
                                    let o = ((py as usize) * MAP_TEX + px as usize) * 4;
                                    self.map_rgba[o] = ((col >> 16) & 0xFF) as u8;
                                    self.map_rgba[o + 1] = ((col >> 8) & 0xFF) as u8;
                                    self.map_rgba[o + 2] = (col & 0xFF) as u8;
                                    self.map_rgba[o + 3] = 255;
                                }
                            }
                        }
                    }
                }
            } else {
                let step = TILE_SIZE / MAP_TEX;
                for gy in 0..MAP_TEX {
                    let z = gy * step;
                    for gx in 0..MAP_TEX {
                        let x = gx * step;
                        let idx = z * TILE_SIZE + x;
                        let raw = tile.argb[idx];
                        if ((raw >> 24) & 0xFF) == 0 {
                            continue;
                        }
                        let h_cur = tile.height[idx] as i32;
                        let h_prev = if z >= step {
                            tile.height[(z - step) * TILE_SIZE + x] as i32
                        } else {
                            h_cur
                        };
                        let slope = (h_cur - h_prev).clamp(-6, 6) as f32 * 4.5;
                        let col = shade_argb(raw, slope);
                        let o = (gy * MAP_TEX + gx) * 4;
                        self.map_rgba[o] = ((col >> 16) & 0xFF) as u8;
                        self.map_rgba[o + 1] = ((col >> 8) & 0xFF) as u8;
                        self.map_rgba[o + 2] = (col & 0xFF) as u8;
                        self.map_rgba[o + 3] = 255;
                    }
                }
            }
        }
        self.map_baked = self.map_revision;
        self.map_baked_iso = iso;
    }

    /// Draws the GPU-cached 2D / 2.5D hill-shaded map inside `rect` with a single textured quad.
    pub fn draw_map_surface(
        &mut self,
        ui: &mut crate::ui_theme::Ui,
        rect: [f32; 4],
        _sample_step: usize,
        iso_3d: bool,
    ) {
        let [rx, ry, rw, rh] = rect;
        ui.rounded(rx, ry, rw, rh, 8.0, crate::ui_theme::color::hex(0x0B111B, 240));
        if self.last_snapshot.is_none() {
            ui.text_centered(
                crate::ui_theme::Face::Medium,
                12.0,
                rx + rw * 0.5,
                ry + rh * 0.5 - 6.0,
                crate::ui_theme::color::hex(0x94A3B8, 255),
                "Exploring terrain...",
            );
            return;
        }
        self.bake_map_texture(iso_3d);
        let revision = self.map_revision ^ u32::from(iso_3d);
        ui.map_texture(
            "freedom_minimap",
            MAP_TEX as u32,
            &self.map_rgba,
            revision,
            rx,
            ry,
            rw,
            rh,
        );
    }
}

fn shade_argb(argb: u32, delta: f32) -> u32 {
    let r = (((argb >> 16) & 0xFF) as f32 + delta).clamp(0.0, 255.0) as u32;
    let g = (((argb >> 8) & 0xFF) as f32 + delta).clamp(0.0, 255.0) as u32;
    let b = ((argb & 0xFF) as f32 + delta).clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waypoints_stay_isolated_per_server_and_facing_maps_correctly() {
        assert_eq!(WorldMapState::facing_cardinal(0.0), "S");
        assert_eq!(WorldMapState::facing_cardinal(90.0), "W");
        assert_eq!(WorldMapState::facing_cardinal(180.0), "N");
        assert_eq!(WorldMapState::facing_cardinal(270.0), "E");

        let dir = std::env::temp_dir().join(format!("freedom-map-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = WorldMapState::new();
        m.switch_server(&dir, "freedom_smp");
        m.add_waypoint(&dir, "Spawn", 0, 64, 0, 0);
        assert_eq!(m.waypoints.len(), 1);
        m.switch_server(&dir, "ext_112233445566");
        assert!(m.waypoints.is_empty(), "waypoints must not leak across servers");
        m.switch_server(&dir, "freedom_smp");
        assert_eq!(m.waypoints.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

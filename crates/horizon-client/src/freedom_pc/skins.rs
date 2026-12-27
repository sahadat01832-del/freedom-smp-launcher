//! Full 30+ Skin Wardrobe & Custom PNG Importer for Freedom SMP PC Edition.
//! Matches `FreedomSkinsTab.java` filenames, groups, and Classic/Slim model sync
//! so Freedom Android & PC players see each other's skins seamlessly.

use super::find_bundled_file;
use crate::skin_head::{self, HeadSkin};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const MAX_SKIN_BYTES: usize = 64 * 1024;

pub const SKIN_GROUPS: [&str; 6] = [
    "All",
    "PvP / Tryhard",
    "Knight / Fantasy",
    "Anime / Cyber",
    "Classic / Aesthetic",
    "Custom",
];

/// Exact 30 bundled HD starter skins mirrored from `FreedomSkinsTab.java`.
pub const BUNDLED_SKINS: [(&str, &str, &str); 30] = [
    ("pvp_obsidian.png", "Obsidian", "PvP / Tryhard"),
    ("pvp_phantom.png", "Phantom", "PvP / Tryhard"),
    ("pvp_crimson_ace.png", "Crimson Ace", "PvP / Tryhard"),
    ("pvp_neon_strike.png", "Neon Strike", "PvP / Tryhard"),
    ("pvp_frost_blade.png", "Frost Blade", "PvP / Tryhard"),
    ("pvp_shadow_fox.png", "Shadow Fox", "PvP / Tryhard"),
    ("shadow_assassin.png", "Assassin", "PvP / Tryhard"),
    ("knight_paladin.png", "Paladin", "Knight / Fantasy"),
    ("knight_dragon.png", "Dragon", "Knight / Fantasy"),
    ("knight_emerald.png", "Emerald", "Knight / Fantasy"),
    ("knight_royal.png", "Royal", "Knight / Fantasy"),
    ("knight_frost.png", "Frost Guard", "Knight / Fantasy"),
    ("knight_valkyrie.png", "Valkyrie", "Knight / Fantasy"),
    ("freedom_knight.png", "Freedom", "Knight / Fantasy"),
    ("golden_warrior.png", "Gold Warrior", "Knight / Fantasy"),
    ("cyber_nova.png", "Nova", "Anime / Cyber"),
    ("cyber_katana.png", "Katana", "Anime / Cyber"),
    ("cyber_sakura.png", "Sakura", "Anime / Cyber"),
    ("cyber_glitch.png", "Glitch", "Anime / Cyber"),
    ("cyber_volt.png", "Volt", "Anime / Cyber"),
    ("cyber_ronin.png", "Ronin", "Anime / Cyber"),
    ("cyber_ranger.png", "Ranger", "Anime / Cyber"),
    ("classic_sunset.png", "Sunset", "Classic / Aesthetic"),
    ("classic_forest.png", "Forest", "Classic / Aesthetic"),
    ("classic_ocean.png", "Ocean", "Classic / Aesthetic"),
    ("classic_coffee.png", "Coffee", "Classic / Aesthetic"),
    ("classic_cloud.png", "Cloud", "Classic / Aesthetic"),
    ("classic_miner.png", "Miner", "Classic / Aesthetic"),
    ("classic_explorer.png", "Explorer", "Classic / Aesthetic"),
    ("emerald_builder.png", "Builder", "Classic / Aesthetic"),
];

#[derive(Clone, Debug)]
pub struct SkinEntry {
    pub id: String,
    pub label: String,
    pub group: String,
    pub is_custom: bool,
}

pub fn custom_skins_dir(home: &Path) -> PathBuf {
    home.join("custom_skins")
}

/// Lists all available skins (bundled + user-imported custom PNGs) filtered by group.
pub fn list_skins(home: &Path, group: &str) -> Vec<SkinEntry> {
    let mut out = Vec::new();
    if group == "All" || group == "Custom" {
        let dir = custom_skins_dir(home);
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut files: Vec<_> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")))
                .collect();
            files.sort();
            for p in files {
                if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
                    let stem = fname.strip_suffix(".png").unwrap_or(fname);
                    out.push(SkinEntry {
                        id: format!("custom:{fname}"),
                        label: stem.to_owned(),
                        group: "Custom".to_owned(),
                        is_custom: true,
                    });
                }
            }
        }
    }
    if group != "Custom" {
        for (file, label, grp) in BUNDLED_SKINS {
            if group == "All" || grp == group {
                out.push(SkinEntry {
                    id: file.to_owned(),
                    label: label.to_owned(),
                    group: grp.to_owned(),
                    is_custom: false,
                });
            }
        }
    }
    out
}

fn is_safe_png_filename(name: &str) -> bool {
    if name.is_empty() || name.len() > 80 {
        return false;
    }
    let p = Path::new(name);
    let mut comps = p.components();
    matches!(
        (comps.next(), comps.next()),
        (Some(std::path::Component::Normal(_)), None)
    ) && p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

pub fn resolve_skin_bytes(home: &Path, skin_id: &str) -> Option<Vec<u8>> {
    if let Some(fname) = skin_id.strip_prefix("custom:") {
        if !is_safe_png_filename(fname) {
            return None;
        }
        return std::fs::read(custom_skins_dir(home).join(fname)).ok();
    }
    if !is_safe_png_filename(skin_id) {
        return None;
    }
    let path = find_bundled_file(&format!("starter_skins/{skin_id}"))?;
    std::fs::read(path).ok()
}

pub fn validate_skin_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.is_empty() || bytes.len() > MAX_SKIN_BYTES {
        return Err("Skin PNG must be under 64 KB".to_owned());
    }
    // Check PNG header dimensions BEFORE decoding pixels to prevent decompression bombs on 4 GB PCs.
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|_| "Invalid PNG image".to_owned())?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    if w != 64 || (h != 32 && h != 64) {
        return Err("Skin must be 64x64 or 64x32 pixels".to_owned());
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG buffer overflow".to_owned())?;
    if buf_size > 256 * 1024 {
        return Err("Skin PNG buffer too large".to_owned());
    }
    let mut raw = vec![0u8; buf_size];
    let frame = reader
        .next_frame(&mut raw)
        .map_err(|_| "Corrupted PNG image".to_owned())?;
    let pixels = &raw[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => pixels
            .iter()
            .flat_map(|&g| [g, g, g, 255])
            .collect(),
        png::ColorType::Indexed => return Err("Unsupported indexed PNG".to_owned()),
    };
    if rgba.len() != (w as usize) * (h as usize) * 4 {
        return Err("Unexpected PNG pixel size".to_owned());
    }
    Ok((w, h, rgba))
}

/// Imports a custom PNG into `<game_home>/custom_skins/` and returns its `custom:<name>` id.
pub fn import_custom_skin(home: &Path, src: &Path) -> Result<String, String> {
    let bytes = std::fs::read(src).map_err(|e| format!("Could not read file: {e}"))?;
    validate_skin_png(&bytes)?;
    let raw_name = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("skin");
    let clean: String = raw_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(28)
        .collect();
    let stem = if clean.is_empty() { "custom_skin" } else { &clean };
    let fname = format!("{stem}.png");
    let dir = custom_skins_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create folder: {e}"))?;
    std::fs::write(dir.join(&fname), &bytes).map_err(|e| format!("Could not save skin: {e}"))?;
    Ok(format!("custom:{fname}"))
}

/// Writes the active skin to `<game_home>/horizon_skin/active_skin.png` + `active_skin_model.txt`
/// so `horizon_client::skins::appearance::configure` picks it up immediately on launch and live.
pub fn apply_active_skin(home: &Path, username: &str, skin_id: &str, model: &str) -> Result<Vec<u8>, String> {
    let bytes = resolve_skin_bytes(home, skin_id)
        .ok_or_else(|| format!("Skin not found: {skin_id}"))?;
    let (w, h, rgba) = validate_skin_png(&bytes)?;
    let out_dir = home.join("horizon_skin");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    std::fs::write(out_dir.join("active_skin.png"), &bytes).map_err(|e| e.to_string())?;
    let clean_model = if model == "slim" { "slim" } else { "classic" };
    std::fs::write(out_dir.join("active_skin_model.txt"), clean_model).map_err(|e| e.to_string())?;
    let _ = crate::skins::appearance::configure(home);
    if let Some(head) = skin_head::from_rgba(w, h, &rgba)
        && !username.trim().is_empty()
    {
        skin_head::remember(username, head);
    }
    Ok(bytes)
}

#[derive(Default)]
pub struct FaceCache {
    map: HashMap<String, Option<HeadSkin>>,
}

impl FaceCache {
    pub fn get(&mut self, home: &Path, skin_id: &str) -> Option<HeadSkin> {
        if let Some(cached) = self.map.get(skin_id) {
            return *cached;
        }
        if self.map.len() >= 64 {
            self.map.clear();
        }
        let decoded = resolve_skin_bytes(home, skin_id)
            .and_then(|bytes| validate_skin_png(&bytes).ok())
            .and_then(|(w, h, rgba)| skin_head::from_rgba(w, h, &rgba));
        self.map.insert(skin_id.to_owned(), decoded);
        decoded
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }
}

/// Draws a crisp 8x8 pixel skin face + hat layer using `ui_theme::Ui`.
pub fn draw_head(ui: &mut crate::ui_theme::Ui, x: f32, y: f32, size: f32, skin: &HeadSkin) {
    let px = size / 8.0;
    for r in 0..8 {
        for c in 0..8 {
            let base = skin.front[r][c];
            let hat = skin.hat[r][c];
            let rgb = if hat != 0 { hat } else { base };
            let col = crate::ui_theme::color::hex(rgb, 255);
            ui.fill(x + c as f32 * px, y + r as f32 * px, px + 0.25, px + 0.25, col);
        }
    }
}

//! A shader pack on disk: a folder holding `horizon-shaders.toml`, or the
//! same files zipped as a `.hshader` (what the registry and the launcher
//! carry). Both read into one [`Pack`].
use crate::manifest::{MANIFEST, Manifest};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
};

/// A packaged pack's extension.
pub const EXTENSION: &str = "hshader";
/// Bytes per WGSL file, per other file, and in all.
pub const MAX_WGSL: u64 = 256 << 10;
const MAX_OTHER: u64 = 1 << 20;
pub const MAX_TOTAL: u64 = 8 << 20;
/// Files in a `.hshader`.
const MAX_ENTRIES: usize = 512;
/// Files a pack may hold beside its manifest and WGSL.
const EXTRAS: [&str; 5] = [
    "README.md",
    "LICENSE",
    "LICENSE.md",
    "LICENSE.txt",
    "icon.png",
];

/// A pack read from a folder or a `.hshader`: its manifest and every file,
/// by path from the pack's root (`/`-separated).
#[derive(Debug)]
pub struct Pack {
    pub manifest: Manifest,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// A relative path made of plain parts: no root, `..`, `\`, empty or
/// hidden parts.
pub fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

/// Whether `path` is a pack of this format: a folder holding
/// `horizon-shaders.toml`, or a `.hshader` file.
pub fn is_pack(path: &Path) -> bool {
    path.join(MANIFEST).is_file()
        || (path.is_file() && path.extension().is_some_and(|e| e == EXTENSION))
}

impl Pack {
    /// Reads only the manifest, without loading or validating shader source.
    pub fn read_manifest(path: &Path) -> Result<Manifest, String> {
        if path.is_file()
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && let Some(builtin) = builtin_shader_pack(stem)
        {
            return Ok(builtin.manifest);
        }
        let file = std::fs::File::open(if path.is_dir() {
            path.join(MANIFEST)
        } else {
            path.to_path_buf()
        })
        .map_err(|e| e.to_string())?;
        let mut text = String::new();
        if path.is_dir() {
            file.take(MAX_OTHER + 1).read_to_string(&mut text)
        } else {
            let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
            zip.by_name(MANIFEST)
                .map_err(|e| e.to_string())?
                .take(MAX_OTHER + 1)
                .read_to_string(&mut text)
        }
        .map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_OTHER {
            return Err("shader manifest is too large".into());
        }
        Manifest::parse(&text)
    }

    /// Reads `path`: a `.hshader` file, or a folder (its hidden files and
    /// folders, such as `.git`, are skipped).
    pub fn read(path: &Path) -> Result<Pack, String> {
        let mut files = BTreeMap::new();
        if path.is_dir() {
            read_dir(path, "", &mut files)?;
        } else {
            let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| format!("{}: not a .{EXTENSION} (zip): {e}", path.display()))?;
            if zip.len() > MAX_ENTRIES {
                return Err(format!("over {MAX_ENTRIES} files in the package"));
            }
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
                if entry.is_dir() {
                    continue;
                }
                let name = entry.name().map_err(|e| e.to_string())?.into_owned();
                let mut bytes = Vec::new();
                (&mut entry)
                    .take(MAX_OTHER.max(MAX_WGSL) + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| format!("{name}: {e}"))?;
                if files.insert(name.clone(), bytes).is_some() {
                    return Err(format!("{name} is in the package twice"));
                }
            }
        }
        Pack::from_files(files)
    }

    /// Checks a pack's files: a manifest, the WGSL it names (as UTF-8),
    /// nothing it doesn't use, and sizes within bounds.
    pub fn from_files(files: BTreeMap<String, Vec<u8>>) -> Result<Pack, String> {
        let text = files
            .get(MANIFEST)
            .ok_or_else(|| format!("{MANIFEST}: missing at the pack's root"))?;
        let manifest = Manifest::parse(
            std::str::from_utf8(text).map_err(|_| format!("{MANIFEST}: not UTF-8"))?,
        )?;
        let used = manifest.files();
        let mut total = 0;
        for (name, bytes) in &files {
            if !plain_path(name) {
                return Err(format!("{name:?} is not a plain path"));
            }
            let size = bytes.len() as u64;
            total += size;
            let max = if name.ends_with(".wgsl") {
                if !used.contains(&name.as_str()) {
                    return Err(format!("{name} is not used by any stage or in shared"));
                }
                if std::str::from_utf8(bytes).is_err() {
                    return Err(format!("{name}: not UTF-8"));
                }
                MAX_WGSL
            } else if name == MANIFEST
                || EXTRAS.contains(&name.as_str())
                || manifest.textures.iter().any(|t| &t.file == name)
            {
                MAX_OTHER
            } else {
                return Err(format!(
                    "{name}: a pack holds only {MANIFEST}, .wgsl files, its [[textures]] and {}",
                    EXTRAS.join(", ")
                ));
            };
            if size > max {
                return Err(format!("{name} is over {} KiB", max >> 10));
            }
        }
        if total > MAX_TOTAL {
            return Err(format!("the pack is over {} MiB", MAX_TOTAL >> 20));
        }
        if let Some(t) = manifest
            .textures
            .iter()
            .find(|t| !files.contains_key(&t.file))
        {
            return Err(format!("{}: named in {MANIFEST} but missing", t.file));
        }
        if let Some(missing) = used.iter().find(|f| !files.contains_key(**f)) {
            return Err(format!("{missing}: named in {MANIFEST} but missing"));
        }
        Ok(Pack { manifest, files })
    }

    /// The bytes of the pack's file `file` (a `[[textures]]` image).
    pub fn source_bytes(&self, file: &str) -> Option<&[u8]> {
        self.files.get(file).map(Vec::as_slice)
    }

    /// A WGSL file's text (every file the manifest names is checked UTF-8).
    pub fn source(&self, file: &str) -> Option<&str> {
        self.files
            .get(file)
            .and_then(|b| std::str::from_utf8(b).ok())
    }

    /// The `.hshader` bytes: the files in path order, with fixed times and
    /// permissions, so the same pack always gives the same bytes (and the
    /// same SHA-256).
    pub fn package(&self) -> Result<Vec<u8>, String> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        let err = |e: zip::result::ZipError| e.to_string();
        for (name, bytes) in &self.files {
            zip.start_file(name.as_str(), options).map_err(err)?;
            zip.write_all(bytes).map_err(|e| e.to_string())?;
        }
        Ok(zip.finish().map_err(err)?.into_inner())
    }

    /// The SHA-256 of [`Pack::package`], in lowercase hex: the pack's
    /// identity in the registry.
    pub fn sha256(&self) -> Result<String, String> {
        Ok(sha256_hex(&self.package()?))
    }
}

/// SHA-256 in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_dir(dir: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let rel = format!("{prefix}{name}");
        if path.is_dir() {
            read_dir(&path, &format!("{rel}/"), files)?;
        } else {
            let size = entry.metadata().map_err(|e| format!("{rel}: {e}"))?.len();
            if size > MAX_TOTAL {
                return Err(format!("{rel} is over {} MiB", MAX_TOTAL >> 20));
            }
            let bytes = std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
            files.insert(rel, bytes);
        }
    }
    Ok(())
}


/// Bundled Freedom shader pack library: flagship + 20 phone-optimized presets.
pub const BUILTIN_SHADERS: &[(&str, &str, &str, u64)] = &[
    (
        "freedom_native",
        "Freedom Native Shader",
        "Original mobile TBDR-tuned WGSL shader with waving world, transparent refraction water, 3D colored block lights, glowing ores, quarter-res bloom, procedural clouds/aurora, ACES + Bayer dithering, 3 tiers (Fast/Balanced/Ultra) and 3 styles (Reimagined/Unbound/Spooky).",
        250_000,
    ),
    ("freedom_aurora", "Freedom Aurora", "Phone-fast clear sky with bright night aurora and soft unbound colors.", 180_000),
    ("freedom_zenith", "Freedom Zenith", "Crisp high-clarity daylight preset tuned for 4-6 chunk view distance on phones.", 180_000),
    ("freedom_cinematic", "Freedom Cinematic", "Balanced cinematic look with real shadows, soft bloom and rich contrast.", 180_000),
    ("freedom_bloodmoon", "Freedom Blood Moon", "Spooky night preset with blood moon, moody fog and balanced shadows.", 180_000),
    ("freedom_ultra", "Freedom Ultra", "Full quality preset: high shadows, water mirror reflection and bloom.", 180_000),
    ("freedom_performance", "Freedom Performance", "Maximum FPS preset: fast tier, no shadows, no bloom, light fog.", 180_000),
    ("freedom_vivid", "Freedom Vivid", "Vivid saturated colors and bloom for colorful phone screens.", 180_000),
    ("freedom_foggy", "Freedom Foggy", "Thick atmospheric fog for a mysterious look with minimum GPU cost.", 180_000),
    ("freedom_nightfall", "Freedom Nightfall", "Dark spooky nights with glowing bloom lights and low GPU load.", 180_000),
    ("freedom_daydream", "Freedom Daydream", "Bright balanced daylight preset with bloom and floaty clouds.", 180_000),
    ("freedom_retro", "Freedom Retro", "Static world, fast tier, clean colors for weak phones.", 180_000),
    ("freedom_ocean", "Freedom Ocean", "Water-focused ultra preset with mirror reflections and bloom.", 180_000),
    ("freedom_ember", "Freedom Ember", "Warm spooky ultra preset with shadows, bloom and mirror water.", 180_000),
    ("freedom_frost", "Freedom Frost", "Cool balanced preset with gentle fog and shadows.", 180_000),
    ("freedom_minimal", "Freedom Minimal", "Smallest GPU cost preset with near-vanilla clarity and minimal fog.", 180_000),
    ("freedom_storm", "Freedom Storm", "Heavy fog spooky weather mood with balanced shadows.", 180_000),
    ("freedom_goldenhour", "Freedom Golden Hour", "Warm sunset tones, balanced shadows and soft bloom.", 180_000),
    ("freedom_balanced", "Freedom Balanced", "All-round balanced fast preset for 4-8 GB phones.", 180_000),
    ("freedom_softlight", "Freedom Softlight", "Soft bloom daylight preset with light fog on the fast tier.", 180_000),
    ("freedom_sharp", "Freedom Sharp", "Sharp low-fog preset with fast tier for clear far terrain.", 180_000),
];

struct ShaderVariant {
    id: &'static str,
    style: &'static str,
    tier: &'static str,
    waving: bool,
    bloom: bool,
    fog: &'static str,
    shadow: bool,
    water: bool,
}

const SHADER_VARIANTS: &[ShaderVariant] = &[
    ShaderVariant { id: "freedom_aurora", style: "Unbound", tier: "Fast", waving: true, bloom: false, fog: "0.8", shadow: false, water: false },
    ShaderVariant { id: "freedom_zenith", style: "Reimagined", tier: "Fast", waving: true, bloom: false, fog: "0.7", shadow: false, water: false },
    ShaderVariant { id: "freedom_cinematic", style: "Reimagined", tier: "Balanced", waving: true, bloom: true, fog: "1.1", shadow: true, water: false },
    ShaderVariant { id: "freedom_bloodmoon", style: "Spooky", tier: "Balanced", waving: true, bloom: true, fog: "1.4", shadow: true, water: false },
    ShaderVariant { id: "freedom_ultra", style: "Reimagined", tier: "Ultra", waving: true, bloom: true, fog: "1.0", shadow: true, water: true },
    ShaderVariant { id: "freedom_performance", style: "Reimagined", tier: "Fast", waving: false, bloom: false, fog: "0.6", shadow: false, water: false },
    ShaderVariant { id: "freedom_vivid", style: "Unbound", tier: "Fast", waving: true, bloom: true, fog: "0.8", shadow: false, water: false },
    ShaderVariant { id: "freedom_foggy", style: "Spooky", tier: "Fast", waving: true, bloom: false, fog: "1.8", shadow: false, water: false },
    ShaderVariant { id: "freedom_nightfall", style: "Spooky", tier: "Fast", waving: true, bloom: true, fog: "0.9", shadow: false, water: false },
    ShaderVariant { id: "freedom_daydream", style: "Unbound", tier: "Balanced", waving: true, bloom: true, fog: "0.9", shadow: true, water: false },
    ShaderVariant { id: "freedom_retro", style: "Reimagined", tier: "Fast", waving: false, bloom: false, fog: "0.5", shadow: false, water: false },
    ShaderVariant { id: "freedom_ocean", style: "Unbound", tier: "Ultra", waving: true, bloom: true, fog: "0.9", shadow: true, water: true },
    ShaderVariant { id: "freedom_ember", style: "Spooky", tier: "Ultra", waving: true, bloom: true, fog: "1.2", shadow: true, water: true },
    ShaderVariant { id: "freedom_frost", style: "Unbound", tier: "Balanced", waving: true, bloom: false, fog: "1.2", shadow: true, water: false },
    ShaderVariant { id: "freedom_minimal", style: "Reimagined", tier: "Fast", waving: false, bloom: false, fog: "0.4", shadow: false, water: false },
    ShaderVariant { id: "freedom_storm", style: "Spooky", tier: "Balanced", waving: true, bloom: false, fog: "1.6", shadow: true, water: false },
    ShaderVariant { id: "freedom_goldenhour", style: "Reimagined", tier: "Balanced", waving: true, bloom: true, fog: "0.9", shadow: true, water: false },
    ShaderVariant { id: "freedom_balanced", style: "Unbound", tier: "Balanced", waving: true, bloom: false, fog: "1.0", shadow: true, water: false },
    ShaderVariant { id: "freedom_softlight", style: "Reimagined", tier: "Fast", waving: true, bloom: true, fog: "0.8", shadow: false, water: false },
    ShaderVariant { id: "freedom_sharp", style: "Unbound", tier: "Fast", waving: true, bloom: false, fog: "0.5", shadow: false, water: false },
];

fn variant_by_id(id: &str) -> Option<&'static ShaderVariant> {
    SHADER_VARIANTS.iter().find(|v| v.id == id)
}

fn set_option_default(manifest: &str, option_id: &str, new_default: &str) -> String {
    let mut out = String::with_capacity(manifest.len() + 32);
    let mut in_option = false;
    let mut matches = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("[[") {
            in_option = trimmed == "[[options]]";
            matches = false;
        } else if in_option && trimmed.starts_with("id = ") {
            matches = trimmed.trim_start_matches("id = ").trim_matches('"') == option_id;
        } else if in_option && matches && trimmed.starts_with("default = ") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push_str(indent);
            out.push_str("default = ");
            out.push_str(new_default);
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn apply_shader_variant(files: &mut BTreeMap<String, Vec<u8>>, id: &str) {
    let Some(v) = variant_by_id(id) else { return };
    let Some(meta) = BUILTIN_SHADERS.iter().find(|(pid, ..)| *pid == id) else { return };
    let Some(raw) = files.get(MANIFEST) else { return };
    let mut text = String::from_utf8_lossy(raw).into_owned();
    text = text.replace("id = \"freedom_native\"", &format!("id = \"{}\"", id));
    text = text.replace("name = \"Freedom Native Shader\"", &format!("name = \"{}\"", meta.1));
    text = text.replace(
        "Mobile TBDR-tuned WGSL shader with 3 tiers (Fast, Balanced, Ultra) and 3 styles (Reimagined, Unbound, Spooky).",
        meta.2,
    );
    text = set_option_default(&text, "perf_tier", &format!("\"{}\"", v.tier));
    text = set_option_default(&text, "visual_style", &format!("\"{}\"", v.style));
    text = set_option_default(&text, "waving_world", if v.waving { "true" } else { "false" });
    text = set_option_default(&text, "bloom", if v.bloom { "true" } else { "false" });
    text = set_option_default(&text, "fog_density", v.fog);
    text = set_option_default(&text, "shadow_mode", if v.shadow { "true" } else { "false" });
    text = set_option_default(&text, "water_mirror", if v.water { "true" } else { "false" });
    if v.tier == "Ultra" {
        text = set_option_default(&text, "shadow_res", "\"1024\"");
        text = set_option_default(&text, "shadow_dist", "\"96\"");
    }
    files.insert(MANIFEST.to_owned(), text.into_bytes());
}

/// Extended store library (kept empty — custom `.hshader` imports remain fully supported).
pub const HORIZON_SHADER_STORE_LIBRARY: [(&str, &str, &str, u64); 0] = [];

/// Returns all built-in Freedom Native Shader packs.
pub fn all_horizon_shader_packs() -> Vec<(&'static str, &'static str, &'static str, u64)> {
    BUILTIN_SHADERS.to_vec()
}

/// Builds the flagship `freedom_native` `.hshader` pack in memory.
pub fn builtin_shader_pack(id: &str) -> Option<Pack> {
    let clean_id = id
        .strip_prefix("horizon:")
        .unwrap_or(id)
        .strip_suffix(".hshader")
        .unwrap_or(id)
        .split('-')
        .next()
        .unwrap_or(id);
    if clean_id != "freedom_native" && variant_by_id(clean_id).is_none() {
        return None;
    }
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut add = |name: &str, content: &str| {
        files.insert(name.to_owned(), content.as_bytes().to_vec());
    };

    add(
        MANIFEST,
        r#"schema = 1
id = "freedom_native"
name = "Freedom Native Shader"
version = "2.4.1"
api = "0.1"
description = "Mobile TBDR-tuned WGSL shader with 3 tiers (Fast, Balanced, Ultra) and 3 styles (Reimagined, Unbound, Spooky)."
authors = ["Freedom SMP"]
license = "MIT"
shared = ["common.wgsl"]

[sky]
file = "sky.wgsl"
clouds = false
sun = true
stars = false

[vertex]
file = "vertex.wgsl"

[material]
file = "material.wgsl"
name = "Freedom Material"
fog = false

[[post]]
file = "post/bloom.wgsl"
name = "Freedom Quarter Bloom"
scale = 0.25
output = "bloom_tex"

[[post]]
file = "post/final.wgsl"
name = "Freedom Fog & ACES"

[shadow]
resolution = 512
distance = 56.0
option = "shadow_mode"
resolution_option = "shadow_res"
distance_option = "shadow_dist"
solid_materials = [1]

[reflection]
option = "water_mirror"

[[options]]
id = "perf_tier"
name = "Performance Tier"
description = "Fast (Shadowless Pro default for mobile), Balanced (512px shadows), or Ultra (1024px shadows + water mirror)."
type = "choice"
values = ["Fast", "Balanced", "Ultra"]
default = "Fast"

[[options]]
id = "visual_style"
name = "Visual Style"
description = "Reimagined (vibrant + blocky clouds), Unbound (fluffy clouds + aurora + bright ores), or Spooky (fog + blood moon + dark eyes)."
type = "choice"
values = ["Reimagined", "Unbound", "Spooky"]
default = "Reimagined"

[[options]]
id = "waving_world"
name = "Waving World"
description = "Gentle wind animation on leaves, plants, crops, and water."
type = "bool"
default = true

[[options]]
id = "bloom"
name = "Quarter-Res Bloom"
description = "Soft 0.25x glow on sun, torches, lava, and glowing ores."
type = "bool"
default = true

[[options]]
id = "fog_density"
name = "Fog Density"
description = "Atmospheric distance and cave fog strength tuned for view distance 4-6."
type = "float"
default = 1.0
min = 0.4
max = 2.0
step = 0.1

[[options]]
id = "shadow_mode"
name = "Real Shadows"
description = "Controlled automatically by Performance Tier (OFF in Fast, ON in Balanced/Ultra)."
type = "bool"
default = false

[[options]]
id = "shadow_res"
name = "Shadow Resolution"
description = "512 for Balanced, 1024 for Ultra."
type = "choice"
values = ["512", "1024"]
default = "512"

[[options]]
id = "shadow_dist"
name = "Shadow Distance"
description = "56 blocks for Balanced, 96 blocks for Ultra."
type = "choice"
values = ["56", "96"]
default = "56"

[[options]]
id = "water_mirror"
name = "Planar Water Mirror"
description = "Half-res mirror reflection (enabled automatically in Ultra tier)."
type = "bool"
default = false

[[pages]]
id = "main"
name = "Freedom Native Shader"
description = "Tier, style, and mobile performance controls."
columns = 2
items = ["perf_tier", "visual_style", "waving_world", "bloom", "fog_density", "page:advanced"]

[[pages]]
id = "advanced"
name = "Shadows & Reflections"
description = "Overrides managed automatically by Performance Tier."
columns = 2
items = ["shadow_mode", "water_mirror", "shadow_res", "shadow_dist"]

[[materials]]
id = 1
sprites = ["*leaves*", "*azalea*"]

[[materials]]
id = 2
sprites = ["*short_grass*", "*tall_grass*", "*fern*", "*dandelion*", "*poppy*", "*tulip*", "*oxeye_daisy*", "*cornflower*", "*lily_of_the_valley*", "*azure_bluet*", "*allium*", "*blue_orchid*", "*wheat_stage*", "*carrots_stage*", "*potatoes_stage*", "*beetroots_stage*", "*vine*", "*kelp*", "*seagrass*", "*sapling*", "*sweet_berry*", "*torchflower*", "*pitcher_plant*"]

[[tags]]
id = "leaves"
sprites = ["block/*leaves"]

[[tags]]
id = "foliage"
sprites = ["block/*_grass", "block/*fern", "block/*tulip", "block/poppy", "block/dandelion", "block/*sapling", "block/vine"]

[[tags]]
id = "emissive_ore"
sprites = ["block/*diamond_ore", "block/*emerald_ore", "block/*redstone_ore", "block/*gold_ore", "block/*lapis_ore", "block/*copper_ore", "block/*amethyst_cluster", "block/glow_lichen", "block/*sculk_vein", "block/sculk_catalyst", "block/sculk_sensor", "block/sculk_shrieker", "block/ancient_debris"]

[[tags]]
id = "emissive_warm"
sprites = ["block/torch", "block/wall_torch", "block/lantern", "block/glowstone", "block/shroomlight", "block/sea_lantern", "block/*campfire", "block/magma", "block/*lava", "block/jack_o_lantern", "block/*froglight", "block/end_rod"]

[[tags]]
id = "emissive_soul"
sprites = ["block/soul_torch", "block/soul_lantern", "block/soul_fire", "block/soul_campfire", "block/respawn_anchor"]

[[tags]]
id = "spooky_surface"
sprites = ["block/stone", "block/*deepslate", "block/*_log", "block/*_planks", "block/dirt", "block/cobblestone", "block/netherrack"]

[[lights]]
blocks = ["*soul_torch*", "*soul_lantern*", "*soul_fire*", "*soul_campfire*", "*conduit*"]
color = [0.22, 0.78, 1.0]

[[lights]]
blocks = ["*redstone_torch*", "*redstone_lamp*", "*redstone_ore*", "*redstone_block*"]
color = [1.0, 0.24, 0.16]

[[lights]]
blocks = ["*lava*", "*magma*", "*fire*", "*campfire*", "*blaze*"]
color = [1.0, 0.42, 0.12]

[[lights]]
blocks = ["*amethyst*", "*crying_obsidian*", "*respawn_anchor*", "*end_portal*"]
color = [0.68, 0.36, 1.0]

[[lights]]
blocks = ["*sea_lantern*", "*prismarine*", "*glow_lichen*", "*sculk*"]
color = [0.36, 0.92, 0.88]

[[lights]]
blocks = ["*torch*", "*lantern*", "*glowstone*", "*shroomlight*", "*froglight*", "*jack_o_lantern*", "*end_rod*", "*candle*"]
color = [1.0, 0.74, 0.38]

[budget]
gpu_ms = 2.5
"#,
    );

    add(
        "common.wgsl",
        r#"fn fn_lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn fn_hash21(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(123.34, 456.21));
    let r = q + dot(q, q + 45.32);
    return fract(r.x * r.y);
}

fn fn_noise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = fn_hash21(i);
    let b = fn_hash21(i + vec2<f32>(1.0, 0.0));
    let c = fn_hash21(i + vec2<f32>(0.0, 1.0));
    let d = fn_hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fn_fbm2(p: vec2<f32>) -> f32 {
    var acc = fn_noise2(p) * 0.55;
    acc = acc + fn_noise2(p * 2.07 + vec2<f32>(5.2, 1.3)) * 0.30;
    acc = acc + fn_noise2(p * 4.13 + vec2<f32>(1.7, 9.2)) * 0.15;
    return acc;
}

// Pure bitwise 4x4 ordered Bayer matrix in [-0.5, 0.5], zero array indexing (GLES 3.0 safe).
fn fn_bayer4(pixel: vec2<i32>) -> f32 {
    let x = pixel.x & 3;
    let y = pixel.y & 3;
    let b0 = (x ^ y) & 1;
    let b1 = y & 1;
    let b2 = ((x ^ y) & 2) >> 1;
    let b3 = (y & 2) >> 1;
    let idx = (b0 << 3) | (b1 << 2) | (b2 << 1) | b3;
    return (f32(idx) + 0.5) * 0.0625 - 0.5;
}

fn fn_aces(x: vec3<f32>) -> vec3<f32> {
    let c = max(x, vec3<f32>(0.0));
    let num = c * (2.51 * c + 0.03);
    let den = c * (2.43 * c + 0.59) + 0.14;
    return clamp(num / max(den, vec3<f32>(0.0001)), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn fn_wave_h(xz: vec2<f32>, t: f32) -> f32 {
    let w1 = sin(xz.x * 1.45 + xz.y * 0.72 + t * 1.9);
    let w2 = sin(xz.x * 0.68 - xz.y * 1.85 + t * 2.35) * 0.65;
    let w3 = sin((xz.x + xz.y) * 2.8 - t * 3.1) * 0.30;
    return (w1 + w2 + w3) * 0.032;
}
"#,
    );

    add(
        "vertex.wgsl",
        r#"override waving_world: bool = true;

fn vertex(input: VertexInput) -> vec3<f32> {
    if !waving_world {
        return input.position;
    }
    let world = input.position + frame.camera_position;
    let dist = length(input.position);
    if dist > 84.0 {
        return input.position;
    }
    let fade = 1.0 - smoothstep(52.0, 84.0, dist);
    let storm = 1.0 + frame.rain * 0.8 + frame.thunder * 0.6;
    let t = frame.time;

    // Gentle wind sway on leaves (material 1).
    if input.material == 1u {
        let phase = world.x * 0.75 + world.z * 0.62 + world.y * 0.48;
        let gust = sin(t * 1.65 + phase) * 0.032 + sin(t * 2.9 + world.z * 1.1) * 0.012;
        return input.position + vec3<f32>(gust, sin(t * 2.1 + phase) * 0.010, gust * 0.65) * storm * fade;
    }

    // Ground-anchored sway on grass, flowers, crops, and vines (material 2).
    if input.material == 2u {
        let top_weight = clamp(1.0 - input.uv.y, 0.0, 1.0);
        let weight = top_weight * fade * storm;
        let phase = world.x * 1.15 + world.z * 0.95;
        let sway_x = sin(t * 2.2 + phase) * 0.062 + sin(t * 3.7 + phase * 1.4) * 0.02;
        let sway_z = cos(t * 1.85 + phase * 0.85) * 0.038;
        return input.position + vec3<f32>(sway_x, 0.0, sway_z) * weight;
    }

    // Subtle rolling ripple on top surface of water (fluid == 1, face == 1 up).
    if input.fluid == 1u && input.face == 1u {
        let h = fn_wave_h(world.xz, t) * (0.65 + 0.35 * storm) * fade;
        return input.position + vec3<f32>(0.0, h - 0.025, 0.0);
    }

    return input.position;
}
"#,
    );

    add(
        "sky.wgsl",
        r#"override visual_style: u32 = 0u;

fn sky(input: SkyInput) -> vec4<f32> {
    let d = normalize(input.direction);
    let sun_dir = normalize(frame.sun_direction);
    let moon_dir = normalize(frame.moon_direction);
    let up = max(d.y, 0.0);
    let horizon = 1.0 - smoothstep(-0.04, 0.42, abs(d.y));
    let sun_h = sun_dir.y;
    let night = smoothstep(0.14, -0.18, sun_h);
    let twilight = smoothstep(-0.14, 0.06, sun_h) * (1.0 - smoothstep(0.06, 0.36, sun_h));
    let rain = clamp(frame.rain, 0.0, 1.0);
    let is_unbound = visual_style == 1u;
    let is_spooky = visual_style == 2u;

    // Nether & End dimensions keep clean atmospheric tint.
    if frame.dimension != 0 {
        let dim_tint = select(
            vec3<f32>(0.09, 0.06, 0.14),
            vec3<f32>(0.18, 0.06, 0.04),
            frame.dimension < 0
        );
        return vec4<f32>(mix(input.color.rgb, dim_tint + input.color.rgb * 0.55, 0.5), 1.0);
    }

    // Deep vibrant Rayleigh sky gradient palettes (sRGB / gamma api = 0.1).
    var day_zen = vec3<f32>(0.07, 0.28, 0.78);
    var day_mid = vec3<f32>(0.22, 0.54, 0.94);
    var day_hor = vec3<f32>(0.58, 0.80, 0.98);
    var twi_zen = vec3<f32>(0.14, 0.14, 0.40);
    var twi_hor = vec3<f32>(0.98, 0.44, 0.20);
    var nit_zen = vec3<f32>(0.020, 0.036, 0.095);
    var nit_hor = vec3<f32>(0.062, 0.102, 0.210);

    if is_unbound {
        day_zen = vec3<f32>(0.05, 0.22, 0.74);
        day_mid = vec3<f32>(0.18, 0.50, 0.95);
        day_hor = vec3<f32>(0.52, 0.76, 0.98);
        twi_zen = vec3<f32>(0.14, 0.12, 0.36);
        twi_hor = vec3<f32>(1.0, 0.38, 0.16);
        nit_zen = vec3<f32>(0.015, 0.032, 0.088);
    } else if is_spooky {
        day_zen = vec3<f32>(0.14, 0.17, 0.22);
        day_mid = vec3<f32>(0.22, 0.24, 0.29);
        day_hor = vec3<f32>(0.34, 0.30, 0.34);
        twi_zen = vec3<f32>(0.15, 0.07, 0.11);
        twi_hor = vec3<f32>(0.46, 0.14, 0.14);
        nit_zen = vec3<f32>(0.032, 0.014, 0.026);
        nit_hor = vec3<f32>(0.14, 0.052, 0.064);
    }

    let g_lo = smoothstep(0.0, 0.36, up);
    let g_hi = pow(max(smoothstep(0.20, 1.0, up), 0.0001), 0.78);
    let day_sky = mix(mix(day_hor, day_mid, g_lo), day_zen, g_hi);
    let twi_grad = pow(max(up, 0.0001), 0.52);
    let twi_sky = mix(twi_hor, twi_zen, twi_grad);
    let nit_sky = mix(nit_hor, nit_zen, twi_grad);
    var col = mix(day_sky, twi_sky, twilight);
    col = mix(col, nit_sky, night);
    col = mix(col, vec3<f32>(0.28, 0.34, 0.42) * mix(1.0, 0.22, night), rain * 0.74);

    // Tight crisp sun disc + controlled warm Mie halo (zero milky sky wash).
    let sun_dot = max(dot(d, sun_dir), 0.0);
    let sun_halo = pow(max(sun_dot, 0.0001), 24.0) * 0.34 + pow(max(sun_dot, 0.0001), 180.0) * 1.15;
    let sun_pow = sun_halo * (1.0 - night) * (1.0 - rain * 0.82);
    let sun_col = select(vec3<f32>(1.0, 0.88, 0.64), vec3<f32>(0.92, 0.36, 0.26), is_spooky);
    col = col + sun_col * (sun_pow + horizon * twilight * 0.22);

    // Crisp moon halo / Spooky blood-moon crimson glow.
    let moon_dot = max(dot(d, moon_dir), 0.0);
    if is_spooky && night > 0.05 {
        col = col + vec3<f32>(0.92, 0.14, 0.12) * pow(max(moon_dot, 0.0001), 18.0) * night * 0.68;
    } else if night > 0.05 {
        col = col + vec3<f32>(0.48, 0.66, 0.98) * pow(max(moon_dot, 0.0001), 30.0) * night * 0.26;
    }

    // Procedural starfield (sharp, twinkle-modulated, hidden behind horizon & rain).
    if night > 0.08 && d.y > 0.03 {
        let sp = floor(d.xz / max(d.y + 0.12, 0.12) * 58.0);
        let rnd = fn_hash21(sp);
        if rnd > 0.992 {
            let tw = 0.65 + 0.35 * sin(frame.time * 2.2 + rnd * 91.0);
            let star_c = mix(vec3<f32>(0.85, 0.92, 1.0), vec3<f32>(1.0, 0.88, 0.72), fract(rnd * 37.0));
            col = col + star_c * (tw * night * (1.0 - rain) * smoothstep(0.03, 0.25, d.y) * 1.15);
        }
    }

    // Night Aurora ribbons (strongest in Unbound, subtle in Reimagined, off in Spooky).
    if !is_spooky && night > 0.15 && d.y > 0.06 {
        let ap = d.xz / (d.y + 0.32);
        let wave = sin(ap.x * 1.9 + frame.time * 0.18 + sin(ap.y * 2.4 + frame.time * 0.09) * 1.2);
        let ribbon = smoothstep(0.25, 0.92, wave) * smoothstep(0.06, 0.26, d.y) * (1.0 - smoothstep(0.45, 0.9, d.y));
        let aurora_mix = 0.5 + 0.5 * sin(ap.x * 1.3 - frame.time * 0.12);
        let aurora_col = mix(vec3<f32>(0.16, 0.92, 0.64), vec3<f32>(0.34, 0.52, 1.0), aurora_mix);
        let strength = select(0.16, 0.38, is_unbound);
        col = col + aurora_col * (ribbon * night * (1.0 - rain) * strength);
    }

    // Self-shadowed procedural clouds with sunlit tops, cool undersides, and silver-lining rims.
    if d.y > 0.03 {
        let plane = d.xz / (d.y + 0.18);
        let drift = vec2<f32>(frame.time * 0.016, frame.time * 0.007);
        let uv = plane * 1.45 + drift;
        let sun_step = sun_dir.xz * 0.085;
        var dens = 0.0;
        var dens_sun = 0.0;
        if visual_style == 0u {
            // Reimagined: stylized crisp 2-layer blocky clouds.
            let cell = floor(uv * 3.1) / 3.1;
            let cell_s = floor((uv + sun_step) * 3.1) / 3.1;
            let base_d = smoothstep(0.47, 0.59, fn_noise2(cell * 1.65) * 0.72 + fn_noise2(cell * 3.1) * 0.28);
            let base_ds = smoothstep(0.47, 0.59, fn_noise2(cell_s * 1.65) * 0.72 + fn_noise2(cell_s * 3.1) * 0.28);
            let hi_cell = floor((uv * 1.9 + vec2<f32>(3.7, -2.1)) * 3.1) / 3.1;
            let hi_d = smoothstep(0.58, 0.68, fn_noise2(hi_cell * 2.1)) * 0.45;
            dens = clamp(base_d + hi_d * (1.0 - base_d), 0.0, 1.0);
            dens_sun = base_ds;
        } else if is_unbound {
            // Unbound: fluffy multi-octave FBM volumetric-style clouds.
            dens = smoothstep(0.41, 0.74, fn_fbm2(uv * 1.85));
            dens_sun = smoothstep(0.41, 0.74, fn_fbm2((uv + sun_step * 1.15) * 1.85));
        } else {
            // Spooky: moody rolling storm cloud deck.
            let suv = uv * 1.6 + vec2<f32>(frame.time * 0.01, 0.0);
            dens = smoothstep(0.30, 0.72, fn_fbm2(suv));
            dens_sun = smoothstep(0.30, 0.72, fn_fbm2(suv + sun_step));
        }
        let lit_raw = clamp(0.62 + (dens - dens_sun) * 1.35 + (1.0 - dens) * 0.28, 0.0, 1.0);
        let top_day = select(vec3<f32>(0.98, 0.97, 0.94), vec3<f32>(0.50, 0.52, 0.56), is_spooky);
        let bot_day = select(vec3<f32>(0.48, 0.58, 0.74), vec3<f32>(0.22, 0.24, 0.29), is_spooky);
        let top_twi = select(vec3<f32>(1.0, 0.80, 0.56), vec3<f32>(0.58, 0.22, 0.20), is_spooky);
        let bot_twi = select(vec3<f32>(0.86, 0.42, 0.34), vec3<f32>(0.28, 0.11, 0.13), is_spooky);
        let top_nit = select(vec3<f32>(0.22, 0.29, 0.44), vec3<f32>(0.25, 0.10, 0.12), is_spooky);
        let bot_nit = select(vec3<f32>(0.08, 0.11, 0.20), vec3<f32>(0.09, 0.04, 0.06), is_spooky);

        let top_c = mix(mix(top_day, top_twi, twilight), top_nit, night);
        let bot_c = mix(mix(bot_day, bot_twi, twilight), bot_nit, night);
        let silver = pow(max(sun_dot, 0.0001), 16.0) * (1.0 - dens * 0.55) * (1.0 - night) * select(0.28, 0.46, is_unbound);
        let cloud_col = mix(bot_c, top_c, lit_raw) + sun_col * silver;

        let edge = smoothstep(0.03, 0.24, d.y);
        let cloud_alpha = dens * edge * mix(0.76, 0.90, rain);
        col = mix(col, cloud_col, cloud_alpha);
    }

    // Subtle grounding below horizon matches fog transition smoothly.
    if d.y < 0.0 {
        let down_col = mix(day_hor, nit_hor, night) * 0.72;
        col = mix(col, down_col, smoothstep(0.0, -0.35, d.y));
    }

    return vec4<f32>(col, 1.0);
}
"#,
    );

    add(
        "material.wgsl",
        r#"override perf_tier: u32 = 0u;
override visual_style: u32 = 0u;

// Pixel-snapped shadow map lookup with hardware 2x2 PCF (0 cost in Fast tier).
fn fn_sample_shadow(pos: vec3<f32>, normal: vec3<f32>, ndotl: f32) -> f32 {
    if perf_tier == 0u || frame.has_shadow == 0u {
        return 1.0;
    }
    let world_abs = pos + frame.camera_position;
    let snapped_world = floor(world_abs * 16.0) * 0.0625 + 0.03125;
    let snapped_rel = snapped_world - frame.camera_position;
    let bias_n = normal * (0.045 + (1.0 - ndotl) * 0.035);
    let sp = shadow_position(snapped_rel + bias_n);
    if sp.x <= 0.004 || sp.x >= 0.996 || sp.y <= 0.004 || sp.y >= 0.996 || sp.z >= 0.999 {
        return 1.0;
    }
    let edge = smoothstep(0.0, 0.09, min(min(sp.x, 1.0 - sp.x), min(sp.y, 1.0 - sp.y)));
    let z_ref = sp.z - clamp(0.0011 + (1.0 - ndotl) * 0.0020, 0.0008, 0.0032);
    var lit = textureSampleCompareLevel(shadow_map, shadow_sampler, sp.xy, z_ref);
    if perf_tier >= 2u {
        let r = 1.25 / max(frame.shadow_resolution, 256.0);
        lit = lit * 0.36
            + textureSampleCompareLevel(shadow_map, shadow_sampler, sp.xy + vec2<f32>( r,  r), z_ref) * 0.16
            + textureSampleCompareLevel(shadow_map, shadow_sampler, sp.xy + vec2<f32>(-r,  r), z_ref) * 0.16
            + textureSampleCompareLevel(shadow_map, shadow_sampler, sp.xy + vec2<f32>( r, -r), z_ref) * 0.16
            + textureSampleCompareLevel(shadow_map, shadow_sampler, sp.xy + vec2<f32>(-r, -r), z_ref) * 0.16;
    }
    return mix(1.0, lit, edge * (1.0 - clamp(frame.rain, 0.0, 1.0) * 0.65));
}

fn fn_water_view_pos(screen_uv: vec2<f32>, d: f32) -> vec3<f32> {
    let clip = vec4<f32>(screen_uv.x * 2.0 - 1.0, 1.0 - screen_uv.y * 2.0, d, 1.0);
    let v = frame.projection_inverse * clip;
    return v.xyz / max(v.w, 0.0001);
}

fn fn_water_normal(world_xz: vec2<f32>, base_n: vec3<f32>, t: f32) -> vec3<f32> {
    let e = 0.09;
    let h0 = fn_wave_h(world_xz, t);
    let hx = fn_wave_h(world_xz + vec2<f32>(e, 0.0), t);
    let hz = fn_wave_h(world_xz + vec2<f32>(0.0, e), t);
    let dx = (hx - h0) * 5.2;
    let dz = (hz - h0) * 5.2;
    return normalize(vec3<f32>(base_n.x - dx, max(base_n.y, 0.25), base_n.z - dz));
}

fn material(input: MaterialInput) -> Surface {
    let base = input.albedo * input.tint;
    let world = input.position + frame.camera_position;
    let dist = length(input.position);
    let view_dir = normalize(-input.position);
    let sun_dir = normalize(frame.sun_direction);
    let moon_dir = normalize(frame.moon_direction);
    let rain = clamp(frame.rain, 0.0, 1.0);
    let night = smoothstep(0.16, -0.18, sun_dir.y);
    let twilight = smoothstep(-0.14, 0.06, sun_dir.y) * (1.0 - smoothstep(0.06, 0.36, sun_dir.y));
    let is_unbound = visual_style == 1u;
    let is_spooky = visual_style == 2u;

    let tags = input.tags;
    let is_ore = (tags & 4u) != 0u;
    let is_warm_em = (tags & 8u) != 0u;
    let is_soul_em = (tags & 16u) != 0u;
    let is_spooky_surf = (tags & 32u) != 0u;

    let light_dir = normalize(mix(sun_dir, moon_dir, night));
    let ndotl = max(dot(input.normal, light_dir), 0.0);

    // Real transparent refraction water (depth absorption + 3-octave waves + foam + Fresnel + glint).
    if input.fluid == 1u {
        let wn = fn_water_normal(world.xz, input.normal, frame.time);
        let ndotv = max(dot(wn, view_dir), 0.0);
        let fresnel = clamp(0.05 + 0.90 * pow(max(1.0 - ndotv, 0.0001), 4.0), 0.05, 0.94);

        let dsize = vec2<i32>(textureDimensions(opaque_depth));
        let csize = vec2<i32>(textureDimensions(opaque_color));
        var water_depth = 3.2;
        var refract_col = vec3<f32>(0.08, 0.34, 0.44);
        if dsize.x > 1 && dsize.y > 1 {
            let max_d = dsize - vec2<i32>(1, 1);
            let px = clamp(vec2<i32>(input.screen * vec2<f32>(dsize)), vec2<i32>(0, 0), max_d);
            let bg_d = textureLoad(opaque_depth, px, 0);
            if bg_d > 0.0001 {
                let bg_vp = fn_water_view_pos(input.screen, bg_d);
                let surf_clip = frame.projection * (frame.view * vec4<f32>(input.position, 1.0));
                let surf_ndc_z = surf_clip.z / max(surf_clip.w, 0.0001);
                let surf_vp = fn_water_view_pos(input.screen, surf_ndc_z);
                water_depth = max(length(bg_vp) - length(surf_vp), 0.0);
            }
            if csize.x > 1 && csize.y > 1 {
                let refr_off = wn.xz * clamp(water_depth * 0.012, 0.002, 0.022);
                let r_uv = clamp(input.screen + refr_off, vec2<f32>(0.002), vec2<f32>(0.998));
                let rpx = clamp(vec2<i32>(r_uv * vec2<f32>(csize)), vec2<i32>(0, 0), csize - vec2<i32>(1, 1));
                refract_col = textureLoad(opaque_color, rpx, 0).rgb;
            }
        }

        // Shallow turquoise -> deep ocean sapphire absorption.
        let shallow_c = select(vec3<f32>(0.16, 0.62, 0.68), vec3<f32>(0.12, 0.24, 0.28), is_spooky);
        let deep_c = select(vec3<f32>(0.03, 0.14, 0.34), vec3<f32>(0.02, 0.04, 0.08), is_spooky);
        let absorb = 1.0 - exp(-water_depth * vec3<f32>(0.36, 0.18, 0.12));
        let body_tint = mix(shallow_c, deep_c, clamp(water_depth * 0.12, 0.0, 1.0));
        let lit_factor = mix(0.26, 1.0, smoothstep(0.10, 0.85, input.light.y));
        var water_col = mix(refract_col * mix(vec3<f32>(1.0), body_tint * 1.65, 0.45), body_tint * lit_factor, clamp(absorb.r * 0.82, 0.18, 0.86));

        // Sky reflection (uses planar Water mirror only in Ultra when active).
        var refl_col = mix(
            mix(vec3<f32>(0.22, 0.52, 0.92), vec3<f32>(0.96, 0.46, 0.24), twilight),
            vec3<f32>(0.04, 0.08, 0.20),
            night
        );
        if is_spooky {
            refl_col = mix(vec3<f32>(0.24, 0.22, 0.26), vec3<f32>(0.16, 0.06, 0.08), night);
        }
        if frame.has_reflection == 1u && perf_tier >= 2u {
            let m_uv = clamp(input.screen + wn.xz * 0.025, vec2<f32>(0.004), vec2<f32>(0.996));
            let mirror = textureSampleLevel(reflection, reflection_sampler, m_uv, 0.0).rgb;
            refl_col = mix(refl_col, mirror, 0.72);
        }
        water_col = mix(water_col, refl_col * lit_factor, fresnel * 0.78);

        // Crisp sun / moon specular sparkle glint.
        let half_v = normalize(light_dir + view_dir);
        let spec_pow = select(96.0, 128.0, is_unbound);
        let spec_gain = select(1.45, 2.15, is_unbound) * (1.0 - rain * 0.75);
        let spec = pow(max(dot(wn, half_v), 0.0001), spec_pow) * spec_gain * smoothstep(0.35, 0.95, input.light.y);
        let glint_col = mix(mix(vec3<f32>(1.25, 1.12, 0.88), vec3<f32>(1.3, 0.72, 0.42), twilight), vec3<f32>(0.48, 0.64, 1.0), night);
        water_col = water_col + glint_col * spec;

        // Subtle animated shoreline foam where water meets land.
        let foam_mask = (1.0 - smoothstep(0.08, 0.72, water_depth))
            * smoothstep(0.35, 0.78, fn_noise2(world.xz * 4.5 + vec2<f32>(frame.time * 0.35, -frame.time * 0.25)));
        water_col = mix(water_col, vec3<f32>(0.88, 0.95, 0.98) * lit_factor, foam_mask * 0.42);

        let alpha = clamp(mix(0.46, 0.88, clamp(water_depth * 0.22 + fresnel * 0.35, 0.0, 1.0)), 0.42, 0.92);
        return Surface(vec4<f32>(water_col, alpha));
    }

    // Miniature-style skyLight occlusion gives rich natural tree/cave depth even shadowless.
    let sky_occ = smoothstep(0.28, 0.65, input.light.y);
    let shadow = fn_sample_shadow(input.position, input.normal, ndotl);

    // Natural balanced day/twilight/night directional & shadow palettes (total_light ~0.95-1.18 sunlit).
    var amb_day = vec3<f32>(0.26, 0.36, 0.56) * (0.68 + 0.22 * input.normal.y);
    var amb_twi = vec3<f32>(0.30, 0.24, 0.40) * (0.62 + 0.20 * input.normal.y);
    var amb_nit = vec3<f32>(0.10, 0.16, 0.30) * (0.60 + 0.20 * input.normal.y);
    var key_day = vec3<f32>(0.88, 0.80, 0.66);
    var key_twi = vec3<f32>(1.04, 0.54, 0.28);
    var key_nit = vec3<f32>(0.30, 0.44, 0.78);
    if is_spooky {
        amb_day = vec3<f32>(0.24, 0.26, 0.32) * (0.64 + 0.20 * input.normal.y);
        amb_twi = vec3<f32>(0.26, 0.16, 0.21);
        amb_nit = vec3<f32>(0.08, 0.11, 0.19);
        key_day = vec3<f32>(0.62, 0.60, 0.66);
        key_twi = vec3<f32>(0.82, 0.30, 0.26);
        key_nit = vec3<f32>(0.28, 0.36, 0.58);
    }

    let sky_amb = mix(mix(amb_day, amb_twi, twilight), amb_nit, night) * mix(0.28, 1.0, input.light.y);
    let key_col = mix(mix(key_day, key_twi, twilight), key_nit, night) * (1.0 - rain * 0.45);
    let diffuse = (0.30 + 0.70 * ndotl) * sky_occ * shadow;

    // 3D Colored Block Light (`[[lights]]`) + subtle cave torch flicker.
    let flicker = 0.94 + 0.06 * sin(frame.time * 6.5 + world.x * 2.1 + world.z * 1.7);
    let bl_sample = block_light_color(input.position);
    let bl_tint = mix(vec3<f32>(1.0, 0.72, 0.36), bl_sample.rgb * 1.25, bl_sample.a);
    let block_strength = pow(max(input.light.x, 0.0001), 1.45) * flicker;
    let dynamic_rgb = input.colored_light * 0.85;

    let cave_floor = vec3<f32>(0.055, 0.058, 0.072) * (0.45 + frame.brightness * 0.85);
    let total_light = max(sky_amb + key_col * diffuse + bl_tint * block_strength * 0.95 + dynamic_rgb, cave_floor);

    var color = base.rgb * mix(input.lightmap, total_light, 0.78);

    // Subtle foliage subsurface glow when facing sun.
    if (tags & 3u) != 0u {
        let sss = pow(max(dot(-view_dir, sun_dir), 0.0001), 3.0) * (1.0 - night) * sky_occ * 0.22;
        color = color + base.rgb * key_col * sss;
    }

    // Emissive glowing ores, warm torches/lava, and blue soul lights (feeds 0.25x bloom!).
    let em_boost = select(0.55, 0.92, is_unbound);
    if is_ore {
        let ore_chroma = max(base.rgb - vec3<f32>(fn_lum(base.rgb) * 0.65), vec3<f32>(0.0));
        color = color + ore_chroma * (1.65 * em_boost * (1.0 - input.light.y * 0.45));
    }
    if is_warm_em || input.fluid == 2u {
        color = color + base.rgb * vec3<f32>(1.35, 0.92, 0.56) * (0.72 * flicker + input.emission * 0.55);
    } else if is_soul_em {
        color = color + base.rgb * vec3<f32>(0.42, 1.18, 1.45) * (0.85 * flicker);
    } else if input.emission > 0.05 {
        color = color + base.rgb * input.emission * 0.65;
    }

    // Spooky mood: subtle glowing eyes on distant dark surfaces (>16 blocks).
    if is_spooky && is_spooky_surf && dist > 16.0 && input.light.y < 0.28 && input.light.x < 0.22 && abs(input.normal.y) < 0.35 {
        let cell_id = floor(world.xz * 0.33 + vec2<f32>(world.y * 0.2, 0.0));
        let rnd = fn_hash21(cell_id);
        if rnd > 0.978 {
            let local = fract(vec2<f32>(world.x + world.z, world.y));
            let blink = smoothstep(0.02, 0.09, abs(sin(frame.time * 0.45 + rnd * 23.0)));
            let eye_l = length(local - vec2<f32>(0.36, 0.58));
            let eye_r = length(local - vec2<f32>(0.64, 0.58));
            let eyes = (1.0 - smoothstep(0.028, 0.075, min(eye_l, eye_r))) * blink * smoothstep(16.0, 28.0, dist);
            let eye_col = mix(vec3<f32>(1.4, 0.22, 0.14), vec3<f32>(1.5, 0.92, 0.25), fract(rnd * 13.0));
            color = color + eye_col * eyes;
        }
    }

    return Surface(vec4<f32>(color, base.a));
}
"#,
    );

    add(
        "post/bloom.wgsl",
        r#"override bloom: bool = true;

fn fn_bright(c: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let l = fn_lum(c);
    let soft = smoothstep(0.95, 1.65, l);
    // Attenuate sky bloom heavily so only the sun disc glows (zero milky sky wash).
    let sky_mask = select(1.0, 0.12, depth_at(uv) <= 0.0001);
    return max(c, vec3<f32>(0.0)) * soft * sky_mask * 0.55;
}

// Quarter-resolution (0.25x = 1/16th pixel cost) bright-pass + 5-tap blur.
fn post(input: PostInput) -> vec4<f32> {
    if !bloom {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let texel = 2.0 / max(frame.resolution, vec2<f32>(1.0));
    let uv0 = input.uv;
    let uv1 = input.uv + vec2<f32>( texel.x,  texel.y);
    let uv2 = input.uv + vec2<f32>(-texel.x,  texel.y);
    let uv3 = input.uv + vec2<f32>( texel.x, -texel.y);
    let uv4 = input.uv + vec2<f32>(-texel.x, -texel.y);
    var sum = fn_bright(textureSampleLevel(previous, linear_sampler, uv0, 0.0).rgb, uv0) * 0.34;
    sum = sum + fn_bright(textureSampleLevel(previous, linear_sampler, uv1, 0.0).rgb, uv1) * 0.165;
    sum = sum + fn_bright(textureSampleLevel(previous, linear_sampler, uv2, 0.0).rgb, uv2) * 0.165;
    sum = sum + fn_bright(textureSampleLevel(previous, linear_sampler, uv3, 0.0).rgb, uv3) * 0.165;
    sum = sum + fn_bright(textureSampleLevel(previous, linear_sampler, uv4, 0.0).rgb, uv4) * 0.165;
    return vec4<f32>(sum, 1.0);
}
"#,
    );

    add(
        "post/final.wgsl",
        r#"override visual_style: u32 = 0u;
override bloom: bool = true;
override fog_density: f32 = 1.0;

fn post(input: PostInput) -> vec4<f32> {
    var col = max(input.color.rgb, vec3<f32>(0.0));

    // Add subtle quarter-resolution bloom glow (only sun, torches, lava, glowing ores, glint).
    if bloom {
        let glow = textureSampleLevel(bloom_tex, linear_sampler, input.uv, 0.0).rgb;
        let bloom_gain = select(select(0.22, 0.30, visual_style == 1u), 0.24, visual_style == 2u);
        col = col + glow * bloom_gain;
    }

    // Distance, altitude, and cave fog pushed back to preserve crisp terrain & rich horizon color.
    if input.depth > 0.0001 {
        let vp = view_position(input.uv, input.depth);
        let dist = length(vp);
        let rd = clamp(frame.render_distance, 48.0, 256.0);
        let sun_h = frame.sun_direction.y;
        let night = smoothstep(0.14, -0.18, sun_h);
        let twilight = smoothstep(-0.14, 0.06, sun_h) * (1.0 - smoothstep(0.06, 0.36, sun_h));
        let rain = clamp(frame.rain, 0.0, 1.0);
        let is_spooky = visual_style == 2u;

        let base_start = select(rd * 0.68, rd * 0.28, is_spooky);
        let fog_end = select(rd * 0.98, rd * 0.80, is_spooky);
        var d_fog = smoothstep(base_start / max(fog_density, 0.4), max(fog_end, base_start + 8.0), dist);

        // Subtle altitude mist near sea level (clear=0.04, rain=+0.16).
        let world_y = frame.camera_position.y + vp.y;
        let alt_mist = (1.0 - smoothstep(50.0, 92.0, world_y)) * smoothstep(30.0, 78.0, dist) * (0.04 + rain * 0.16);
        let cave_mask = 1.0 - smoothstep(0.12, 0.48, frame.eye_light_smooth.y);
        let cave_fog = smoothstep(14.0, 56.0, dist) * cave_mask * select(0.32, 0.58, is_spooky);
        let fog_amt = clamp(max(d_fog, max(alt_mist, cave_fog)), 0.0, 0.94);

        var fog_col = mix(
            mix(vec3<f32>(0.42, 0.68, 0.96), vec3<f32>(0.92, 0.48, 0.28), twilight),
            vec3<f32>(0.052, 0.088, 0.195),
            night
        );
        if is_spooky {
            fog_col = mix(vec3<f32>(0.22, 0.22, 0.26), vec3<f32>(0.10, 0.04, 0.06), night);
        }
        fog_col = mix(fog_col, vec3<f32>(0.025, 0.028, 0.038), cave_mask * 0.85);
        fog_col = mix(fog_col, frame.fog_color, select(0.14, 0.06, is_spooky));
        col = mix(col, fog_col, fog_amt);
    }

    // Smooth underwater / lava immersion grade.
    if frame.in_water > 0.01 {
        col = mix(col, col * vec3<f32>(0.32, 0.74, 0.94) + vec3<f32>(0.02, 0.07, 0.13), clamp(frame.in_water * 0.62, 0.0, 0.62));
    }
    if frame.in_lava > 0.01 {
        col = mix(col, vec3<f32>(0.95, 0.32, 0.06), clamp(frame.in_lava * 0.72, 0.0, 0.72));
    }

    // Proper gamma->linear ACES filmic tonemap->gamma (api = 0.1 operates in sRGB/gamma space!).
    let exp_gain = select(select(0.90, 0.94, visual_style == 1u), 0.86, visual_style == 2u);
    var lin = pow(max(col, vec3<f32>(0.0)), vec3<f32>(2.2)) * exp_gain;
    lin = fn_aces(lin);
    col = pow(max(lin, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));

    // Visual style saturation / mood finish in gamma space.
    let lum = fn_lum(col);
    if visual_style == 0u {
        col = mix(vec3<f32>(lum), col, 1.14);
    } else if visual_style == 1u {
        col = mix(vec3<f32>(lum), col, 1.22);
    } else {
        col = mix(vec3<f32>(lum), col, 0.70) * vec3<f32>(0.93, 0.94, 1.05);
        let vig = smoothstep(0.35, 0.95, length(input.uv - vec2<f32>(0.5)) * 1.45);
        col = col * (1.0 - vig * 0.36);
    }

    // Bitwise 4x4 Bayer dithering (zero 8-bit banding).
    let dither = fn_bayer4(vec2<i32>(input.pixel)) * (1.0 / 255.0);
    return vec4<f32>(clamp(col + vec3<f32>(dither), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#,
    );

    if clean_id != "freedom_native" {
        apply_shader_variant(&mut files, clean_id);
    }

    Pack::from_files(files).ok()
}

/// Returns the packaged `.hshader` ZIP archive bytes for one of the built-in Freedom shader packs.
pub fn build_builtin_hshader_bytes(id: &str) -> Option<Vec<u8>> {
    builtin_shader_pack(id)?.package().ok()
}

#[cfg(test)]
mod freedom_native_tests {
    use super::*;
    #[test]
    #[test]
    fn all_builtin_shader_variants_validate_cleanly() {
        for (id, _name, _desc, _dl) in BUILTIN_SHADERS {
            let pack = builtin_shader_pack(id).unwrap_or_else(|| panic!("missing builtin pack {id}"));
            let report = crate::check(&pack).unwrap_or_else(|e| panic!("{id} failed check: {e:?}"));
            assert_eq!(report.manifest.id, *id);
        }
    }

    fn freedom_native_builtin_pack_validates_cleanly() {
        let pack = builtin_shader_pack("freedom_native").expect("freedom_native builtin pack must exist");
        let report = crate::check(&pack).unwrap_or_else(|e| panic!("freedom_native failed check: {e:?}"));
        assert_eq!(report.manifest.id, "freedom_native");
        assert!(report.sky.is_some());
        assert!(report.shadow.is_some());
        assert!(report.reflection.is_some());
        assert_eq!(report.manifest.post.len(), 2);
        assert!(builtin_shader_pack("glow").is_none());
    }
}

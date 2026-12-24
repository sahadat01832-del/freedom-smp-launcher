//! Explicit classic shader downloads; native .hshader files keep the registry path.
use crate::browser::{self, Kind, Project, Source, SourceId, Version, installed};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    #[default]
    Horizon,
    Modrinth,
}
impl Origin {
    pub fn source(self) -> SourceId {
        match self {
            Self::Horizon => SourceId::Horizon,
            Self::Modrinth => SourceId::Modrinth,
        }
    }
}

fn version(versions: &[Version]) -> Option<&Version> {
    let usable = |v: &&Version| {
        v.blocked.is_none()
            && v.file()
                .is_some_and(|f| f.name.to_ascii_lowercase().ends_with(".zip"))
    };
    versions
        .iter()
        .filter(usable)
        .find(|v| v.game_versions.iter().any(|g| g == browser::GAME))
        .or_else(|| versions.iter().find(usable))
}

pub fn install(
    source: &dyn Source,
    project: &Project,
    home: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<usize, String> {
    if project.kind != Kind::Shader
        || project.source != SourceId::Modrinth
        || source.id() != project.source
    {
        return Err("Expected a Modrinth shader pack".into());
    }
    let versions = source.versions(project)?;
    let v = version(&versions).ok_or("No downloadable shader ZIP is available")?;
    if !v.required.is_empty() {
        return Err(
            "This shader requires additional projects which Freedom SMP cannot install automatically"
                .into(),
        );
    }
    let file = v.file().ok_or("Shader file is missing")?;
    if file.size > horizon_client::content_files::MAX_INPUT {
        return Err("Shader ZIP exceeds 256 MiB".into());
    }
    let name = browser::safe_name(&file.name).ok_or("Unsafe shader file name")?;
    let folder = home.join("shaderpacks");
    if fs::symlink_metadata(&folder).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Shader folder cannot be a symbolic link".into());
    }
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let relative = format!("shaderpacks/{name}");
    let target = home.join(&relative);
    let mut list = installed::Installed::load(home);
    let ours = |e: &installed::Entry| e.source == project.source && e.project == project.id;
    let old = list.entries.iter().find(|e| ours(e)).cloned();
    let replacing = target.exists();
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err("Cannot replace a folder or symbolic link".into());
        }
        if !list.entries.iter().any(|e| ours(e) && e.file == relative)
            || list.entries.iter().any(|e| !ours(e) && e.file == relative)
        {
            return Err("This shader file already exists. Remove it in Installed or rename it in Files first".into());
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let stage = home
        .join("mod-browser/downloads")
        .join(format!("shader-{stamp}"));
    let result = (|| {
        let path = source.fetch(file, &stage, &|f| progress(&project.title, f))?;
        let native = horizon_client::content_files::validate(
            &path,
            horizon_client::content_files::Kind::Shaders,
            name,
            || false,
        )
        .map_err(|e| e.to_string())?;
        if native {
            return Err("This ZIP is a native Freedom shader pack. Use Import file to install it as .hshader".into());
        }
        let (algo, hash) = file.checksum().ok_or("The source supplies no checksum")?;
        if replacing {
            fs::rename(&path, &target).map_err(|e| e.to_string())?;
        } else {
            // Do not replace a file created during the download by an importer/Files.
            // Android's app-data SELinux policy forbids hard links. Reserve the
            // destination exclusively instead; a failed copy removes only ours.
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .map_err(|e| e.to_string())?;
            let copied = (|| -> std::io::Result<()> {
                std::io::copy(&mut fs::File::open(&path)?, &mut output)?;
                output.sync_all()
            })();
            if let Err(error) = copied {
                drop(output);
                let _ = fs::remove_file(&target);
                return Err(error.to_string());
            }
        }
        list.entries.retain(|e| !ours(e));
        list.entries.push(installed::Entry {
            source: project.source,
            project: project.id.clone(),
            slug: project.slug.clone(),
            title: project.title.clone(),
            kind: Kind::Shader,
            version: v.id.clone(),
            number: v.number.clone(),
            file: relative,
            checksum: format!("{algo}:{hash}"),
            page: project.page.clone(),
            dependency: false,
            verdict: Some("Experimental shader compatibility".into()),
            skipped: vec![],
            namespaces: vec![],
        });
        list.save(home)?;
        if let Some(old) = old.filter(|e| e.file != format!("shaderpacks/{name}"))
            && let Some(previous) = old.file.strip_prefix("shaderpacks/")
            && browser::safe_name(previous).is_some()
            && !list.entries.iter().any(|e| e.file == old.file)
        {
            let path = folder.join(previous);
            if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
            {
                let _ = fs::remove_file(path);
            }
        }
        Ok(1)
    })();
    let _ = fs::remove_dir_all(stage);
    result
}


/// Curated 14 pre-installed Freedom SMP shaders (bundled in APK assets/shaderpacks/)
/// with clear tier badges (`OFF`, `LOW`, `MED`, `HIGH`, `ULTRA`).
const PREINSTALLED_SHADERS: [(&str, &str, &str, &str, &str, u64); 15] = [
    ("__off__", "OFF", "[OFF] Vanilla Standard (60+ FPS)", "Disable shaders for crisp vanilla visuals and maximum FPS.", "OFF", 250_000),
    ("freedom_lite_vivid", "LOW", "[LITE] Freedom Lite Vivid (4GB Fast)", "Ultra-Lite • Crisp vivid colors, warm torches & blue sky (55-60+ FPS, no shadows).", "MIT", 245_000),
    ("freedom_lite_warm", "LOW", "[LITE] Freedom Golden Lite (4GB Fast)", "Ultra-Lite • Warm sunrise/sunset tint & crisp water (55-60+ FPS, no shadows).", "MIT", 230_000),
    ("freedom_lite_foliage", "LOW", "[LITE] Freedom Breeze Lite (4GB/6GB)", "Ultra-Lite • Gentle waving leaves & bright daylight (no shadows).", "MIT", 220_000),
    ("crisp_contrast", "LOW", "[LOW] Crisp Contrast (Potato WGSL)", "Ultra-Low • Zero-overhead terrain contrast & lightmap.", "MIT", 190_000),
    ("waving_foliage", "LOW", "[LOW] Waving Foliage (WGSL)", "Low • Lively wind animation & warm sunlight.", "MIT", 175_000),
    ("golden_hour", "LOW", "[LOW] Golden Hour (WGSL)", "Low • Warm sunrise/sunset glow & gentle grade.", "MIT", 210_000),
    ("crystal_water", "MED", "[MED] Crystal Water (WGSL)", "Balanced • Clear turquoise water & coastal sky.", "MIT", 185_000),
    ("daybreak_medium", "MED", "[MED] Daybreak Balanced (WGSL)", "Balanced • Crisp directional lighting & waving leaves for Mali-G52.", "MIT", 240_000),
    ("cave_ember", "MED", "[MED] Cave Ember Glow (WGSL)", "Balanced • Colored 3D torch, lava & soul-fire lighting.", "MIT", 160_000),
    ("glow", "MED", "[MED] Softlight Glow (WGSL)", "Balanced • Soft luminance & enriched world saturation.", "MIT", 150_000),
    ("freedom_reflections", "HIGH", "[HIGH] Freedom Water & Shadows", "High • Planar water reflections & 1024px real-time shadows.", "MIT", 180_000),
    ("cinema_grade", "HIGH", "[HIGH] Cinema Grade & Bloom", "High • Two-stage bloom & filmic S-curve grading.", "MIT", 170_000),
    ("daybreak_ultra", "ULTRA", "[ULTRA] Daybreak Ultra (WGSL)", "Ultra • Full bloom, rich daylight & reflections.", "MIT", 230_000),
    ("vibrant_pbr", "ULTRA", "[ULTRA] Freedom Vibrant PBR", "Ultra • LabPBR surface contrast, ACES tonemap & sky.", "MIT", 195_000),
];

/// Returns all curated pre-installed Freedom SMP shaders (with tier badges & OFF option)
/// plus the built-in native shader packs matching `query_text`.
pub fn horizon_builtin_shader_projects(query_text: &str) -> Vec<Project> {
    let words: Vec<String> = query_text
        .split_whitespace()
        .map(|w| w.to_lowercase())
        .collect();
    let mut out: Vec<Project> = PREINSTALLED_SHADERS
        .into_iter()
        .filter(|(id, tier, title, summary, _, _)| {
            let hay = format!("{id} {tier} {title} {summary} freedom shader").to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .map(|(id, _tier, title, summary, license, downloads)| Project {
            source: SourceId::Horizon,
            id: id.to_owned(),
            slug: id.to_owned(),
            title: title.to_owned(),
            summary: summary.to_owned(),
            author: "Freedom SMP".into(),
            downloads,
            page: format!("https://github.com/sahadat01832-del/freedom-smp-config"),
            icon: None,
            license: license.into(),
            kind: Kind::Shader,
            game_versions: vec![browser::GAME.into()],
            loaders: vec!["freedom".into(), "hshader".into()],
        })
        .collect();

    for (id, title, summary, downloads) in horizon_shader_api::all_horizon_shader_packs() {
        if PREINSTALLED_SHADERS.iter().any(|(pid, _, _, _, _, _)| *pid == id) {
            continue;
        }
        let hay = format!("{id} {title} {summary} freedom shader").to_lowercase();
        if !words.iter().all(|w| hay.contains(w)) {
            continue;
        }
        out.push(Project {
            source: SourceId::Horizon,
            id: id.to_owned(),
            slug: id.to_owned(),
            title: format!("[MED] {}", title.replace("Horizon", "Freedom")),
            summary: summary.replace("Horizon", "Freedom"),
            author: "Freedom SMP".into(),
            downloads,
            page: format!("https://github.com/sahadat01832-del/freedom-smp-config"),
            icon: None,
            license: "MIT".into(),
            kind: Kind::Shader,
            game_versions: vec![browser::GAME.into()],
            loaders: vec!["freedom".into(), "hshader".into()],
        });
    }
    out
}

/// Installs a Horizon Native Shader Pack (`.hshader`) into `<home>/shaderpacks/<id>.hshader`,
/// validates it with `horizon_shader_api::check`, records it in `mod-browser/installed.json`,
/// and activates it in `<home>/options.txt`.
pub fn install_horizon_builtin_shader(
    project: &Project,
    home: &Path,
    progress: &dyn Fn(&str, f32),
) -> Result<usize, String> {
    if project.id == "__off__" {
        progress("Turning shaders OFF (Standard)...", 0.5);
        let options_path = home.join("options.txt");
        let mut settings = horizon_client::settings::Settings::load(&options_path);
        settings.horizon.shader_pack.clear();
        settings.save(&options_path);
        progress("Shaders turned OFF (Standard)", 1.0);
        return Ok(1);
    }
    let hshader_name = format!("{}.hshader", project.id);
    let preinstalled = home.join("shaderpacks").join(&hshader_name);
    if preinstalled.is_file() {
        progress(&format!("Activating {}...", project.title), 0.7);
        let options_path = home.join("options.txt");
        let mut settings = horizon_client::settings::Settings::load(&options_path);
        settings.horizon.shader_pack = hshader_name;
        settings.save(&options_path);
        progress(&format!("Activated {}", project.title), 1.0);
        return Ok(1);
    }
    progress(&format!("Building {} (.hshader)...", project.title), 0.25);
    let pack = horizon_shader_api::builtin_shader_pack(&project.id)
        .ok_or_else(|| format!("Unknown Freedom shader pack: {}", project.id))?;
    horizon_shader_api::check(&pack)
        .map_err(|errs| errs.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))?;
    let bytes = pack.package()?;
    let sha = horizon_shader_api::package::sha256_hex(&bytes);
    progress(&format!("Installing {} into shaderpacks/...", project.title), 0.75);

    let folder = home.join("shaderpacks");
    if fs::symlink_metadata(&folder).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Shader folder cannot be a symbolic link".into());
    }
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let file_name = format!("{}.hshader", project.id);
    let relative = format!("shaderpacks/{file_name}");
    let target = home.join(&relative);
    fs::write(&target, &bytes).map_err(|e| e.to_string())?;

    let mut list = installed::Installed::load(home);
    let ours = |e: &installed::Entry| e.source == SourceId::Horizon && e.project == project.id;
    list.entries.retain(|e| !ours(e));
    list.entries.push(installed::Entry {
        source: SourceId::Horizon,
        project: project.id.clone(),
        slug: project.slug.clone(),
        title: project.title.clone(),
        kind: Kind::Shader,
        version: "1.0.0".into(),
        number: "1.0.0".into(),
        file: relative,
        checksum: format!("SHA-256:{sha}"),
        page: project.page.clone(),
        dependency: false,
        verdict: Some("Verified Freedom Shader (.hshader)".into()),
        skipped: vec![],
        namespaces: vec![],
    });
    list.save(home)?;

    let options_path = home.join("options.txt");
    let mut settings = horizon_client::settings::Settings::load(&options_path);
    settings.horizon.shader_pack = file_name;
    settings.save(&options_path);

    progress(&format!("Installed & activated {}", project.title), 1.0);
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser::FileRef;
    use sha2::{Digest, Sha512};
    struct Fixture {
        bytes: Vec<u8>,
        versions: Vec<Version>,
    }
    impl Source for Fixture {
        fn id(&self) -> SourceId {
            SourceId::Modrinth
        }
        fn search(&self, _: &browser::Query) -> Result<Vec<Project>, String> {
            unreachable!()
        }
        fn project(&self, _: &str) -> Result<Project, String> {
            unreachable!()
        }
        fn versions(&self, _: &Project) -> Result<Vec<Version>, String> {
            Ok(self.versions.clone())
        }
        fn fetch(
            &self,
            file: &FileRef,
            folder: &Path,
            progress: &dyn Fn(f32),
        ) -> Result<std::path::PathBuf, String> {
            browser::download::save(file, self.bytes.as_slice(), folder, progress)
        }
    }
    fn fixture() -> (Fixture, Project) {
        use std::io::{Cursor, Write};
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(
            "shaders/final.fsh",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"// Original test fixture; not a shader implementation")
            .unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let file = FileRef {
            url: "https://cdn.modrinth.com/fixture.zip".into(),
            name: "fixture.zip".into(),
            size: bytes.len() as u64,
            sha512: Some(format!("{:x}", Sha512::digest(&bytes))),
            sha256: None,
            sha1: None,
            primary: true,
        };
        let v = Version {
            id: "fixture-v1".into(),
            number: "1".into(),
            published: "2026-10-29".into(),
            game_versions: vec![browser::GAME.into()],
            loaders: vec!["iris".into()],
            files: vec![file],
            required: vec![],
            blocked: None,
        };
        let p = Project {
            source: SourceId::Modrinth,
            id: "fixture".into(),
            slug: "fixture".into(),
            title: "Fixture shader".into(),
            summary: String::new(),
            author: String::new(),
            downloads: 0,
            page: "https://modrinth.com/shader/fixture".into(),
            icon: None,
            license: String::new(),
            kind: Kind::Shader,
            game_versions: v.game_versions.clone(),
            loaders: v.loaders.clone(),
        };
        (
            Fixture {
                bytes,
                versions: vec![v],
            },
            p,
        )
    }
    #[test]
    fn version_prefers_current_game_then_newest_zip_and_skips_blocked_files() {
        let (f, _) = fixture();
        let mut newest = f.versions[0].clone();
        newest.id = "newest".into();
        newest.game_versions = vec!["1.21".into()];
        let mut all = vec![newest, f.versions[0].clone()];
        assert_eq!(version(&all).unwrap().id, "fixture-v1");
        all[1].blocked = Some("withdrawn".into());
        assert_eq!(version(&all).unwrap().id, "newest");
        all[0].files[0].name = "not-a-pack.jar".into();
        assert!(version(&all).is_none());
        assert_eq!(
            serde_json::to_string(&Origin::Modrinth).unwrap(),
            "\"modrinth\""
        );
    }
    #[test]
    fn install_validates_checksum_archive_and_ownership_before_replacing() {
        let (mut source, project) = fixture();
        let home = std::env::temp_dir().join(format!(
            "horizon-shader-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(home.join("shaderpacks")).unwrap();
        let target = home.join("shaderpacks/fixture.zip");
        fs::write(&target, b"player file").unwrap();
        assert!(install(&source, &project, &home, &|_, _| {}).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"player file");
        fs::remove_file(&target).unwrap();
        assert_eq!(install(&source, &project, &home, &|_, _| {}).unwrap(), 1);
        let original = fs::read(&target).unwrap();
        assert_eq!(
            installed::Installed::load(&home).entries[0].kind,
            Kind::Shader
        );
        source.bytes = b"not a ZIP".to_vec();
        assert!(install(&source, &project, &home, &|_, _| {}).is_err());
        source.versions[0].files[0].size = source.bytes.len() as u64;
        source.versions[0].files[0].sha512 = Some(format!("{:x}", Sha512::digest(&source.bytes)));
        assert!(install(&source, &project, &home, &|_, _| {}).is_err());
        assert_eq!(fs::read(&target).unwrap(), original);
        assert_eq!(
            fs::read_dir(home.join("mod-browser/downloads"))
                .unwrap()
                .count(),
            0
        );
        fs::remove_dir_all(home).unwrap();
    }
}

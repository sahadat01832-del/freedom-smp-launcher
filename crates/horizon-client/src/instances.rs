//! Multi-instance manager shared by the PC and Android launchers.
//!
//! The manifest lives at `<root>/instances.json`. The default `Freedom SMP`
//! instance points at `<root>` itself so existing worlds, options, mods,
//! resource packs and shader packs are kept in place without migration.
//! Extra instances live at `<root>/instances/<id>/`, each with its own
//! `mods/`, `horizon-mods/`, `resourcepacks/`, `shaderpacks/` and `saves/`.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_ID: &str = "freedom-smp";
pub const DEFAULT_NAME: &str = "Freedom SMP";
const MANIFEST: &str = "instances.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Instance {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default = "default_mc")]
    pub mc_version: String,
    #[serde(default)]
    pub server: String,
}

fn default_mc() -> String {
    "26.3".to_owned()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Manifest {
    #[serde(default)]
    active: String,
    #[serde(default)]
    instances: Vec<Instance>,
}

pub fn default_entry() -> Instance {
    Instance {
        id: DEFAULT_ID.to_owned(),
        name: DEFAULT_NAME.to_owned(),
        icon: String::new(),
        mc_version: default_mc(),
        server: "Freedom SMP".to_owned(),
    }
}

fn manifest_path(root: &Path) -> PathBuf {
    root.join(MANIFEST)
}

fn read_manifest(root: &Path) -> Manifest {
    let mut m: Manifest = fs::read_to_string(manifest_path(root))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if m.instances.is_empty() {
        m.instances.push(default_entry());
    }
    if !m.instances.iter().any(|i| i.id == DEFAULT_ID) {
        m.instances.insert(0, default_entry());
    }
    if m.active.is_empty() || !m.instances.iter().any(|i| i.id == m.active) {
        m.active = DEFAULT_ID.to_owned();
    }
    m
}

fn write_manifest(root: &Path, m: &Manifest) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(m).map_err(|e| e.to_string())?;
    fs::write(manifest_path(root), json).map_err(|e| e.to_string())
}

/// Load the manifest, creating the default `Freedom SMP` entry on first run.
pub fn ensure(root: &Path) -> Vec<Instance> {
    let m = read_manifest(root);
    if !manifest_path(root).is_file() {
        let _ = write_manifest(root, &m);
    }
    m.instances
}

pub fn active_id(root: &Path) -> String {
    read_manifest(root).active
}

pub fn active_home(root: &Path) -> PathBuf {
    instance_home(root, &active_id(root))
}

pub fn instance_home(root: &Path, id: &str) -> PathBuf {
    if id == DEFAULT_ID {
        root.to_path_buf()
    } else {
        root.join("instances").join(id)
    }
}

pub fn find(root: &Path, id: &str) -> Option<Instance> {
    read_manifest(root).instances.into_iter().find(|i| i.id == id)
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if (c == ' ' || c == '-' || c == '_') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(32).collect()
}

fn unique_id(m: &Manifest, name: &str) -> Result<String, String> {
    let base = slug(name);
    if base.is_empty() {
        return Err("Enter an instance name".to_owned());
    }
    let base = if base == DEFAULT_ID {
        format!("{base}-2")
    } else {
        base
    };
    let mut id = base.clone();
    let mut n = 2;
    while m.instances.iter().any(|i| i.id == id) || m.instances.iter().any(|i| i.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    Ok(id)
}

fn init_dirs(dir: &Path) -> Result<(), String> {
    for sub in ["mods", "horizon-mods", "resourcepacks", "shaderpacks", "saves"] {
        fs::create_dir_all(dir.join(sub)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let rd = fs::read_dir(from).map_err(|e| e.to_string())?;
    for e in rd.flatten() {
        let src = e.path();
        let dst = to.join(e.file_name());
        let meta = match fs::symlink_metadata(&src) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_dir(&src, &dst)?;
        } else if meta.is_file() {
            fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Copy an instance's user data. Skips caches, downloaded installers and logs.
fn clone_contents(from: &Path, to: &Path) -> Result<(), String> {
    init_dirs(to)?;
    const SKIP: &[&str] = &[
        "instances",
        "mod-browser",
        "ports",
        "logs",
        "cache",
        "instances.json",
        ".local",
    ];
    let rd = fs::read_dir(from).map_err(|e| e.to_string())?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if SKIP.contains(&name.as_str()) {
            continue;
        }
        let src = e.path();
        let dst = to.join(&name);
        let meta = match fs::symlink_metadata(&src) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_dir(&src, &dst)?;
        } else if meta.is_file() {
            fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Create a new instance. With `clone_from`, copies that instance's data
/// (worlds, options, mods, packs, shaders) after the same safe checks.
pub fn create(root: &Path, name: &str, clone_from: Option<&str>) -> Result<Instance, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter an instance name".to_owned());
    }
    let mut m = read_manifest(root);
    let id = unique_id(&m, name)?;
    let dir = instance_home(root, &id);
    if let Some(src_id) = clone_from {
        let src = instance_home(root, src_id);
        if !src.is_dir() {
            return Err("Source instance folder is missing".to_owned());
        }
        clone_contents(&src, &dir)?;
    } else {
        init_dirs(&dir)?;
        // Copy the base config so the new instance starts with the same setup.
        let cfg = root.join("freedom-pc.json");
        if cfg.is_file() {
            let _ = fs::copy(&cfg, dir.join("freedom-pc.json"));
        }
    }
    let inst = Instance {
        id,
        name: name.to_owned(),
        icon: String::new(),
        mc_version: default_mc(),
        server: String::new(),
    };
    m.instances.push(inst.clone());
    write_manifest(root, &m)?;
    Ok(inst)
}

pub fn rename(root: &Path, id: &str, new_name: &str) -> Result<(), String> {
    let new_name = new_name.trim();
    if new_name.is_empty() {
        return Err("Enter an instance name".to_owned());
    }
    let mut m = read_manifest(root);
    let Some(entry) = m.instances.iter_mut().find(|i| i.id == id) else {
        return Err("Instance not found".to_owned());
    };
    entry.name = new_name.to_owned();
    write_manifest(root, &m)
}

pub fn switch(root: &Path, id: &str) -> Result<PathBuf, String> {
    let mut m = read_manifest(root);
    if !m.instances.iter().any(|i| i.id == id) {
        return Err("Instance not found".to_owned());
    }
    m.active = id.to_owned();
    write_manifest(root, &m)?;
    let dir = instance_home(root, id);
    init_dirs(&dir)?;
    Ok(dir)
}

/// Delete an instance and its folder. The default instance cannot be deleted.
pub fn delete(root: &Path, id: &str) -> Result<String, String> {
    if id == DEFAULT_ID {
        return Err("The default Freedom SMP instance cannot be deleted".to_owned());
    }
    let mut m = read_manifest(root);
    if !m.instances.iter().any(|i| i.id == id) {
        return Err("Instance not found".to_owned());
    }
    let dir = root.join("instances").join(id);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    m.instances.retain(|i| i.id != id);
    if m.active == id {
        m.active = DEFAULT_ID.to_owned();
    }
    write_manifest(root, &m)?;
    Ok(m.active)
}

pub fn unique_temp_root(tag: &str) -> PathBuf {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("horizon-instances-{tag}-{}-{n}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_keeps_existing_root_data() {
        let root = unique_temp_root("default");
        fs::create_dir_all(root.join("saves/world1")).unwrap();
        fs::write(root.join("options.txt"), "fov:0.0\n").unwrap();
        let list = ensure(&root);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, DEFAULT_NAME);
        assert_eq!(active_home(&root), root);
        assert!(root.join("saves/world1").is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_clone_rename_switch_delete() {
        let root = unique_temp_root("lifecycle");
        ensure(&root);
        fs::create_dir_all(root.join("saves/world1")).unwrap();
        fs::write(root.join("saves/world1/level.dat"), b"world").unwrap();
        fs::write(root.join("options.txt"), "fov:0.0\n").unwrap();

        let a = create(&root, "Sky Block", None).unwrap();
        assert_eq!(a.id, "sky-block");
        assert_eq!(instance_home(&root, &a.id), root.join("instances/sky-block"));
        assert!(root.join("instances/sky-block/saves").is_dir());

        switch(&root, &a.id).unwrap();
        assert_eq!(active_home(&root), root.join("instances/sky-block"));

        let b = create(&root, "Sky Block", Some(DEFAULT_ID)).unwrap();
        assert_eq!(b.id, "sky-block-2");
        assert_eq!(
            fs::read(root.join("instances/sky-block-2/saves/world1/level.dat")).unwrap(),
            b"world"
        );

        rename(&root, &b.id, "Cloned SMP").unwrap();
        assert_eq!(find(&root, &b.id).unwrap().name, "Cloned SMP");

        assert!(delete(&root, DEFAULT_ID).is_err());
        delete(&root, &a.id).unwrap();
        assert_eq!(active_id(&root), DEFAULT_ID);
        assert!(!root.join("instances/sky-block").exists());
        assert!(root.join("saves/world1/level.dat").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_empty_names() {
        let root = unique_temp_root("empty");
        ensure(&root);
        assert!(create(&root, "   ", None).is_err());
        let a = create(&root, "Test", None).unwrap();
        assert!(rename(&root, &a.id, " ").is_err());
        let _ = fs::remove_dir_all(&root);
    }
}

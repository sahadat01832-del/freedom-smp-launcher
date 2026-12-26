//! Frontend-independent appearance handoff, schema 1. Reloaded on launch and live via JNI.
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};
#[derive(Default)]
pub struct Appearance {
    pub skin: Option<(Vec<u8>, bool)>,
    pub cape: Option<Vec<u8>>,
    pub hide_cape: bool,
}
#[derive(Clone)]
pub struct RemoteSkin {
    pub rgba: Vec<u8>,
    pub slim: bool,
    pub revision: u64,
}
static CURRENT: RwLock<Option<Arc<Appearance>>> = RwLock::new(None);
static LOCAL_GEN: AtomicU64 = AtomicU64::new(0);
static REMOTE_GEN: AtomicU64 = AtomicU64::new(0);
static REMOTE_SKINS: RwLock<Option<HashMap<String, Arc<RemoteSkin>>>> = RwLock::new(None);
const MAX_REMOTE_SKINS: usize = 64;
pub fn current() -> Option<Arc<Appearance>> {
    CURRENT.read().ok()?.clone()
}
pub fn local_generation() -> u64 {
    LOCAL_GEN.load(Ordering::Acquire)
}
pub fn remote_generation() -> u64 {
    REMOTE_GEN.load(Ordering::Acquire)
}
pub fn remote_skin(username: &str) -> Option<Arc<RemoteSkin>> {
    let key = username.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    REMOTE_SKINS
        .read()
        .ok()?
        .as_ref()?
        .get(&key)
        .cloned()
}
pub fn set_remote_skin(username: &str, png_bytes: &[u8], slim: bool) -> Result<(), String> {
    let key = username.trim().to_ascii_lowercase();
    if key.is_empty() || key.len() > 32 {
        return Err("Invalid username".into());
    }
    if png_bytes.is_empty() || png_bytes.len() > 64 * 1024 {
        return Err("Remote skin exceeds 64 KiB".into());
    }
    let reader = png::Decoder::new(std::io::Cursor::new(png_bytes))
        .read_info()
        .map_err(|_| "Invalid remote skin PNG")?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w != 64 || (h != 32 && h != 64) {
        return Err("Remote skin must be 64x64 or 64x32".into());
    }
    let (dw, dh, rgba) = crate::hud::decode_bytes(png_bytes)
        .map_err(|_| "Could not decode remote skin PNG")?;
    let processed = super::process_legacy_skin(dw, dh, &rgba)
        .ok_or_else(|| "Failed to process remote skin")?;
    let mut guard = REMOTE_SKINS
        .write()
        .map_err(|_| "Remote skin state unavailable")?;
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() >= MAX_REMOTE_SKINS && !map.contains_key(&key) {
        if let Some(evict) = map.keys().next().cloned() {
            map.remove(&evict);
        }
    }
    let revision = REMOTE_GEN.fetch_add(1, Ordering::Release).wrapping_add(1);
    map.insert(
        key,
        Arc::new(RemoteSkin {
            rgba: processed,
            slim,
            revision,
        }),
    );
    Ok(())
}
pub fn clear_remote_skins() {
    if let Ok(mut guard) = REMOTE_SKINS.write() {
        *guard = None;
        REMOTE_GEN.fetch_add(1, Ordering::Release);
    }
}
pub fn configure(home: &Path) -> Result<(), String> {
    *CURRENT
        .write()
        .map_err(|_| "Appearance state unavailable")? = None;
    LOCAL_GEN.fetch_add(1, Ordering::Release);
    use std::io::Read;
    let bytes = match std::fs::File::open(home.join("horizon-appearance.json")).and_then(|f| {
        let mut bytes = Vec::new();
        f.take(65537).read_to_end(&mut bytes)?;
        Ok(bytes)
    }) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Check Freedom SMP launcher's offline skin drop-in inside game home
            // or `FREEDOM_FILES_DIR` when `horizon-appearance.json` isn't present.
            let mut roots = vec![home.to_path_buf()];
            if let Some(dir) = std::env::var_os("FREEDOM_FILES_DIR") {
                roots.push(std::path::PathBuf::from(dir));
            }
            for root in roots {
                let fallback_png = root.join("horizon_skin").join("active_skin.png");
                if fallback_png.is_file()
                    && let Ok(data) = std::fs::read(&fallback_png)
                    && data.len() <= 1024 * 1024
                    && let Ok((w, h, rgba)) = crate::hud::decode_bytes(&data)
                    && w == 64
                    && (h == 32 || h == 64)
                    && let Some(processed) = super::process_legacy_skin(w, h, &rgba)
                {
                    let slim = std::fs::read_to_string(
                        root.join("horizon_skin").join("active_skin_model.txt"),
                    )
                    .is_ok_and(|s| s.trim().eq_ignore_ascii_case("slim"));
                    *CURRENT
                        .write()
                        .map_err(|_| "Appearance state unavailable")? = Some(Arc::new(Appearance {
                        skin: Some((processed, slim)),
                        cape: None,
                        hide_cape: false,
                    }));
                    LOCAL_GEN.fetch_add(1, Ordering::Release);
                    return Ok(());
                }
            }
            return Ok(());
        }
        Err(_) => return Err("Could not read the appearance handoff".into()),
    };
    if bytes.len() > 65536 {
        return Err("Appearance handoff is too large".into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid appearance JSON")?;
    if value["schema"] != 1 {
        return Err("Unsupported appearance schema".into());
    }
    let read = |key: &str| -> Result<Option<(u32, u32, Vec<u8>)>, String> {
        let Some(path) = value[key].as_str() else {
            return Ok(None);
        };
        let path = Path::new(path);
        if !path.is_absolute() {
            return Err("Appearance PNG paths must be absolute".into());
        }
        use std::io::Read;
        let mut data = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(1024 * 1024 + 1).read_to_end(&mut data))
            .map_err(|_| "Could not read appearance PNG")?;
        if data.len() > 1024 * 1024 {
            return Err("Appearance PNG exceeds 1 MiB".into());
        }
        let reader = png::Decoder::new(std::io::Cursor::new(&data))
            .read_info()
            .map_err(|_| "Invalid appearance PNG")?;
        let (w, h) = (reader.info().width, reader.info().height);
        let valid = if key == "skin" {
            w == 64 && (h == 32 || h == 64)
        } else {
            (w == 64 && h == 32) || (w == 22 && h == 17)
        };
        if !valid {
            return Err("Invalid appearance PNG dimensions".into());
        }
        crate::hud::decode_bytes(&data)
            .map(Some)
            .map_err(|_| "Could not decode appearance PNG".into())
    };
    let skin = read("skin")?
        .and_then(|(w, h, rgba)| super::process_legacy_skin(w, h, &rgba))
        .map(|rgba| (rgba, value["slim"].as_bool().unwrap_or(false)));
    let cape = read("cape")?.and_then(|(w, h, rgba)| super::process_cape(w, h, &rgba));
    *CURRENT
        .write()
        .map_err(|_| "Appearance state unavailable")? = Some(Arc::new(Appearance {
        skin,
        cape,
        hide_cape: value["hide_cape"].as_bool().unwrap_or(false),
    }));
    LOCAL_GEN.fetch_add(1, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handoff_loads_pixels_and_clears_state_between_games_and_on_errors() {
        let root = std::env::temp_dir().join(format!(
            "horizon-appearance-contract-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let image = root.join("skin.png");
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 64, 64);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&vec![127; 64 * 64 * 4])
                .unwrap();
        }
        std::fs::write(&image, bytes).unwrap();
        let handoff = root.join("horizon-appearance.json");
        std::fs::write(
            &handoff,
            serde_json::json!({"schema":1,"skin":image,"slim":true,"hide_cape":true}).to_string(),
        )
        .unwrap();
        configure(&root).unwrap();
        let appearance = current().unwrap();
        assert_eq!(appearance.skin.as_ref().unwrap().0.len(), 64 * 64 * 4);
        assert!(appearance.skin.as_ref().unwrap().1 && appearance.hide_cape);
        std::fs::remove_file(&handoff).unwrap();
        configure(&root).unwrap();
        assert!(current().is_none());
        for bad in [
            serde_json::json!({"schema":2}),
            serde_json::json!({"schema":1,"skin":"relative.png"}),
        ] {
            std::fs::write(&handoff, bad.to_string()).unwrap();
            assert!(configure(&root).is_err());
            assert!(current().is_none());
        }
        std::fs::write(&handoff, vec![b' '; 65537]).unwrap();
        assert!(configure(&root).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remote_skins_validate_cache_and_bump_generation() {
        clear_remote_skins();
        let g0 = remote_generation();
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 64, 64);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&vec![200; 64 * 64 * 4])
                .unwrap();
        }
        assert!(set_remote_skin("Steve", &bytes, true).is_ok());
        assert!(remote_generation() > g0);
        let sk = remote_skin("steve").expect("case-insensitive lookup");
        assert!(sk.slim);
        assert_eq!(sk.rgba.len(), 64 * 64 * 4);
        assert!(set_remote_skin("Alex", b"not-a-png", false).is_err());
        clear_remote_skins();
        assert!(remote_skin("steve").is_none());
    }
}

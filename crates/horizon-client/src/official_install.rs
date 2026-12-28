//! Native resource installation from Mojang HTTPS endpoints. No Java or LAN server.
use crate::Result;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
};

#[path = "official_install_cache.rs"]
mod cache_input;

const CATALOG: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const LOCK: &str = include_str!("../../../research-lock.json");
static INSTALLATION: Mutex<()> = Mutex::new(());
static DOWNLOAD_CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
/// Bounded parallel worker pool size (keep-alive pooled HTTP connections).
pub const PARALLEL_DOWNLOAD_WORKERS: usize = 6;
/// On-demand background auto-fetch toggle (default ON).
static AUTO_DOWNLOAD_MISSING_ASSETS: AtomicBool = AtomicBool::new(true);

pub fn set_auto_download_missing_assets(enabled: bool) {
    AUTO_DOWNLOAD_MISSING_ASSETS.store(enabled, Ordering::Relaxed);
}

pub fn auto_download_missing_assets() -> bool {
    AUTO_DOWNLOAD_MISSING_ASSETS.load(Ordering::Relaxed)
}

/// Returns true for assets included in the fast Lite First-Time Install (< 90 MB).
/// Skips all background music (`minecraft/sounds/music/*`), music discs
/// (`minecraft/sounds/records/*`), and 130+ unused language JSONs (keeping `bn_bd.json`,
/// `en_us.json`, and `deprecated.json`; `en_us` is also bundled in `client.jar`).
pub fn is_lite_essential_asset(name: &str) -> bool {
    if name.starts_with("minecraft/sounds/music/")
        || name.starts_with("minecraft/sounds/records/")
    {
        return false;
    }
    if name.starts_with("minecraft/lang/") {
        return name == "minecraft/lang/bn_bd.json"
            || name == "minecraft/lang/en_us.json"
            || name == "minecraft/lang/deprecated.json";
    }
    true
}

/// Returns true for optional background music & music disc assets (~280 MB).
pub fn is_music_pack_asset(name: &str) -> bool {
    name.starts_with("minecraft/sounds/music/") || name.starts_with("minecraft/sounds/records/")
}

/// Android supplies Context.getCacheDir(), keeping temporary downloads out of files/.
pub fn configure_download_cache_dir(directory: PathBuf) {
    let _ = DOWNLOAD_CACHE_DIR.set(directory.join("minecraft-downloads"));
}

fn download_cache(home: &Path) -> PathBuf {
    DOWNLOAD_CACHE_DIR
        .get()
        .cloned()
        .unwrap_or_else(|| home.join(".local/downloads"))
        .join(horizon_core::VANILLA_VERSION)
}

/// Earlier Android packages installed textures only. An audio-capable APK must
/// upgrade those resources before entering the game, not silently stay mute.
pub fn ready(home: &Path) -> bool {
    let root = home
        .join(".local/horizon-client")
        .join(horizon_core::VANILLA_VERSION);
    crate::resource_install::ready(home)
        && root.join("android-downloads-v2.json").is_file()
        && (!cfg!(feature = "audio") || root.join("audio-complete.json").is_file())
}

/// Discard redundant installer inputs only after the prepared installation is complete.
/// An interrupted download/preparation keeps its cache for the next attempt.
pub fn cleanup_download_cache(home: &Path) -> Result<()> {
    if !ready(home) {
        return Ok(());
    }
    let root = fs::canonicalize(home)?;
    let cache = root
        .join(".local/downloads")
        .join(horizon_core::VANILLA_VERSION);
    let metadata = match fs::symlink_metadata(&cache) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    // Verify the final absolute target before recursive removal. Reject aliases
    // of this path, including a redirected .local/downloads ancestor.
    if !metadata.is_dir() || metadata.file_type().is_symlink() || fs::canonicalize(&cache)? != cache
    {
        return Err("Refusing redirected installer cache path".into());
    }
    retry_remove_dir_all(&cache)?;
    Ok(())
}

fn cleanup_system_download_cache() -> Result<()> {
    let Some(directory) = DOWNLOAD_CACHE_DIR.get() else {
        return Ok(());
    };
    if !directory.exists() {
        return Ok(());
    }
    let root = fs::canonicalize(directory)?;
    let cache = root.join(horizon_core::VANILLA_VERSION);
    let metadata = match fs::symlink_metadata(&cache) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() || fs::canonicalize(&cache)? != cache
    {
        return Err("Refusing redirected system installer cache".into());
    }
    retry_remove_dir_all(&cache)?;
    Ok(())
}

/// Clean both old files/ downloads and the system cache when resources are complete.
pub fn cleanup_completed_downloads(home: &Path) -> Result<()> {
    let _guard = INSTALLATION.lock().unwrap_or_else(|e| e.into_inner());
    cleanup_completed_downloads_inner(home)
}
fn cleanup_completed_downloads_inner(home: &Path) -> Result<()> {
    if !ready(home) {
        return Ok(());
    }
    cleanup_download_cache(home)?;
    cleanup_system_download_cache()
}

fn official_url(text: &str) -> Result<()> {
    let url = url::Url::parse(text)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some_and(|p| p != 443)
        || !matches!(
            url.host_str(),
            Some(
                "piston-meta.mojang.com"
                    | "piston-data.mojang.com"
                    | "resources.download.minecraft.net"
                    | "launcher.mojang.com"
                    | "launchermeta.mojang.com"
            )
        )
    {
        return Err("Download URL is not an official Mojang HTTPS endpoint".into());
    }
    Ok(())
}

fn agent() -> ureq::Agent {
    // Thousands of sound objects share a host; retain pooled TLS connections.
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| {
            ureq::AgentBuilder::new()
                .redirects(0)
                .timeout_connect(std::time::Duration::from_secs(30))
                .timeout_read(std::time::Duration::from_secs(120))
                .build()
        })
        .clone()
}

// Metadata requests need the same transient-network recovery as asset files.
// Retry on the installer worker, retaining completed files for the next attempt.
fn metadata_bytes(url: &str) -> Result<Vec<u8>> {
    official_url(url)?;
    for attempt in 0..3 {
        let result = (|| -> Result<Vec<u8>> {
            let mut bytes = Vec::new();
            agent()
                .get(url)
                .call()?
                .into_reader()
                .take(16 * 1024 * 1024)
                .read_to_end(&mut bytes)?;
            Ok(bytes)
        })();
        if result.is_ok() || attempt == 2 {
            return result;
        }
        std::thread::sleep(std::time::Duration::from_millis(500 * (attempt + 1)));
    }
    Err("Mojang metadata download failed after retries".into())
}
fn json(url: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&metadata_bytes(url)?)?)
}

fn hash(mut file: impl Read) -> Result<String> {
    let mut digest = Sha1::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if let Some(slice) = buffer.get(..n) {
            digest.update(slice);
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

struct Download {
    url: String,
    sha1: String,
    size: u64,
    path: PathBuf,
}

impl Download {
    fn from(value: &Value, path: PathBuf) -> Result<Self> {
        let file = Self {
            url: value["url"].as_str().ok_or("Missing download URL")?.into(),
            sha1: value["sha1"]
                .as_str()
                .ok_or("Missing download hash")?
                .into(),
            size: value["size"].as_u64().ok_or("Missing download size")?,
            path,
        };
        official_url(&file.url)?;
        if file.sha1.len() != 40
            || !file.sha1.bytes().all(|c| c.is_ascii_hexdigit())
            || file.size > 1024 * 1024 * 1024
        {
            return Err("Invalid Mojang download metadata".into());
        }
        Ok(file)
    }
    fn get(&self) -> Result<()> {
        // Keep the opened inode while checking it: Android may unlink cache
        // entries between metadata, checksum validation and preparation.
        match fs::File::open(&self.path) {
            Ok(file) if file.metadata()?.len() == self.size && hash(&file)? == self.sha1 => {
                return Ok(());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "Could not read cached Minecraft file {}: {error}",
                    self.path.display()
                )
                .into());
            }
        }
        let partial = PathBuf::from(format!("{}.part", self.path.display()));
        let allow_range_resume = self.size >= 1_048_576;
        for attempt in 0..3 {
            let result = (|| -> Result<()> {
                // Recreate parent on every retry, not only before the first attempt.
                fs::create_dir_all(self.path.parent().ok_or("Missing download directory")?)?;
                let existing = if allow_range_resume {
                    fs::metadata(&partial).map(|m| m.len()).unwrap_or(0)
                } else {
                    0
                };
                let (mut output, expected_remaining, response) =
                    if allow_range_resume && existing > 0 && existing < self.size {
                        let resp = agent()
                            .get(&self.url)
                            .set("Range", &format!("bytes={existing}-"))
                            .call()?;
                        if resp.status() == 206 {
                            let f = fs::OpenOptions::new().append(true).open(&partial)?;
                            (f, self.size - existing, resp)
                        } else {
                            (fs::File::create(&partial)?, self.size, resp)
                        }
                    } else {
                        let resp = agent().get(&self.url).call()?;
                        (fs::File::create(&partial)?, self.size, resp)
                    };
                let mut input = response.into_reader().take(expected_remaining + 1);
                let _copied = std::io::copy(&mut input, &mut output)?;
                output.flush()?;
                drop(output);
                let final_len = fs::metadata(&partial)?.len();
                if final_len != self.size || hash(fs::File::open(&partial)?)? != self.sha1 {
                    let _ = fs::remove_file(&partial);
                    return Err("Mojang file checksum or size mismatch".into());
                }
                retry_rename(&partial, &self.path)?;
                Ok(())
            })();
            if result.is_ok() {
                return result;
            }
            // Keep partial only for large resumable downloads that haven't hit a checksum mismatch.
            if !allow_range_resume {
                let _ = fs::remove_file(&partial);
            }
            if attempt == 2 {
                return result.map_err(|error| {
                    format!(
                        "Could not download Minecraft file {}: {error}",
                        self.path.display()
                    )
                    .into()
                });
            }
            std::thread::sleep(std::time::Duration::from_millis(500 * (attempt + 1)));
        }
        Err("Mojang file download failed after retries".into())
    }

    fn open(&self) -> Result<fs::File> {
        cache_input::open(&self.path, || self.get())
    }
}

fn relative(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
        || name.contains('\\')
    {
        return Err("Unsafe asset path".into());
    }
    Ok(path)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InstallStage {
    #[default]
    Metadata,
    Download,
    Extract,
    WorldData,
    Controls,
    Finalize,
}
impl InstallStage {
    pub const ALL: [Self; 6] = [
        Self::Metadata,
        Self::Download,
        Self::Extract,
        Self::WorldData,
        Self::Controls,
        Self::Finalize,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Metadata => "Checking Minecraft version",
            Self::Download => "Downloading Essential Assets",
            Self::Extract => "Unpacking verified files",
            Self::WorldData => "Preparing worlds and registries",
            Self::Controls => "Downloading touch controls",
            Self::Finalize => "Finishing installation",
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct InstallProgress {
    pub stage: InstallStage,
    pub done: u64,
    pub total: u64,
}

pub fn install(home: &Path, progress: impl Fn(u64, u64) + Sync) -> Result<()> {
    install_with_progress(home, |p| {
        if p.stage == InstallStage::Download {
            progress(p.done, p.total)
        }
    })
}
/// Metadata may be reissued, but the engine's game version and JARs must match.
fn validate_manifest(bytes: &[u8], checksum: &str, version: &str, pins: &Value) -> Result<Value> {
    if format!("{:x}", Sha1::digest(bytes)) != checksum {
        return Err("Version metadata checksum mismatch".into());
    }
    let manifest: Value = serde_json::from_slice(bytes)?;
    if manifest["id"].as_str() != Some(version)
        || ["client", "server"].iter().any(|side| {
            let pinned = pins[format!("{side}_sha1")].as_str();
            pinned.is_none() || manifest["downloads"][side]["sha1"].as_str() != pinned
        })
    {
        return Err("Minecraft game files differ from this engine's pinned version".into());
    }
    Ok(manifest)
}

fn is_transient_win_fs_err(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32),
        // ERROR_LOCK_VIOLATION (33), ERROR_DIR_NOT_EMPTY (145)
        if matches!(e.raw_os_error(), Some(5 | 32 | 33 | 145)) {
            return true;
        }
    }
    false
}

fn retry_rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for attempt in 0..36 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if is_transient_win_fs_err(&e) && attempt < 35 => {
                last = Some(e);
                let delay_ms = if attempt < 12 { 250 } else { 500 };
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap())
}

fn retry_remove_dir_all(path: &Path) -> std::io::Result<()> {
    let mut last = None;
    for attempt in 0..20 {
        if !path.exists() {
            return Ok(());
        }
        match fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(e) if is_transient_win_fs_err(&e) && attempt < 19 => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap())
}

#[cfg(windows)]
fn copy_or_link_tree_excluding_markers(
    src_root: &Path,
    dst_root: &Path,
    created_dirs: &mut HashSet<PathBuf>,
) -> std::io::Result<()> {
    fs::create_dir_all(dst_root)?;
    let mut stack = vec![(src_root.to_path_buf(), dst_root.to_path_buf())];
    while let Some((src_dir, dst_dir)) = stack.pop() {
        if created_dirs.insert(dst_dir.clone()) {
            fs::create_dir_all(&dst_dir)?;
        }
        for entry in fs::read_dir(&src_dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let name = entry.file_name();
            let src_path = entry.path();
            let dst_path = dst_dir.join(&name);
            if file_type.is_dir() {
                stack.push((src_path, dst_path));
            } else if file_type.is_file() {
                if src_dir == src_root
                    && matches!(
                        name.to_str(),
                        Some("android-downloads-v2.json" | "audio-complete.json")
                    )
                {
                    continue;
                }
                if dst_path.exists() {
                    let _ = fs::remove_file(&dst_path);
                }
                if fs::hard_link(&src_path, &dst_path).is_err() {
                    fs::copy(&src_path, &dst_path)?;
                }
            }
        }
    }
    Ok(())
}

pub fn install_with_progress(home: &Path, progress: impl Fn(InstallProgress) + Sync) -> Result<()> {
    let _guard = INSTALLATION.lock().unwrap_or_else(|e| e.into_inner());
    let report = |stage, done, total| progress(InstallProgress { stage, done, total });
    report(InstallStage::Metadata, 0, 0);
    let version = horizon_core::VANILLA_VERSION;
    let cache = download_cache(home);
    let legacy = home.join(".local/downloads").join(version);
    if cache != legacy && legacy.is_dir() && !cache.exists() {
        let root = fs::canonicalize(home)?;
        if fs::canonicalize(&legacy)? != root.join(".local/downloads").join(version) {
            return Err("Refusing redirected legacy installer cache".into());
        }
        fs::create_dir_all(cache.parent().ok_or("Missing cache parent")?)?;
        fs::rename(&legacy, &cache)?;
    }
    fs::create_dir_all(&cache)?;
    let pins: Value = serde_json::from_str(LOCK)?;
    let pins = &pins["minecraft"];
    let catalog = json(CATALOG)?;
    let entry = catalog["versions"]
        .as_array()
        .and_then(|vs| vs.iter().find(|v| v["id"] == version))
        .ok_or("Pinned Minecraft version is not listed by Mojang")?;
    let checksum = entry["sha1"]
        .as_str()
        .ok_or("Missing version metadata hash")?;
    // Mojang may reissue metadata while Minecraft 26.3's game jars are unchanged.
    // The downloaded JSON is still verified against the catalogue's SHA-1,
    // and the actual client/server jar hashes remain engine-pinned.
    let manifest_url = entry["url"]
        .as_str()
        .ok_or("Missing version metadata URL")?;
    official_url(manifest_url)?;
    let bytes = metadata_bytes(manifest_url)?;
    let manifest = validate_manifest(&bytes, checksum, version, pins)?;
    let index = Download::from(&manifest["assetIndex"], cache.join("asset-index.json"))?;
    index.get()?;
    let index: Value = serde_json::from_reader(index.open()?)?;
    let objects = index["objects"]
        .as_object()
        .ok_or("Missing asset objects")?;
    let client = Download::from(&manifest["downloads"]["client"], cache.join("client.jar"))?;
    let mut files = vec![client];
    let mut assets = Vec::new();
    let mut seen = HashSet::new();
    for (name, object) in objects {
        if !cfg!(feature = "audio")
            && (name.starts_with("minecraft/sounds/") || name == "minecraft/sounds.json")
        {
            continue;
        }
        if !is_lite_essential_asset(name) {
            continue;
        }
        relative(name)?;
        let checksum = object["hash"].as_str().ok_or("Missing asset hash")?;
        if checksum.len() != 40 || !checksum.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("Invalid asset hash".into());
        }
        let path = cache.join("objects").join(checksum);
        assets.push((name, path.clone()));
        if seen.insert(checksum) {
            let prefix = checksum.get(..2).ok_or("Invalid asset hash")?;
            files.push(Download::from(&serde_json::json!({"url":format!("https://resources.download.minecraft.net/{prefix}/{checksum}"), "sha1":checksum, "size":object["size"]}), path)?);
        }
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    log::info!(
        "Minecraft {version}: downloading {} files directly from Mojang ({} MiB)",
        files.len(),
        total / 1048576
    );
    report(InstallStage::Download, 0, total);
    let next = AtomicUsize::new(0);
    let done = AtomicU64::new(0);
    let error = Mutex::new(None);
    std::thread::scope(|scope| {
        let mut spawned = 0usize;
        for _ in 0..PARALLEL_DOWNLOAD_WORKERS {
            let res = std::thread::Builder::new()
                .name("freedom-dl-worker".into())
                .spawn_scoped(scope, || {
                    loop {
                        if error.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                            break;
                        }
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(file) = files.get(i) else { break };
                        if let Err(e) = file.get() {
                            *error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                            break;
                        }
                        report(
                            InstallStage::Download,
                            done.fetch_add(file.size, Ordering::Relaxed) + file.size,
                            total,
                        );
                    }
                });
            if res.is_ok() {
                spawned += 1;
            } else {
                log::warn!("Could not spawn download worker thread; continuing with {spawned} workers");
            }
        }
        if spawned == 0 {
            loop {
                if error.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    break;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(file) = files.get(i) else { break };
                if let Err(e) = file.get() {
                    *error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                    break;
                }
                report(
                    InstallStage::Download,
                    done.fetch_add(file.size, Ordering::Relaxed) + file.size,
                    total,
                );
            }
        }
    });
    if let Some(err) = error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err.into());
    }
    let versions = home.join(".local/horizon-client");
    fs::create_dir_all(&versions)?;
    let mut stage = versions.join("official.partial");
    if stage.exists() {
        if let Err(err) = retry_remove_dir_all(&stage) {
            if cfg!(windows) && is_transient_win_fs_err(&err) {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                stage = versions.join(format!("official.partial.{stamp}"));
                if stage.exists() {
                    let _ = retry_remove_dir_all(&stage);
                }
            } else {
                return Err(err.into());
            }
        }
    }
    fs::create_dir_all(&stage)?;
    let result = (|| -> Result<()> {
        let client_file = files.first().ok_or("Missing client.jar download")?;
        let mut zip = zip::ZipArchive::new(client_file.open()?)?;
        let total_items = (zip.len() + assets.len()) as u64;
        let mut extracted = 0u64;
        let mut created_dirs: HashSet<PathBuf> = HashSet::new();
        let mut read_buf = Vec::with_capacity(64 * 1024);
        report(InstallStage::Extract, 0, total_items);
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let name = entry.name()?;
            if !(name.starts_with("assets/") || name.starts_with("data/")) || entry.is_dir() {
                extracted += 1;
                if extracted % 100 == 0 || extracted == total_items {
                    report(InstallStage::Extract, extracted, total_items);
                }
                continue;
            }
            let name = entry.enclosed_name().ok_or("Unsafe client resource path")?;
            if entry.is_symlink() {
                return Err("Symlink in client resources".into());
            }
            let path = stage.join(name);
            let parent = path.parent().ok_or("Missing resource parent")?;
            if created_dirs.insert(parent.to_path_buf()) {
                fs::create_dir_all(parent)?;
            }
            if entry.size() <= 256 * 1024 {
                read_buf.clear();
                entry.read_to_end(&mut read_buf)?;
                fs::write(&path, &read_buf)?;
            } else {
                let mut out = std::io::BufWriter::with_capacity(64 * 1024, fs::File::create(&path)?);
                std::io::copy(&mut entry, &mut out)?;
                out.flush()?;
            }
            extracted += 1;
            if extracted % 100 == 0 || extracted == total_items {
                report(InstallStage::Extract, extracted, total_items);
            }
        }
        drop(zip);
        drop(read_buf);
        let downloads: std::collections::HashMap<_, _> = files
            .iter()
            .map(|file| (file.path.as_path(), file))
            .collect();
        for (name, from) in assets {
            let path = stage.join("assets").join(relative(name)?);
            let parent = path.parent().ok_or("Missing asset parent")?;
            if created_dirs.insert(parent.to_path_buf()) {
                fs::create_dir_all(parent)?;
            }
            // Prefer zero-copy hard link (0.05 ms, avoids antivirus re-scan); fall back to
            // buffered copy on EXDEV / unsupported filesystem.
            if fs::hard_link(&from, &path).is_err() {
                let input = downloads
                    .get(from.as_path())
                    .ok_or("Missing asset download metadata")?;
                // Hold the verified source open throughout the copy, even if its
                // disposable cache directory is reclaimed in the meantime.
                let mut out = std::io::BufWriter::with_capacity(64 * 1024, fs::File::create(&path)?);
                std::io::copy(&mut input.open()?, &mut out)
                    .map_err(|error| format!("Could not prepare Minecraft asset {name}: {error}"))?;
                out.flush()
                    .map_err(|error| format!("Could not flush Minecraft asset {name}: {error}"))?;
            }
            extracted += 1;
            if extracted % 100 == 0 || extracted == total_items {
                report(InstallStage::Extract, extracted, total_items);
            }
        }
        crate::resource_install::extract(&home.join("engine-data.zip"), &stage)?;
        report(InstallStage::WorldData, 0, 0);
        crate::android_resources::rebuild_with_progress(&stage, |done, total| {
            report(InstallStage::WorldData, done, total);
        })?;
        #[cfg(target_os = "android")]
        {
            report(InstallStage::Controls, 0, 0);
            crate::android_resources::controls_with_progress(&stage, |done, total| {
                report(InstallStage::Controls, done, total)
            })?;
        }
        report(InstallStage::Finalize, 0, 0);
        // Android can evict cache files under storage pressure. The verified
        // index was already decoded above; finalization must not reopen it.
        fs::write(stage.join("asset-index.json"), serde_json::to_vec(&index)?)
            .map_err(|error| format!("Could not save prepared asset index: {error}"))?;
        if !stage.join("horizon-resources.json").is_file() {
            return Err("Missing bundled engine data for this version".into());
        }
        if cfg!(feature = "audio") {
            fs::write(stage.join("audio-complete.json"), b"{}")?;
        }
        fs::write(stage.join("android-downloads-v2.json"), b"{\"schema\":2}")?;
        let destination = versions.join(version);
        let backup = versions.join(format!("{version}.previous"));
        if backup.exists() && !destination.exists() {
            retry_rename(&backup, &destination)?;
        }
        if backup.exists() {
            let _ = retry_remove_dir_all(&backup);
        }
        let mut destination_moved = false;
        if destination.exists() {
            match retry_rename(&destination, &backup) {
                Ok(()) => destination_moved = true,
                Err(err) if cfg!(windows) && is_transient_win_fs_err(&err) => {
                    log::warn!(
                        "Could not move existing Minecraft resources aside ({err}); will activate in-place"
                    );
                }
                Err(err) => return Err(err.into()),
            }
        }
        if let Err(error) = retry_rename(&stage, &destination) {
            #[cfg(windows)]
            if is_transient_win_fs_err(&error) {
                log::warn!(
                    "Directory rename blocked by Windows file lock ({error}); activating via zero-copy hard-link tree"
                );
                let mut activate_dirs: HashSet<PathBuf> = HashSet::new();
                copy_or_link_tree_excluding_markers(&stage, &destination, &mut activate_dirs)
                    .map_err(|e| format!("Could not activate prepared Minecraft resources: {e}"))?;
                if !destination.join("horizon-resources.json").is_file() {
                    return Err("Missing bundled engine data for this version".into());
                }
                if cfg!(feature = "audio") {
                    fs::write(destination.join("audio-complete.json"), b"{}")?;
                }
                fs::write(destination.join("android-downloads-v2.json"), b"{\"schema\":2}")?;
                if backup.exists() {
                    let _ = retry_remove_dir_all(&backup);
                }
                return Ok(());
            }
            if destination_moved && backup.exists() {
                let _ = retry_rename(&backup, &destination);
            }
            return Err(format!("Could not activate prepared Minecraft resources: {error}").into());
        }
        if backup.exists() {
            let _ = retry_remove_dir_all(&backup);
        }
        Ok(())
    })();
    if stage.exists() {
        let _ = retry_remove_dir_all(&stage);
    }
    // `install_with_progress` holds INSTALLATION for the entire transaction,
    // so use the inner helper here rather than reacquiring the non-reentrant
    // mutex through `cleanup_completed_downloads`.
    if result.is_ok()
        && let Err(error) = cleanup_completed_downloads_inner(home)
    {
        // The installation guard is still held here; do not lock it again.
        // Resources were committed successfully; failed housekeeping must not
        // turn a working installation into a reported installation failure.
        log::warn!("Could not clean completed Minecraft downloads: {error}");
    }
    result
}


/// Parsed Mojang `assetIndex` object entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetEntry {
    pub name: String,
    pub hash: String,
    pub size: u64,
}

/// Extracts validated `(name, hash, size)` entries from a Mojang `assetIndex` JSON object.
pub fn parse_asset_index_entries(index: &Value) -> Result<Vec<AssetEntry>> {
    let objects = index["objects"]
        .as_object()
        .ok_or("Missing asset objects")?;
    let mut entries = Vec::with_capacity(objects.len());
    for (name, object) in objects {
        if relative(name).is_err() {
            continue;
        }
        let Some(sha1) = object["hash"].as_str() else {
            continue;
        };
        let Some(size) = object["size"].as_u64() else {
            continue;
        };
        if sha1.len() != 40 || !sha1.bytes().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        entries.push(AssetEntry {
            name: name.clone(),
            hash: sha1.to_owned(),
            size,
        });
    }
    Ok(entries)
}

/// Scans `assets_root` and returns ONLY the assets that are missing or corrupted
/// (size mismatch, or SHA-1 mismatch when `verify_sha1` is true).
/// When `lite_only` is true, non-essential music/extra-language files are skipped.
pub fn plan_missing_or_corrupt_assets(
    assets_root: &Path,
    entries: &[AssetEntry],
    lite_only: bool,
    verify_sha1: bool,
) -> Vec<AssetEntry> {
    let mut repair = Vec::new();
    for entry in entries {
        if lite_only && !is_lite_essential_asset(&entry.name) {
            continue;
        }
        let Ok(rel) = relative(&entry.name) else {
            continue;
        };
        let path = assets_root.join(rel);
        let intact = match fs::File::open(&path) {
            Ok(file) => {
                let len_ok = file.metadata().is_ok_and(|m| m.len() == entry.size);
                if !len_ok {
                    false
                } else if verify_sha1 {
                    hash(file).is_ok_and(|digest| digest == entry.hash)
                } else {
                    true
                }
            }
            Err(_) => false,
        };
        if !intact {
            repair.push(entry.clone());
        }
    }
    repair
}

fn download_entries_parallel(
    assets_root: &Path,
    entries: &[AssetEntry],
    progress: impl Fn(u64, u64) + Sync,
) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }
    let mut files = Vec::with_capacity(entries.len());
    let mut total: u64 = 0;
    for entry in entries {
        let Ok(rel) = relative(&entry.name) else {
            continue;
        };
        let Some(prefix) = entry.hash.get(..2) else {
            continue;
        };
        if entry.hash.len() != 40 || !entry.hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let path = assets_root.join(rel);
        let url = format!(
            "https://resources.download.minecraft.net/{prefix}/{}",
            entry.hash
        );
        if official_url(&url).is_err() {
            continue;
        }
        total = total.saturating_add(entry.size);
        files.push(Download {
            url,
            sha1: entry.hash.clone(),
            size: entry.size,
            path,
        });
    }
    if files.is_empty() {
        return Ok(0);
    }
    progress(0, total);
    let next = AtomicUsize::new(0);
    let done = AtomicU64::new(0);
    let error = Mutex::new(None);
    std::thread::scope(|scope| {
        let mut spawned = 0usize;
        for _ in 0..PARALLEL_DOWNLOAD_WORKERS {
            let res = std::thread::Builder::new()
                .name("freedom-asset-worker".into())
                .spawn_scoped(scope, || loop {
                    if error.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = files.get(i) else { break };
                    if let Err(e) = file.get() {
                        *error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                        break;
                    }
                    progress(done.fetch_add(file.size, Ordering::Relaxed) + file.size, total);
                });
            if res.is_ok() {
                spawned += 1;
            } else {
                log::warn!("Could not spawn asset repair worker thread; continuing with {spawned} workers");
            }
        }
        if spawned == 0 {
            loop {
                if error.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    break;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(file) = files.get(i) else { break };
                if let Err(e) = file.get() {
                    *error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                    break;
                }
                progress(done.fetch_add(file.size, Ordering::Relaxed) + file.size, total);
            }
        }
    });
    if let Some(err) = error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err.into());
    }
    Ok(files.len())
}

/// Fast startup / manual self-heal: inspects cached `asset-index.json` and downloads ONLY
/// missing or corrupted essential files. Never re-downloads intact assets.
pub fn repair_missing_assets(
    home: &Path,
    verify_sha1: bool,
    progress: impl Fn(u64, u64) + Sync,
) -> Result<usize> {
    let version_root = home
        .join(".local/horizon-client")
        .join(horizon_core::VANILLA_VERSION);
    let index_path = version_root.join("asset-index.json");
    if !index_path.is_file() {
        return Ok(0);
    }
    let Ok(file) = fs::File::open(&index_path) else {
        return Ok(0);
    };
    let Ok(index) = serde_json::from_reader::<_, Value>(file) else {
        log::warn!("Self-heal skipped: asset-index.json is unreadable or legacy format");
        return Ok(0);
    };
    let Ok(entries) = parse_asset_index_entries(&index) else {
        log::warn!("Self-heal skipped: asset-index.json missing objects map");
        return Ok(0);
    };
    let assets_root = version_root.join("assets");
    let missing = plan_missing_or_corrupt_assets(&assets_root, &entries, true, verify_sha1);
    if missing.is_empty() {
        return Ok(0);
    }
    log::info!(
        "Self-heal repair: downloading {} missing/corrupt essential asset(s)",
        missing.len()
    );
    download_entries_parallel(&assets_root, &missing, progress)
}

/// Optional 1-tap background download for the full background music & music disc pack (~280 MB).
pub fn download_full_music_pack(
    home: &Path,
    progress: impl Fn(u64, u64) + Sync,
) -> Result<usize> {
    let version_root = home
        .join(".local/horizon-client")
        .join(horizon_core::VANILLA_VERSION);
    let index_path = version_root.join("asset-index.json");
    if !index_path.is_file() {
        return Err("Game resources are not installed yet".into());
    }
    let index: Value = serde_json::from_reader(fs::File::open(&index_path)?)?;
    let entries: Vec<AssetEntry> = parse_asset_index_entries(&index)?
        .into_iter()
        .filter(|e| is_music_pack_asset(&e.name))
        .collect();
    let assets_root = version_root.join("assets");
    let missing = plan_missing_or_corrupt_assets(&assets_root, &entries, false, false);
    if missing.is_empty() {
        return Ok(0);
    }
    log::info!(
        "Music pack: downloading {} music/record file(s) in parallel",
        missing.len()
    );
    download_entries_parallel(&assets_root, &missing, progress)
}

/// Deduplicated, session-rate-limited on-demand missing-asset queue.
#[derive(Debug)]
pub struct LazyAssetQueue {
    assets_root: PathBuf,
    index: HashMap<String, (String, u64)>,
    attempted_hashes: HashSet<String>,
}

impl LazyAssetQueue {
    pub fn from_index(assets_root: PathBuf, index: &Value) -> Result<Self> {
        let entries = parse_asset_index_entries(index)?;
        let mut map = HashMap::with_capacity(entries.len());
        for e in entries {
            map.insert(e.name, (e.hash, e.size));
        }
        Ok(Self {
            assets_root,
            index: map,
            attempted_hashes: HashSet::new(),
        })
    }

    /// Enqueues a single missing asset by logical path (e.g. `minecraft/sounds/music/game/calm1.ogg`).
    /// Returns `Some((hash, size, target_path))` at most ONCE per session per hash (prevents spam
    /// when offline and deduplicates concurrent requests).
    pub fn enqueue(&mut self, asset_name: &str) -> Option<(String, u64, PathBuf)> {
        if !auto_download_missing_assets() {
            return None;
        }
        let (sha1, size) = self.index.get(asset_name)?.clone();
        let rel = relative(asset_name).ok()?;
        let target = self.assets_root.join(rel);
        if fs::metadata(&target).is_ok_and(|m| m.len() == size) {
            return None;
        }
        if !self.attempted_hashes.insert(sha1.clone()) {
            return None;
        }
        Some((sha1, size, target))
    }
}

struct LazyFetcherHandle {
    queue: Mutex<LazyAssetQueue>,
    tx: mpsc::Sender<Download>,
}

static LAZY_FETCHER: OnceLock<LazyFetcherHandle> = OnceLock::new();

/// Initializes the background lazy-asset fetcher from the cached `asset-index.json`
/// and registers the non-blocking hook with `sound_engine`.
pub fn init_lazy_asset_fetcher(home: &Path) {
    if LAZY_FETCHER.get().is_some() {
        return;
    }
    let version_root = home
        .join(".local/horizon-client")
        .join(horizon_core::VANILLA_VERSION);
    let index_path = version_root.join("asset-index.json");
    let Ok(file) = fs::File::open(&index_path) else {
        return;
    };
    let Ok(index) = serde_json::from_reader::<_, Value>(file) else {
        return;
    };
    let Ok(queue) = LazyAssetQueue::from_index(version_root.join("assets"), &index) else {
        return;
    };
    let (tx, rx) = mpsc::channel::<Download>();
    match std::thread::Builder::new()
        .name("freedom-lazy-assets".into())
        .spawn(move || {
            for dl in rx {
                if let Err(err) = dl.get() {
                    log::debug!("Lazy asset fetch skipped/failed ({}): {err}", dl.path.display());
                } else {
                    log::info!("Lazy asset downloaded & verified: {}", dl.path.display());
                }
            }
        }) {
        Ok(_) => {
            if LAZY_FETCHER
                .set(LazyFetcherHandle {
                    queue: Mutex::new(queue),
                    tx,
                })
                .is_ok()
            {
                horizon_client_render::sound_engine::register_missing_asset_hook(
                    request_lazy_asset_hook,
                );
            }
        }
        Err(err) => {
            log::warn!("Could not spawn freedom-lazy-assets thread: {err}");
        }
    }
}

fn request_lazy_asset_hook(asset_name: &str) {
    let _ = request_lazy_asset(asset_name);
}

/// Non-blocking: queues a deduplicated background download for a single skipped/missing asset.
pub fn request_lazy_asset(asset_name: &str) -> bool {
    let Some(handle) = LAZY_FETCHER.get() else {
        return false;
    };
    let queued = {
        let mut q = handle.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.enqueue(asset_name)
    };
    let Some((sha1, size, path)) = queued else {
        return false;
    };
    let Some(prefix) = sha1.get(..2) else {
        return false;
    };
    if sha1.len() != 40 || !sha1.bytes().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    let url = format!(
        "https://resources.download.minecraft.net/{prefix}/{sha1}"
    );
    if official_url(&url).is_err() {
        return false;
    }
    handle
        .tx
        .send(Download {
            url,
            sha1,
            size,
            path,
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CacheHome(PathBuf);
    impl CacheHome {
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for CacheHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn cache_home() -> CacheHome {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let path = base.join(format!(
            "horizon-installer-cache-test-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        let home = CacheHome(path);
        let cache = home
            .path()
            .join(".local/downloads")
            .join(horizon_core::VANILLA_VERSION);
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("client.jar"), b"download input").unwrap();
        fs::create_dir_all(home.path().join("saves")).unwrap();
        fs::write(home.path().join("saves/keep"), b"player world").unwrap();
        home
    }

    fn mark_cache_install_ready(home: &Path) {
        let root = home
            .join(".local/horizon-client")
            .join(horizon_core::VANILLA_VERSION);
        fs::create_dir_all(&root).unwrap();
        for marker in [
            "horizon-resources.json",
            "android-downloads-v2.json",
            "audio-complete.json",
        ] {
            fs::write(root.join(marker), b"{}").unwrap();
        }
        fs::write(root.join("prepared-data"), b"runtime data").unwrap();
    }

    #[test]
    fn cleanup_waits_until_installation_releases_its_inputs() {
        let home = cache_home();
        mark_cache_install_ready(home.path());
        let guard = INSTALLATION.lock().unwrap();
        let path = home.path().to_owned();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = cleanup_completed_downloads(&path).map_err(|e| e.to_string());
            tx.send(result).unwrap();
        });
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(30))
                .is_err()
        );
        assert!(
            home.path()
                .join(".local/downloads")
                .join(horizon_core::VANILLA_VERSION)
                .join("client.jar")
                .is_file()
        );
        drop(guard);
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        worker.join().unwrap();
        assert!(home.path().join("saves/keep").is_file());
    }

    #[test]
    fn completed_install_discards_only_its_download_cache() {
        let home = cache_home();
        mark_cache_install_ready(home.path());
        cleanup_download_cache(home.path()).unwrap();
        assert!(
            !home
                .path()
                .join(".local/downloads")
                .join(horizon_core::VANILLA_VERSION)
                .exists()
        );
        assert!(home.path().join("saves/keep").is_file());
        assert!(
            home.path()
                .join(".local/horizon-client")
                .join(horizon_core::VANILLA_VERSION)
                .join("prepared-data")
                .is_file()
        );
        cleanup_download_cache(home.path()).unwrap();
    }

    #[test]
    fn interrupted_install_keeps_inputs_for_retry() {
        let home = cache_home();
        cleanup_download_cache(home.path()).unwrap();
        assert!(
            home.path()
                .join(".local/downloads")
                .join(horizon_core::VANILLA_VERSION)
                .join("client.jar")
                .is_file()
        );
    }

    #[test]
    fn android_cache_location_is_disposable_after_preparation() {
        let home = cache_home();
        let android_cache = home.path().join("android-cache");
        configure_download_cache_dir(android_cache.clone());
        let cache = download_cache(home.path());
        assert_eq!(
            cache,
            android_cache
                .join("minecraft-downloads")
                .join(horizon_core::VANILLA_VERSION)
        );
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("client.jar"), b"download").unwrap();
        cleanup_completed_downloads(home.path()).unwrap();
        assert!(cache.is_dir());
        mark_cache_install_ready(home.path());
        cleanup_completed_downloads(home.path()).unwrap();
        assert!(!cache.exists());
        assert!(
            !home
                .path()
                .join(".local/downloads")
                .join(horizon_core::VANILLA_VERSION)
                .exists()
        );
        assert!(home.path().join("saves/keep").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn redirected_cache_cannot_remove_a_different_directory() {
        let home = cache_home();
        mark_cache_install_ready(home.path());
        let cache = home
            .path()
            .join(".local/downloads")
            .join(horizon_core::VANILLA_VERSION);
        fs::remove_dir_all(&cache).unwrap();
        std::os::unix::fs::symlink(home.path().join("saves"), &cache).unwrap();
        assert!(cleanup_download_cache(home.path()).is_err());
        assert!(home.path().join("saves/keep").is_file());
    }
    fn manifest_fixture() -> (Value, Value) {
        let pins = serde_json::json!({
            "manifest_sha1": "old-metadata-hash",
            "client_sha1": "client-jar-hash",
            "server_sha1": "server-jar-hash"
        });
        let manifest = serde_json::json!({
            "id": "test-version",
            "downloads": {
                "client": {"sha1": "client-jar-hash"},
                "server": {"sha1": "server-jar-hash"}
            },
            "releaseTime": "new-metadata"
        });
        (manifest, pins)
    }
    fn check_manifest(manifest: &Value, pins: &Value) -> Result<Value> {
        let bytes = serde_json::to_vec(manifest)?;
        let checksum = format!("{:x}", Sha1::digest(&bytes));
        validate_manifest(&bytes, &checksum, "test-version", pins)
    }
    #[test]
    fn republished_metadata_keeps_the_pinned_game_usable() {
        let (manifest, pins) = manifest_fixture();
        assert!(check_manifest(&manifest, &pins).is_ok());
        let mut tampered = serde_json::to_vec(&manifest).unwrap();
        let checksum = format!("{:x}", Sha1::digest(&tampered));
        tampered.push(b' ');
        assert!(validate_manifest(&tampered, &checksum, "test-version", &pins).is_err());
    }
    #[test]
    fn metadata_cannot_replace_either_jar_or_the_game_version() {
        let (manifest, pins) = manifest_fixture();
        for side in ["client", "server"] {
            let mut changed = manifest.clone();
            changed["downloads"][side]["sha1"] = Value::String("other-jar".into());
            assert!(check_manifest(&changed, &pins).is_err());
            let mut missing = pins.clone();
            missing
                .as_object_mut()
                .unwrap()
                .remove(&format!("{side}_sha1"));
            changed["downloads"][side]
                .as_object_mut()
                .unwrap()
                .remove("sha1");
            assert!(check_manifest(&changed, &missing).is_err());
        }
        let mut changed = manifest;
        changed["id"] = Value::String("other-version".into());
        assert!(check_manifest(&changed, &pins).is_err());
    }
    #[test]
    fn only_mojang_https_is_accepted() {
        assert!(official_url("https://piston-data.mojang.com/objects/game.jar").is_ok());
        for url in [
            "http://piston-data.mojang.com/game.jar",
            "https://piston-data.mojang.com.evil.test/game.jar",
            "https://piston-data.mojang.com@evil.test/game.jar",
            "http://127.0.0.1:8123/game.zip",
        ] {
            assert!(official_url(url).is_err());
        }
    }
    #[test]
    fn asset_paths_cannot_escape_installation() {
        assert!(relative("minecraft/lang/en_us.json").is_ok());
        for name in [
            "../escape",
            "/absolute",
            "minecraft/../escape",
            "minecraft\\..\\escape",
        ] {
            assert!(relative(name).is_err());
        }
    }

    #[test]
    fn lite_asset_filter_skips_music_and_extra_langs() {
        let mock_index = serde_json::json!({
            "objects": {
                "minecraft/sounds/music/game/calm1.ogg": {
                    "hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "size": 2500000
                },
                "minecraft/sounds/records/cat.ogg": {
                    "hash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "size": 3100000
                },
                "minecraft/lang/fr_fr.json": {
                    "hash": "cccccccccccccccccccccccccccccccccccccccc",
                    "size": 450000
                },
                "minecraft/lang/bn_bd.json": {
                    "hash": "dddddddddddddddddddddddddddddddddddddddd",
                    "size": 520000
                },
                "minecraft/sounds/dig/stone1.ogg": {
                    "hash": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                    "size": 12000
                }
            }
        });
        let entries = parse_asset_index_entries(&mock_index).unwrap();
        let included: HashSet<&str> = entries
            .iter()
            .filter(|e| is_lite_essential_asset(&e.name))
            .map(|e| e.name.as_str())
            .collect();

        // Skipped in Lite install (saves ~350-400 MB)
        assert!(!included.contains("minecraft/sounds/music/game/calm1.ogg"));
        assert!(!included.contains("minecraft/sounds/records/cat.ogg"));
        assert!(!included.contains("minecraft/lang/fr_fr.json"));

        // Included in Lite install
        assert!(included.contains("minecraft/lang/bn_bd.json"));
        assert!(included.contains("minecraft/sounds/dig/stone1.ogg"));
        assert_eq!(included.len(), 2);
    }

    #[test]
    fn missing_or_corrupt_asset_triggers_targeted_redownload() {
        let home = cache_home();
        let assets_root = home.path().join("test_assets");
        fs::create_dir_all(assets_root.join("minecraft/sounds/dig")).unwrap();
        fs::create_dir_all(assets_root.join("minecraft/lang")).unwrap();

        let stone_bytes = b"OggS-valid-stone-sfx";
        let bn_bytes = br#"{"menu.play":"Play"}"#;
        let stone_hash = format!("{:x}", Sha1::digest(stone_bytes));
        let bn_hash = format!("{:x}", Sha1::digest(bn_bytes));
        let music_hash = "1111111111111111111111111111111111111111".to_string();

        fs::write(assets_root.join("minecraft/sounds/dig/stone1.ogg"), stone_bytes).unwrap();
        fs::write(assets_root.join("minecraft/lang/bn_bd.json"), bn_bytes).unwrap();

        let mock_index = serde_json::json!({
            "objects": {
                "minecraft/sounds/dig/stone1.ogg": {
                    "hash": stone_hash,
                    "size": stone_bytes.len() as u64
                },
                "minecraft/lang/bn_bd.json": {
                    "hash": bn_hash,
                    "size": bn_bytes.len() as u64
                },
                "minecraft/sounds/music/game/calm1.ogg": {
                    "hash": music_hash,
                    "size": 1234567u64
                }
            }
        });
        let entries = parse_asset_index_entries(&mock_index).unwrap();

        // Initially intact -> 0 files queued for repair
        let initial_repair = plan_missing_or_corrupt_assets(&assets_root, &entries, true, true);
        assert_eq!(initial_repair.len(), 0);

        // Corrupt 1 essential file -> repair planner queues ONLY that 1 file (count == 1)
        fs::write(assets_root.join("minecraft/sounds/dig/stone1.ogg"), b"CORRUPTED_BYTES").unwrap();
        let repair_corrupt = plan_missing_or_corrupt_assets(&assets_root, &entries, true, true);
        assert_eq!(repair_corrupt.len(), 1);
        assert_eq!(repair_corrupt[0].name, "minecraft/sounds/dig/stone1.ogg");

        // Delete 1 essential file after restoring stone1.ogg -> queues ONLY that 1 missing file
        fs::write(assets_root.join("minecraft/sounds/dig/stone1.ogg"), stone_bytes).unwrap();
        fs::remove_file(assets_root.join("minecraft/lang/bn_bd.json")).unwrap();
        let repair_missing = plan_missing_or_corrupt_assets(&assets_root, &entries, true, true);
        assert_eq!(repair_missing.len(), 1);
        assert_eq!(repair_missing[0].name, "minecraft/lang/bn_bd.json");

        // Requesting skipped sounds/music/... returns gracefully & enqueues exact hash once (deduplicated)
        set_auto_download_missing_assets(true);
        let mut lazy_q = LazyAssetQueue::from_index(assets_root.clone(), &mock_index).unwrap();
        let first = lazy_q.enqueue("minecraft/sounds/music/game/calm1.ogg");
        assert!(first.is_some());
        let (queued_hash, queued_size, _target) = first.unwrap();
        assert_eq!(queued_hash, music_hash);
        assert_eq!(queued_size, 1234567);

        // Duplicate request in same session is deduplicated (returns None, zero spam)
        let second = lazy_q.enqueue("minecraft/sounds/music/game/calm1.ogg");
        assert!(second.is_none());
    }
}

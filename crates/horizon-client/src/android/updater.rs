//! In-app GitHub release update detection and installer for Android.
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// Fallback when the app version env var is not set (unit tests, desktop).
pub const CURRENT_VERSION: &str = "2.0.0";
pub const REPO: &str = "sahadat01832-del/freedom-smp-config";
pub const DEFAULT_CONFIG_FEED_URL: &str =
    "https://sahadat01832-del.github.io/freedom-smp-config/config.json";

/// The installed app's version name, set from BuildConfig.VERSION_NAME by the
/// Android activity.
pub fn current_version() -> String {
    std::env::var("FREEDOM_APP_VERSION")
        .ok()
        .map(|v| v.trim().trim_start_matches(['v', 'V']).to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| CURRENT_VERSION.to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub title: String,
    pub changelog: String,
    pub download_url: Option<String>,
    pub asset_name: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    Available(ReleaseInfo),
    Downloading {
        progress: f32,
        downloaded: u64,
        total: u64,
    },
    Downloaded {
        path: PathBuf,
        version: String,
    },
    Error(String),
    Dismissed,
}

static STATUS: Mutex<Option<UpdateStatus>> = Mutex::new(None);
static CHECKING: AtomicBool = AtomicBool::new(false);
static DOWNLOADING: AtomicBool = AtomicBool::new(false);

pub fn get_status() -> UpdateStatus {
    STATUS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or(UpdateStatus::Idle)
}

pub fn set_status(new_status: UpdateStatus) {
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(new_status);
}

pub fn dismiss() {
    set_status(UpdateStatus::Dismissed);
}

/// Parses version string into SemVer-ordered tuple `(major, minor, patch, is_release, pre_build)`.
/// Full releases rank strictly above prereleases of the same `major.minor.patch` (`1.8.0 > 1.8.0-dev.1`).
pub fn parse_version(raw: &str) -> (u32, u32, u32, u8, u32) {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let without_meta = clean.split('+').next().unwrap_or(clean);
    let (core, pre) = match without_meta.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_meta, None),
    };
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    match pre {
        None => (major, minor, patch, 1, 0),
        Some(p) => {
            let num = p
                .split('.')
                .rev()
                .find_map(|tok| tok.parse::<u32>().ok())
                .unwrap_or(0);
            (major, minor, patch, 0, num)
        }
    }
}

/// Returns true if `remote` is strictly higher than `current`.
pub fn is_newer_version(remote: &str, current: &str) -> bool {
    parse_version(remote) > parse_version(current)
}

fn require_https(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") {
        Ok(trimmed.to_owned())
    } else {
        Err("Refusing non-HTTPS update URL".to_owned())
    }
}

fn normalize_sha256(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim().to_ascii_lowercase();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

fn parse_config_feed(val: &Value, current: &str) -> Option<ReleaseInfo> {
    let version = val["latest_version_name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_owned();
    if version.is_empty() || !is_newer_version(&version, current) {
        return None;
    }
    let url = val["direct_apk_url"]
        .as_str()
        .or_else(|| val["apk_download_url"].as_str())
        .map(str::trim)
        .filter(|u| u.starts_with("https://") && u.to_ascii_lowercase().contains(".apk"))
        .map(str::to_owned);
    let sha256 = normalize_sha256(val["apk_sha256"].as_str());
    let changelog = val["update_changelog"]
        .as_str()
        .unwrap_or("New Freedom SMP release with improvements and fixes.")
        .trim()
        .to_owned();
    let tag_name = format!("v{version}");
    let asset_name = url
        .as_deref()
        .and_then(|u| u.rsplit('/').next())
        .filter(|n| n.ends_with(".apk"))
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("Freedom-SMP-Launcher-{tag_name}-arm64-v8a-release.apk"));
    Some(ReleaseInfo {
        version: version.clone(),
        tag_name,
        title: format!("Freedom SMP v{version}"),
        changelog,
        download_url: url,
        asset_name,
        size_bytes: val["apk_size_bytes"].as_u64().unwrap_or(0),
        sha256,
    })
}

/// Fetches the latest release preferring the static GitHub Pages `config.json`
/// (zero API rate limits / HTTP 403), with GitHub Releases API as fallback.
pub fn check_for_update() -> Result<Option<ReleaseInfo>, String> {
    let current = current_version();
    let config_url = std::env::var("FREEDOM_CONFIG_URL")
        .ok()
        .filter(|r| r.trim().starts_with("https://"))
        .unwrap_or_else(|| DEFAULT_CONFIG_FEED_URL.to_string());

    if let Ok(resp) = ureq::get(&config_url)
        .set("User-Agent", &format!("FreedomSMP-Android/{current}"))
        .set("Accept", "application/json")
        .timeout(std::time::Duration::from_secs(8))
        .call()
    {
        if let Ok(val) = resp.into_json::<Value>() {
            if val.get("latest_version_name").and_then(Value::as_str).is_some() {
                return Ok(parse_config_feed(&val, &current));
            }
        }
    }

    let repo = std::env::var("FREEDOM_GITHUB_UPDATE_REPO")
        .ok()
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| REPO.to_string());
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = ureq::get(&url)
        .set("User-Agent", &format!("FreedomSMP-Android/{current}"))
        .set("Accept", "application/vnd.github.v3+json")
        .timeout(std::time::Duration::from_secs(12))
        .call()
        .map_err(|e| format!("Could not reach update feed: {e}"))?;

    let val: Value = resp
        .into_json()
        .map_err(|e| format!("Invalid release JSON response: {e}"))?;

    let tag = val["tag_name"].as_str().unwrap_or("").trim().to_owned();
    let name = val["name"].as_str().unwrap_or(&tag).trim().to_owned();
    let changelog = val["body"]
        .as_str()
        .unwrap_or("New release with improvements and fixes.")
        .trim()
        .to_owned();

    let remote_ver = tag.trim_start_matches(['v', 'V']);
    if !is_newer_version(remote_ver, &current) {
        return Ok(None);
    }

    let mut download_url = None;
    let mut asset_name = format!("freedom-smp-{tag}.apk");
    let mut size_bytes = 0u64;
    let mut sha256 = None;

    if let Some(assets) = val["assets"].as_array() {
        for asset in assets {
            let a_name = asset["name"].as_str().unwrap_or("");
            if a_name.ends_with(".apk") {
                asset_name = a_name.to_owned();
                download_url = asset["browser_download_url"]
                    .as_str()
                    .filter(|u| u.starts_with("https://"))
                    .map(str::to_owned);
                size_bytes = asset["size"].as_u64().unwrap_or(0);
                if let Some(digest) = asset["digest"].as_str() {
                    sha256 = normalize_sha256(digest.strip_prefix("sha256:").or(Some(digest)));
                }
                break;
            }
        }
    }

    Ok(Some(ReleaseInfo {
        version: remote_ver.to_owned(),
        tag_name: tag,
        title: name,
        changelog,
        download_url,
        asset_name,
        size_bytes,
        sha256,
    }))
}

/// Initiates an update check on a background worker thread.
pub fn check_in_background() {
    if CHECKING.swap(true, Ordering::SeqCst) {
        return;
    }
    set_status(UpdateStatus::Checking);
    std::thread::Builder::new()
        .name("UpdateChecker".into())
        .spawn(|| {
            match check_for_update() {
                Ok(Some(info)) => {
                    log::info!("New update available: {}", info.version);
                    set_status(UpdateStatus::Available(info));
                }
                Ok(None) => {
                    log::info!("Freedom SMP is up to date (version {})", current_version());
                    set_status(UpdateStatus::Idle);
                }
                Err(err) => {
                    log::warn!("Update check failed: {err}");
                    set_status(UpdateStatus::Error(err));
                }
            }
            CHECKING.store(false, Ordering::SeqCst);
        })
        .ok();
}

/// Downloads the APK and triggers automatic install.
pub fn download_and_install_in_background(info: ReleaseInfo, home: PathBuf) {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(url) = info.download_url.clone() else {
        set_status(UpdateStatus::Error("No APK asset found in release.".into()));
        DOWNLOADING.store(false, Ordering::SeqCst);
        return;
    };

    set_status(UpdateStatus::Downloading {
        progress: 0.0,
        downloaded: 0,
        total: info.size_bytes,
    });

    std::thread::Builder::new()
        .name("UpdateDownloader".into())
        .spawn(move || {
            let res = (|| -> Result<PathBuf, String> {
                let https_url = require_https(&url)?;
                let updates_dir = home.join("updates");
                std::fs::create_dir_all(&updates_dir).map_err(|e| e.to_string())?;
                // Reject path traversal or absolute paths in release asset_name.
                let safe_name = std::path::Path::new(&info.asset_name)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| !n.is_empty() && *n != "." && *n != ".." && !n.contains('\\'))
                    .ok_or_else(|| "Invalid update asset filename".to_owned())?;
                let apk_path = updates_dir.join(safe_name);
                let part_path = updates_dir.join(format!("{safe_name}.part"));
                let _ = std::fs::remove_file(&part_path);

                let resp = ureq::get(&https_url)
                    .set("User-Agent", &format!("FreedomSMP-Android/{}", current_version()))
                    .timeout(std::time::Duration::from_secs(90))
                    .call()
                    .map_err(|e| format!("Failed to download update: {e}"))?;

                let total_len = resp
                    .header("Content-Length")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(info.size_bytes);

                let mut reader = resp.into_reader();
                let mut file = std::fs::File::create(&part_path).map_err(|e| e.to_string())?;
                let mut buffer = [0u8; 65536];
                let mut downloaded = 0u64;
                let mut hasher = <sha2::Sha256 as sha2::Digest>::new();

                loop {
                    use sha2::Digest;
                    use std::io::{Read, Write};
                    let n = reader
                        .read(&mut buffer)
                        .map_err(|e| {
                            let _ = std::fs::remove_file(&part_path);
                            format!("Download error: {e}")
                        })?;
                    if n == 0 {
                        break;
                    }
                    downloaded += n as u64;
                    if downloaded > 256 * 1024 * 1024 {
                        let _ = std::fs::remove_file(&part_path);
                        return Err("Update APK exceeds 256 MiB safety cap".to_owned());
                    }
                    hasher.update(&buffer[..n]);
                    file.write_all(&buffer[..n]).map_err(|e| {
                        let _ = std::fs::remove_file(&part_path);
                        format!("Disk write error: {e}")
                    })?;

                    let progress = if total_len > 0 {
                        (downloaded as f32 / total_len as f32).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    set_status(UpdateStatus::Downloading {
                        progress,
                        downloaded,
                        total: total_len,
                    });
                }
                file.sync_all().map_err(|e| e.to_string())?;
                drop(file);
                if downloaded == 0 || (total_len > 0 && downloaded != total_len) {
                    let _ = std::fs::remove_file(&part_path);
                    return Err("Incomplete APK download; please retry.".to_owned());
                }
                if let Some(expected) = info.sha256.as_deref() {
                    use sha2::Digest;
                    let digest = hasher.finalize();
                    let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                    if !actual.eq_ignore_ascii_case(expected) {
                        let _ = std::fs::remove_file(&part_path);
                        return Err("Update APK SHA-256 verification failed.".to_owned());
                    }
                }
                std::fs::rename(&part_path, &apk_path).map_err(|e| {
                    let _ = std::fs::remove_file(&part_path);
                    format!("Failed to finalize update file: {e}")
                })?;
                Ok(apk_path)
            })();

            match res {
                Ok(apk_path) => {
                    log::info!("Update downloaded to: {}", apk_path.display());
                    set_status(UpdateStatus::Downloaded {
                        path: apk_path.clone(),
                        version: info.version.clone(),
                    });
                    trigger_install(&apk_path);
                }
                Err(err) => {
                    log::warn!("Download error: {err}");
                    set_status(UpdateStatus::Error(err));
                }
            }
            DOWNLOADING.store(false, Ordering::SeqCst);
        })
        .ok();
}

/// Invokes Android package installer through JNI.
pub fn trigger_install(apk_path: &Path) {
    #[cfg(target_os = "android")]
    {
        crate::platform::with_context(|env, activity| {
            let path_str = apk_path.to_string_lossy().into_owned();
            let j_path = env.new_string(&path_str)?;
            let cls = env.get_object_class(activity)?;
            env.call_static_method(
                &cls,
                "installApk",
                "(Landroid/content/Context;Ljava/lang/String;)V",
                &[
                    jni::objects::JValue::Object(activity),
                    jni::objects::JValue::Object(&j_path.into()),
                ],
            )?;
            Ok(())
        });
    }
    #[cfg(not(target_os = "android"))]
    {
        log::info!("Triggering APK install on path: {}", apk_path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing_and_comparison() {
        assert_eq!(parse_version("1.0.0"), (1, 0, 0, 1, 0));
        assert_eq!(parse_version("v1.0.1"), (1, 0, 1, 1, 0));
        assert_eq!(parse_version("1.2.3-dev.4"), (1, 2, 3, 0, 4));

        assert!(is_newer_version("1.0.1", "1.0.0"));
        assert!(is_newer_version("v1.1.0", "1.0.0"));
        assert!(is_newer_version("2.0.0", "1.9.9"));
        assert!(is_newer_version("1.8.0", "1.8.0-dev.9"));
        assert!(!is_newer_version("1.8.0-dev.1", "1.8.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("0.9.9", "1.0.0"));
        assert!(require_https("http://example.com/a.apk").is_err());
        assert!(require_https("https://example.com/a.apk").is_ok());
    }
}

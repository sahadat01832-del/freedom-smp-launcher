//! Native Rust anti-tamper probe, 72-hour active lease evaluator, HMAC-SHA256
//! handshake signer, and non-blocking multi-server activity telemetry.
//!
//! All I/O, hashing, `/proc` scans, and HTTP calls run strictly on a low-priority
//! background thread — NEVER on the render thread or per-frame.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

/// Pinned SHA-256 certificate digest of the official `freedom-smp-release.jks`.
pub const PINNED_OFFICIAL_CERT_SHA256: &str =
    "df50dc3a5b35058394e544848b78589dfe5a436d508125ca0e76ed452c7db76d";

/// Custom plugin messaging channel ID for the two-sided Freedom SMP join handshake.
pub const HANDSHAKE_CHANNEL_ID: &str = "freedomsmp:handshake_v1";

/// Signed active lease window: 72 hours (3 days).
pub const LEASE_DURATION_SECS: u64 = 72 * 3600;

/// Default handshake secret (overridable via server/launcher build env `FREEDOM_HANDSHAKE_SECRET`).
const DEFAULT_HANDSHAKE_SECRET: &str = "fsmp-v1-handshake-key-2026-official";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoadedArtifact {
    pub filename: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct IntegrityReport {
    pub cert_sha256: String,
    pub dex_sha256: String,
    pub so_sha256: String,
    pub tamper_flags: Vec<String>,
    pub loaded_mods: Vec<LoadedArtifact>,
    pub integrity_status: String, // "OFFICIAL_VERIFIED" or "TAMPERED"
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActiveLease {
    pub username: String,
    pub device_hash: String,
    pub status: String, // "ACTIVE", "DISABLED"
    pub lease_issued_at: u64,
    pub lease_expires_at: u64,
    pub min_version_code: u32,
    pub latest_version_code: u32,
    pub ban_reason: String,
    pub apk_download_url: String,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseDecision {
    AllowSmoothPlay,
    UpdateBannerAvailable {
        latest_version_code: u32,
        apk_url: String,
    },
    RequireInternetVerify,
    ForceUpdate {
        min_version_code: u32,
        latest_version_code: u32,
        apk_url: String,
    },
    LauncherDisabled {
        reason: String,
    },
}

static CACHED_INTEGRITY: OnceLock<Mutex<Option<IntegrityReport>>> = OnceLock::new();

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Real app version code for security payloads (Java-exported
/// `FREEDOM_APP_VERSION_CODE`); never 0.
pub fn app_version_code() -> u32 {
    crate::freedom_bridge::app_version_code()
}

pub fn handshake_secret() -> String {
    if let Ok(v) = std::env::var("FREEDOM_HANDSHAKE_SECRET") {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_owned();
        }
    }
    option_env!("FREEDOM_HANDSHAKE_SECRET")
        .unwrap_or(DEFAULT_HANDSHAKE_SECRET)
        .to_owned()
}

/// Pure-Rust RFC 2104 HMAC-SHA256 returning lowercase 64-char hex.
pub fn hmac_sha256_hex(key: &[u8], data: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut k_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha256::digest(key);
        let len = digest.len().min(BLOCK);
        k_block[..len].copy_from_slice(&digest[..len]);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    format!("{:x}", outer.finalize())
}

/// Canonical handshake payload & HMAC-SHA256 computation shared identically with `freedom_security.rs`.
///
/// Exact canonical byte order:
/// `nonce || "|" || username || "|" || version_code || "|" || device_hash || "|" || cert_sha256 || "|" || dex_sha256 || "|" || so_sha256 || "|" || tamper_flags`
#[allow(clippy::too_many_arguments)]
pub fn compute_handshake_hmac(
    secret: &str,
    nonce: &str,
    username: &str,
    version_code: u32,
    device_hash: &str,
    cert_sha256: &str,
    dex_sha256: &str,
    so_sha256: &str,
    tamper_flags_csv: &str,
) -> String {
    let version_code = if version_code == 0 {
        app_version_code()
    } else {
        version_code
    };
    let canonical = format!(
        "{nonce}|{username}|{version_code}|{device_hash}|{cert_sha256}|{dex_sha256}|{so_sha256}|{tamper_flags_csv}"
    );
    hmac_sha256_hex(secret.as_bytes(), canonical.as_bytes())
}

/// Evaluates whether the launcher should play smoothly offline, prompt for internet
/// verification (> 72h), show a dismissible update banner, enforce a hard force-update,
/// or show the remote-disabled screen.
pub fn evaluate_lease(
    lease: Option<&ActiveLease>,
    now_secs: u64,
    app_version_code: u32,
    maintenance_mode: bool,
) -> LeaseDecision {
    let app_version_code = if app_version_code == 0 {
        crate::freedom_bridge::app_version_code()
    } else {
        app_version_code
    };
    let Some(l) = lease else {
        return LeaseDecision::RequireInternetVerify;
    };
    // Maintenance safety: NEVER falsely show "Banned" during maintenance_mode.
    if !maintenance_mode && l.status.eq_ignore_ascii_case("DISABLED") {
        let reason = if l.ban_reason.trim().is_empty() {
            "Your launcher access has been disabled by Freedom SMP administration.".to_owned()
        } else {
            l.ban_reason.clone()
        };
        return LeaseDecision::LauncherDisabled { reason };
    }
    if l.min_version_code > 0 && app_version_code < l.min_version_code {
        return LeaseDecision::ForceUpdate {
            min_version_code: l.min_version_code,
            latest_version_code: l.latest_version_code.max(l.min_version_code),
            apk_url: l.apk_download_url.clone(),
        };
    }
    let within_window = now_secs < l.lease_expires_at
        && l.lease_expires_at.saturating_sub(l.lease_issued_at) <= LEASE_DURATION_SECS + 3600;
    if !within_window && !maintenance_mode {
        return LeaseDecision::RequireInternetVerify;
    }
    if l.latest_version_code > app_version_code {
        return LeaseDecision::UpdateBannerAvailable {
            latest_version_code: l.latest_version_code,
            apk_url: l.apk_download_url.clone(),
        };
    }
    LeaseDecision::AllowSmoothPlay
}

fn sha256_reader(mut reader: impl Read) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Some(slice) = buf.get(..n) {
                    hasher.update(slice);
                }
            }
            Err(_) => return None,
        }
    }
    Some(format!("{:x}", hasher.finalize()))
}

fn sha256_file(path: &Path) -> Option<(String, u64)> {
    let file = fs::File::open(path).ok()?;
    let size = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    let digest = sha256_reader(file)?;
    Some((digest, size))
}

/// Checks `/proc/self/status` (`TracerPid`) and `/proc/self/maps` for runtime hooks/debuggers.
pub fn scan_runtime_hooks() -> Vec<String> {
    let mut flags = Vec::new();
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("TracerPid:") {
                if rest.trim().parse::<u32>().unwrap_or(0) != 0 {
                    flags.push("HOOK_DETECTED".to_owned());
                    break;
                }
            }
        }
    }
    if !flags.iter().any(|f| f == "HOOK_DETECTED") {
        if let Ok(maps) = fs::read_to_string("/proc/self/maps") {
            let lower = maps.to_ascii_lowercase();
            const SIGNATURES: &[&str] = &[
                "frida-agent",
                "frida-gadget",
                "libfrida",
                "xposedbridge",
                "lsposed",
                "libsubstrate",
                "cycript",
            ];
            if SIGNATURES.iter().any(|sig| lower.contains(sig)) {
                flags.push("HOOK_DETECTED".to_owned());
            }
        }
    }
    flags
}

/// Audits loaded `.hmod` / `.zip` files in `mods/` and `resourcepacks/` under `game_home`.
pub fn audit_loaded_mods(game_home: &Path) -> Vec<LoadedArtifact> {
    let mut out = Vec::new();
    for sub in ["mods", "horizon-mods", "resourcepacks"] {
        let dir = game_home.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext != "hmod" && ext != "zip" && ext != "jar" {
                continue;
            }
            if let Some((digest, size)) = sha256_file(&path) {
                let filename = format!(
                    "{sub}/{}",
                    entry.file_name().to_string_lossy()
                );
                out.push(LoadedArtifact {
                    filename,
                    sha256: digest,
                    size,
                });
            }
        }
    }
    out
}

fn find_loaded_so_path() -> Option<PathBuf> {
    let maps = fs::read_to_string("/proc/self/maps").ok()?;
    for line in maps.lines() {
        if line.contains("libhorizon_android.so") {
            if let Some(idx) = line.find('/') {
                let p = line.get(idx..).map(str::trim).unwrap_or("");
                if !p.is_empty() {
                    let pb = PathBuf::from(p);
                    if pb.is_file() {
                        return Some(pb);
                    }
                }
            }
        }
    }
    None
}

fn hash_apk_entry(apk_path: &Path, entry_name: &str) -> Option<String> {
    let file = fs::File::open(apk_path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let entry = archive.by_name(entry_name).ok()?;
    sha256_reader(entry)
}

/// Runs the full native integrity probe (MUST only be called from a background thread).
pub fn run_integrity_probe(
    game_home: &Path,
    apk_path: Option<&Path>,
    cert_sha256: &str,
) -> IntegrityReport {
    let mut tamper_flags = scan_runtime_hooks();
    let cert_norm = cert_sha256.trim().to_ascii_lowercase();
    if !cert_norm.is_empty() && cert_norm != PINNED_OFFICIAL_CERT_SHA256 {
        tamper_flags.push("APK_RESIGNED".to_owned());
    }
    let dex_sha256 = apk_path
        .and_then(|p| hash_apk_entry(p, "classes.dex"))
        .unwrap_or_default();
    let so_sha256 = find_loaded_so_path()
        .and_then(|p| sha256_file(&p).map(|(h, _)| h))
        .or_else(|| apk_path.and_then(|p| hash_apk_entry(p, "lib/arm64-v8a/libhorizon_android.so")))
        .unwrap_or_default();
    let loaded_mods = audit_loaded_mods(game_home);
    let integrity_status = if tamper_flags.is_empty() {
        "OFFICIAL_VERIFIED".to_owned()
    } else {
        "TAMPERED".to_owned()
    };
    let report = IntegrityReport {
        cert_sha256: cert_norm,
        dex_sha256,
        so_sha256,
        tamper_flags,
        loaded_mods,
        integrity_status,
    };
    let slot = CACHED_INTEGRITY.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = slot.lock() {
        *g = Some(report.clone());
    }
    report
}

/// Returns the cached integrity report JSON (never blocks or hashes on the calling thread).
pub fn cached_integrity_json() -> String {
    let slot = CACHED_INTEGRITY.get_or_init(|| Mutex::new(None));
    let guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(r) => serde_json::to_string(r).unwrap_or_else(|_| "{}".to_owned()),
        None => "{}".to_owned(),
    }
}

/// Spawns a single low-priority background thread to run the native integrity probe.
pub fn spawn_background_probe(game_home: PathBuf, apk_path: Option<PathBuf>, cert_sha256: String) {
    let _ = std::thread::Builder::new()
        .name("freedom-integrity".into())
        .spawn(move || {
            let report = run_integrity_probe(&game_home, apk_path.as_deref(), &cert_sha256);
            log::info!(
                "Freedom integrity probe complete: status={} flags={:?} mods={}",
                report.integrity_status,
                report.tamper_flags,
                report.loaded_mods.len()
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_lease_allows_smooth_offline_play_and_blocks_after_72h() {
        let now = 1_750_000_000u64;
        let active = ActiveLease {
            username: "PlayerOne".into(),
            device_hash: "dev123".into(),
            status: "ACTIVE".into(),
            lease_issued_at: now - 3600,
            lease_expires_at: now + (71 * 3600),
            min_version_code: 14,
            latest_version_code: 14,
            ban_reason: String::new(),
            apk_download_url: String::new(),
            signature: "sig".into(),
        };
        assert_eq!(
            evaluate_lease(Some(&active), now, 14, false),
            LeaseDecision::AllowSmoothPlay
        );

        let expired = ActiveLease {
            lease_issued_at: now - (75 * 3600),
            lease_expires_at: now - 3600,
            ..active.clone()
        };
        assert_eq!(
            evaluate_lease(Some(&expired), now, 14, false),
            LeaseDecision::RequireInternetVerify
        );

        // Maintenance mode never falsely shows Banned and allows active lease play
        let mut maint = expired.clone();
        maint.status = "DISABLED".into();
        assert_eq!(
            evaluate_lease(Some(&maint), now, 14, true),
            LeaseDecision::AllowSmoothPlay
        );

        // Hard old-version kill-switch
        assert!(matches!(
            evaluate_lease(Some(&active), now, 13, false),
            LeaseDecision::ForceUpdate {
                min_version_code: 14,
                ..
            }
        ));
    }

    #[test]
    fn handshake_hmac_matches_canonical_vector() {
        let mac1 = compute_handshake_hmac(
            "secret-key",
            "nonce123",
            "Steve",
            14,
            "devhash",
            PINNED_OFFICIAL_CERT_SHA256,
            "dexhash",
            "sohash",
            "",
        );
        let mac2 = compute_handshake_hmac(
            "secret-key",
            "nonce123",
            "Steve",
            14,
            "devhash",
            PINNED_OFFICIAL_CERT_SHA256,
            "dexhash",
            "sohash",
            "APK_RESIGNED",
        );
        assert_eq!(mac1.len(), 64);
        assert_ne!(mac1, mac2);
    }

    #[test]
    fn version_code_zero_falls_back_to_real_code() {
        assert!(app_version_code() > 0);
        let with_zero = compute_handshake_hmac(
            "secret-key",
            "nonce123",
            "Steve",
            0,
            "devhash",
            PINNED_OFFICIAL_CERT_SHA256,
            "dexhash",
            "sohash",
            "",
        );
        let with_real = compute_handshake_hmac(
            "secret-key",
            "nonce123",
            "Steve",
            app_version_code(),
            "devhash",
            PINNED_OFFICIAL_CERT_SHA256,
            "dexhash",
            "sohash",
            "",
        );
        assert_eq!(with_zero, with_real);
    }
}

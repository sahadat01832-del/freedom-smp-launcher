//! Remote PC self-update: HTTPS download, SHA-256 verification, safe archive
//! extraction, and a detached swap script that replaces the install after exit.

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

const MAX_UPDATE_BYTES: u64 = 500 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStage {
    Connecting,
    Downloading,
    Verifying,
    Extracting,
    Restarting,
}

impl UpdateStage {
    pub fn label(self) -> &'static str {
        match self {
            UpdateStage::Connecting => "Connecting to update server...",
            UpdateStage::Downloading => "Downloading update...",
            UpdateStage::Verifying => "Verifying SHA-256 checksum...",
            UpdateStage::Extracting => "Extracting launcher files...",
            UpdateStage::Restarting => "Restarting into new version...",
        }
    }
}

#[derive(Clone, Debug)]
pub struct UpdateProgress {
    pub stage: UpdateStage,
    pub downloaded: u64,
    pub total: u64,
}

#[derive(Clone, Debug)]
pub struct PreparedUpdate {
    pub stage_root: PathBuf,
    pub package_dir: PathBuf,
    pub exe_name: String,
    pub version: String,
}

fn download_to_file(
    url: &str,
    expected_sha256: &str,
    dest: &Path,
    on_progress: &mut dyn FnMut(UpdateProgress),
) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Update URL must use HTTPS".to_owned());
    }
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Update SHA-256 checksum is missing or invalid".to_owned());
    }
    on_progress(UpdateProgress {
        stage: UpdateStage::Connecting,
        downloaded: 0,
        total: 0,
    });
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(30))
        .build();
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("Update download failed: {e}"))?;
    let content_len = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    if content_len > MAX_UPDATE_BYTES {
        return Err("Update archive is larger than 500 MB".to_owned());
    }
    let mut reader = resp.into_reader().take(MAX_UPDATE_BYTES + 1);
    let mut out = File::create(dest).map_err(|e| format!("Could not save update: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    let mut last_emit = std::time::Instant::now();
    on_progress(UpdateProgress {
        stage: UpdateStage::Downloading,
        downloaded: 0,
        total: content_len,
    });
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Update download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_UPDATE_BYTES {
            return Err("Update archive is larger than 500 MB".to_owned());
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])
            .map_err(|e| format!("Could not write update: {e}"))?;
        if last_emit.elapsed() >= Duration::from_millis(80)
            || (content_len > 0 && total >= content_len)
        {
            last_emit = std::time::Instant::now();
            on_progress(UpdateProgress {
                stage: UpdateStage::Downloading,
                downloaded: total,
                total: content_len,
            });
        }
    }
    out.flush().ok();
    if total == 0 {
        return Err("Update download was empty".to_owned());
    }
    on_progress(UpdateProgress {
        stage: UpdateStage::Verifying,
        downloaded: total,
        total: if content_len > 0 { content_len } else { total },
    });
    let actual = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if actual != expected {
        return Err(format!(
            "Update checksum mismatch (expected {}, got {})",
            &expected[..expected.len().min(12)],
            &actual[..12]
        ));
    }
    Ok(())
}

fn safe_relative(path: &str) -> Option<PathBuf> {
    let normal = path.replace('\\', "/");
    let mut out = PathBuf::new();
    for part in normal.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return None;
        }
        out.push(part);
    }
    if out.components().all(|c| matches!(c, Component::Normal(_))) && !out.as_os_str().is_empty() {
        Some(out)
    } else {
        None
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if mode & 0o777 != 0 {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o777));
    }
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

fn extract_zip(archive: &Path, out_dir: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("Could not open update ZIP: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Invalid update ZIP: {e}"))?;
    if zip.len() > 50_000 {
        return Err("Update ZIP has too many entries".to_owned());
    }
    let mut extracted_bytes: u64 = 0;
    const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("Corrupt update ZIP entry: {e}"))?;
        let Some(name) = entry.enclosed_name() else {
            return Err("Update ZIP contains an unsafe path".to_owned());
        };
        let raw = entry.name().unwrap_or_default().replace('\\', "/");
        let mode = entry.unix_mode().unwrap_or(0o644);
        // Skip symlinks and special files.
        if mode & 0o170000 == 0o120000 {
            continue;
        }
        let dest = out_dir.join(&name);
        if raw.ends_with('/') || entry.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| format!("Update extract failed: {e}"))?;
            continue;
        }
        extracted_bytes = extracted_bytes.saturating_add(entry.size());
        if extracted_bytes > MAX_EXTRACTED_BYTES {
            return Err("Update archive expands beyond the 2 GB safety limit".to_owned());
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Update extract failed: {e}"))?;
        }
        let mut out =
            File::create(&dest).map_err(|e| format!("Update extract failed: {e}"))?;
        io::copy(&mut entry, &mut out).map_err(|e| format!("Update extract failed: {e}"))?;
        set_mode(&dest, mode);
    }
    Ok(())
}

fn tar_octal(field: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(field).ok()?.trim_matches(|c: char| c == '\0' || c == ' ');
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

fn extract_tar_gz(archive: &Path, out_dir: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|e| format!("Could not open update archive: {e}"))?;
    let mut tar = GzDecoder::new(file);
    let mut header = [0u8; 512];
    loop {
        match tar.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("Invalid update archive: {e}")),
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let cstr = |start: usize, len: usize| -> String {
            let slice = &header[start..start + len];
            let end = slice.iter().position(|&b| b == 0).unwrap_or(len);
            String::from_utf8_lossy(&slice[..end]).into_owned()
        };
        let mut name = cstr(0, 100);
        let prefix = cstr(345, 155);
        if !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        let size = tar_octal(&header[124..136]).ok_or("Invalid tar entry size")?;
        let typeflag = header[156];
        let padded = size.div_ceil(512) * 512;
        // GNU long-name / pax metadata blocks are skipped; release paths are short.
        if matches!(typeflag, b'L' | b'K' | b'x' | b'g') {
            io::copy(&mut (&mut tar).take(padded), &mut io::sink())
                .map_err(|e| format!("Update extract failed: {e}"))?;
            continue;
        }
        let Some(rel) = safe_relative(&name) else {
            return Err("Update archive contains an unsafe path".to_owned());
        };
        let dest = out_dir.join(&rel);
        if typeflag == b'5' {
            fs::create_dir_all(&dest).map_err(|e| format!("Update extract failed: {e}"))?;
            io::copy(&mut (&mut tar).take(padded), &mut io::sink())
                .map_err(|e| format!("Update extract failed: {e}"))?;
            continue;
        }
        if typeflag != b'0' && typeflag != 0 {
            io::copy(&mut (&mut tar).take(padded), &mut io::sink())
                .map_err(|e| format!("Update extract failed: {e}"))?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Update extract failed: {e}"))?;
        }
        let mut out = File::create(&dest).map_err(|e| format!("Update extract failed: {e}"))?;
        io::copy(&mut (&mut tar).take(size), &mut out)
            .map_err(|e| format!("Update extract failed: {e}"))?;
        let skip = padded.saturating_sub(size);
        io::copy(&mut (&mut tar).take(skip), &mut io::sink())
            .map_err(|e| format!("Update extract failed: {e}"))?;
        #[cfg(unix)]
        {
            let mode = tar_octal(&header[100..108]).unwrap_or(0o644) as u32;
            set_mode(&dest, mode);
        }
    }
    Ok(())
}

fn find_launcher_exe(dir: &Path, depth: usize) -> Option<PathBuf> {
    if depth > 4 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            subdirs.push(p);
        } else if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name.eq_ignore_ascii_case("Freedom-SMP-Launcher")
                || name.eq_ignore_ascii_case("Freedom-SMP-Launcher.exe")
                || name.eq_ignore_ascii_case("horizon-client")
                || name.eq_ignore_ascii_case("horizon-client.exe")
            {
                return Some(p);
            }
        }
    }
    subdirs.sort();
    for d in subdirs {
        if let Some(found) = find_launcher_exe(&d, depth + 1) {
            return Some(found);
        }
    }
    None
}

/// Downloads, verifies and extracts a release archive into a staging folder.
pub fn prepare_update(url: &str, expected_sha256: &str, version: &str) -> Result<PreparedUpdate, String> {
    let mut noop = |_| {};
    prepare_update_with_progress(url, expected_sha256, version, &mut noop)
}

/// Same as [`prepare_update`], reporting live download/verify/extract progress.
pub fn prepare_update_with_progress(
    url: &str,
    expected_sha256: &str,
    version: &str,
    on_progress: &mut dyn FnMut(UpdateProgress),
) -> Result<PreparedUpdate, String> {
    let root = super::shared_pc_data_root()
        .unwrap_or_else(std::env::temp_dir)
        .join("updates");
    let _ = fs::create_dir_all(&root);
    let safe_ver: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let stage_root = root.join(format!(
        "v{}-{}",
        if safe_ver.is_empty() { "new" } else { &safe_ver },
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&stage_root);
    fs::create_dir_all(&stage_root).map_err(|e| format!("Could not create update folder: {e}"))?;

    let lower = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    let ext = if lower.ends_with(".zip") {
        "zip"
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        "tar.gz"
    } else {
        return Err("Unsupported update archive type (need .zip or .tar.gz)".to_owned());
    };
    let archive = stage_root.join(format!("download.{ext}"));
    if let Err(e) = download_to_file(url, expected_sha256, &archive, on_progress) {
        let _ = fs::remove_dir_all(&stage_root);
        return Err(e);
    }
    on_progress(UpdateProgress {
        stage: UpdateStage::Extracting,
        downloaded: 0,
        total: 0,
    });
    let out_dir = stage_root.join("extracted");
    let extracted = if ext == "zip" {
        extract_zip(&archive, &out_dir)
    } else {
        extract_tar_gz(&archive, &out_dir)
    };
    let _ = fs::remove_file(&archive);
    if let Err(e) = extracted {
        let _ = fs::remove_dir_all(&stage_root);
        return Err(e);
    }
    let Some(exe) = find_launcher_exe(&out_dir, 0) else {
        let _ = fs::remove_dir_all(&stage_root);
        return Err("Update archive did not contain Freedom-SMP-Launcher".to_owned());
    };
    let package_dir = exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| out_dir.clone());
    let exe_name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Freedom-SMP-Launcher")
        .to_owned();
    Ok(PreparedUpdate {
        stage_root,
        package_dir,
        exe_name,
        version: safe_ver,
    })
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Spawns a detached helper that waits for this process to exit, copies the
/// staged release over the current install folder, and starts the new launcher.
pub fn launch_swap_and_restart(update: &PreparedUpdate) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    let install_dir = current
        .parent()
        .ok_or("Launcher has no install folder")?
        .to_path_buf();
    let pid = std::process::id();
    let tmp = std::env::temp_dir();

    #[cfg(unix)]
    {
        let script_path = tmp.join(format!("freedom-smp-update-{pid}.sh"));
        let staged = &update.package_dir;
        let dest_exe = install_dir.join(&update.exe_name);
        let script = format!(
            "#!/bin/sh\n\
             while kill -0 {pid} 2>/dev/null; do sleep 0.2; done\n\
             mkdir -p {install}\n\
             cp -a {src}/. {install}/ || exit 1\n\
             chmod +x {exe} 2>/dev/null\n\
             cd {install} && {exe} >/dev/null 2>&1 < /dev/null &\n\
             rm -rf {stage} {script}\n",
            install = sh_quote(&install_dir.to_string_lossy()),
            src = sh_quote(&staged.to_string_lossy()),
            exe = sh_quote(&dest_exe.to_string_lossy()),
            stage = sh_quote(&update.stage_root.to_string_lossy()),
            script = sh_quote(&script_path.to_string_lossy()),
        );
        fs::write(&script_path, script).map_err(|e| format!("Could not write updater: {e}"))?;
        std::process::Command::new("sh")
            .arg(&script_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not start updater: {e}"))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        let script_path = tmp.join(format!("freedom-smp-update-{pid}.cmd"));
        let staged = &update.package_dir;
        let dest_exe = install_dir.join(&update.exe_name);
        let script = format!(
            "@echo off\r\n\
             :wait\r\n\
             tasklist /FI \"PID eq {pid}\" 2>NUL | find \"{pid}\" >NUL\r\n\
             if not errorlevel 1 (\r\n\
               ping -n 1 127.0.0.1 >NUL\r\n\
               goto wait\r\n\
             )\r\n\
             xcopy /E /I /Y /Q \"{src}\\*\" \"{install}\\\" >NUL\r\n\
             start \"\" /D \"{install}\" \"{exe}\"\r\n\
             rmdir /S /Q \"{stage}\" 2>NUL\r\n\
             del \"%~f0\" 2>NUL\r\n",
            src = staged.display(),
            install = install_dir.display(),
            exe = dest_exe.display(),
            stage = update.stage_root.display(),
        );
        fs::write(&script_path, script).map_err(|e| format!("Could not write updater: {e}"))?;
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script_arg = script_path.to_string_lossy().into_owned();
        std::process::Command::new("cmd")
            .args(["/C", script_arg.as_str()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Could not start updater: {e}"))?;
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (update, pid, tmp);
        Err("Automatic update is not supported on this OS".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    fn tar_header(name: &str, size: usize) -> [u8; 512] {
        let mut h = [0u8; 512];
        let n = name.as_bytes();
        h[..n.len()].copy_from_slice(n);
        let mode = b"0000644\0";
        h[100..108].copy_from_slice(mode);
        let size_txt = format!("{:011o}\0", size);
        h[124..136].copy_from_slice(size_txt.as_bytes());
        h[156] = b'0';
        h[257..263].copy_from_slice(b"ustar\0");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        let ck = format!("{:06o}\0 ", sum);
        h[148..156].copy_from_slice(ck.as_bytes());
        h
    }

    #[test]
    fn extracts_release_tar_and_finds_launcher() {
        let mut tar = Vec::new();
        let dir = "Freedom-SMP-Launcher-v9.9.9-linux-x64";
        for (name, data) in [
            (format!("{dir}/Freedom-SMP-Launcher"), b"#!/bin/sh\necho ok\n".to_vec()),
            (format!("{dir}/assets/shaderpacks/catalog.json"), b"{}".to_vec()),
        ] {
            tar.extend_from_slice(&tar_header(&name, data.len()));
            tar.extend_from_slice(&data);
            let pad = (512 - data.len() % 512) % 512;
            tar.extend(std::iter::repeat_n(0u8, pad));
        }
        tar.extend_from_slice(&[0u8; 1024]);
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&tar).unwrap();
        let gz = enc.finish().unwrap();

        let root = std::env::temp_dir().join(format!("freedom-updater-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("update.tar.gz");
        fs::write(&archive, gz).unwrap();
        let out = root.join("out");
        extract_tar_gz(&archive, &out).unwrap();
        let exe = find_launcher_exe(&out, 0).expect("launcher exe");
        assert!(exe.ends_with("Freedom-SMP-Launcher"));
        let pkg = exe.parent().unwrap();
        assert!(pkg.join("assets/shaderpacks/catalog.json").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_unsafe_archive_paths() {
        assert!(safe_relative("../evil").is_none());
        assert!(safe_relative("/etc/passwd").is_none());
        assert!(safe_relative("pkg/Freedom-SMP-Launcher").is_some());
    }
}


//! Background network clients for Freedom SMP PC Edition:
//! 1. Remote `config.json` updater (`pc_version`, Windows/Linux/macOS x64+ARM64 URLs, SHA-256).
//! 2. Signed chunked `FSMP` v1 UDP `OP_API_PROXY (0x07)` client matching
//!    `FreedomSecurityUdpClient.java` (zero extra server ports over Playit.gg UDP).
//! 3. Freedom SMP Economy, Shop, Pay, Trade, TPA, Status & Skin sync calls.
//! 4. Standard Minecraft TCP Server List Ping fallback for live player count + ping ms.

use super::{
    CONFIG_JSON_URL, DEFAULT_HANDSHAKE_SECRET, DEFAULT_SERVER_HOST, DEFAULT_SERVER_PORT,
    LAUNCHER_VERSION,
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

type HmacSha256 = Hmac<Sha256>;

const MAGIC: [u8; 4] = *b"FSMP";
const VERSION: u8 = 0x01;
const OP_CHECKIN: u8 = 0x02;
const OP_ACTIVITY: u8 = 0x03;
const OP_PLAYTIME: u8 = 0x06;
const OP_API_PROXY: u8 = 0x07;
const OP_ERROR: u8 = 0xFF;
const MAX_PENDING_CRASH_REPORTS: usize = 8;
const MAX_CRASH_LOG_CHARS: usize = 12_000;
const PROXY_SUB_REQ_CHUNK: u8 = 0x01;
const PROXY_SUB_RESP_CHUNK: u8 = 0x02;
const PROXY_SUB_REQ_RESEND: u8 = 0x03;
const PROXY_SUB_REQ_ACK: u8 = 0x04;
const PROXY_FLAG_GZIP: u8 = 0x01;
const HEADER_SIZE: usize = 12;
const HMAC_SIZE: usize = 16;
const PROXY_CHUNK_HEADER_LEN: usize = 10;
const MAX_PAYLOAD_BYTES: usize = 1150;
const PROXY_MAX_CHUNK_DATA: usize = MAX_PAYLOAD_BYTES - PROXY_CHUNK_HEADER_LEN;
const PROXY_MAX_CHUNKS: usize = 128;
const PROXY_MAX_COMPRESSED_BYTES: usize = 131_072;
const PROXY_MAX_RAW_BYTES: usize = 262_144;
const MAX_FRAME_BYTES: usize = HEADER_SIZE + MAX_PAYLOAD_BYTES + HMAC_SIZE;

static REQ_SEQ: AtomicU32 = AtomicU32::new(1);

fn next_req_id() -> u32 {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    REQ_SEQ.fetch_add(1, Ordering::Relaxed) ^ ts
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RemotePcConfig {
    pub pc_version: String,
    pub pc_windows_url: String,
    pub pc_linux_url: String,
    pub pc_windows_sha256: String,
    pub pc_linux_sha256: String,
    pub pc_macos_arm64_url: String,
    pub pc_macos_arm64_sha256: String,
    pub pc_macos_x64_url: String,
    pub pc_macos_x64_sha256: String,
    pub pc_linux_arm64_url: String,
    pub pc_linux_arm64_sha256: String,
    pub pc_windows_arm64_url: String,
    pub pc_windows_arm64_sha256: String,
    pub pc_changelog: String,
    pub maintenance: bool,
    pub maintenance_message: String,
    pub announcement: String,
    pub voice_host: String,
    pub voice_port: u16,
    pub security_udp_host: String,
    pub security_udp_port: u16,
    pub server_host: String,
    pub server_port: u16,
    pub update_available: bool,
    pub kill_switch: bool,
    pub kill_switch_message: String,
    pub force_update: bool,
}

impl RemotePcConfig {
    /// The update archive (URL, SHA-256) for the running OS and CPU architecture.
    /// Existing x64 fields are used when present; new platform URLs can be set in
    /// `config.json`, or are derived from the official release naming pattern.
    pub fn platform_update_asset(&self) -> Option<(String, String)> {
        let ver = self
            .pc_version
            .trim()
            .trim_start_matches("pc-v")
            .trim_start_matches('v');
        if ver.is_empty() {
            return None;
        }
        let derived = |tag: &str, ext: &str| {
            format!(
                "https://github.com/sahadat01832-del/freedom-smp-config/releases/download/v{ver}/Freedom-SMP-Launcher-v{ver}-{tag}.{ext}"
            )
        };
        let pick = |configured_url: &str, configured_sha: &str, tag: &str, ext: &str| {
            let url = if configured_url.trim().is_empty() {
                derived(tag, ext)
            } else {
                configured_url.trim().to_owned()
            };
            Some((url, configured_sha.trim().to_owned()))
        };
        #[cfg(target_os = "windows")]
        {
            if cfg!(target_arch = "aarch64") {
                pick(
                    &self.pc_windows_arm64_url,
                    &self.pc_windows_arm64_sha256,
                    "windows-arm64",
                    "zip",
                )
            } else {
                pick(
                    &self.pc_windows_url,
                    &self.pc_windows_sha256,
                    "windows-x64",
                    "zip",
                )
            }
        }
        #[cfg(target_os = "macos")]
        {
            if cfg!(target_arch = "aarch64") {
                pick(
                    &self.pc_macos_arm64_url,
                    &self.pc_macos_arm64_sha256,
                    "macos-arm64",
                    "tar.gz",
                )
            } else {
                pick(
                    &self.pc_macos_x64_url,
                    &self.pc_macos_x64_sha256,
                    "macos-x64",
                    "tar.gz",
                )
            }
        }
        #[cfg(target_os = "linux")]
        {
            if cfg!(target_arch = "aarch64") {
                pick(
                    &self.pc_linux_arm64_url,
                    &self.pc_linux_arm64_sha256,
                    "linux-arm64",
                    "tar.gz",
                )
            } else {
                pick(
                    &self.pc_linux_url,
                    &self.pc_linux_sha256,
                    "linux-x64",
                    "tar.gz",
                )
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            None
        }
    }

    /// Human-readable platform tag used by release archives.
    pub fn platform_tag() -> &'static str {
        #[cfg(target_os = "windows")]
        {
            if cfg!(target_arch = "aarch64") {
                return "windows-arm64";
            }
            return "windows-x64";
        }
        #[cfg(target_os = "macos")]
        {
            if cfg!(target_arch = "aarch64") {
                return "macos-arm64";
            }
            return "macos-x64";
        }
        #[cfg(target_os = "linux")]
        {
            if cfg!(target_arch = "aarch64") {
                return "linux-arm64";
            }
            return "linux-x64";
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            "unknown"
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ServerLiveStatus {
    pub online: bool,
    pub ping_ms: i32,
    pub players_online: i32,
    pub max_players: i32,
    pub tps: f32,
    pub source: &'static str,
}

#[derive(Clone, Debug, Default)]
pub struct ShopCatalogItem {
    pub id: u16,
    pub item_key: String,
    pub name: String,
    pub category: String,
    pub qty: u32,
    pub buy_price: i64,
    pub sell_price: i64,
    pub unit_buy: i64,
    pub unit_sell: i64,
}

#[derive(Clone, Debug, Default)]
pub struct OnlinePlayer {
    pub username: String,
    pub team: String,
    pub ping_ms: i32,
    pub dimension: String,
}

#[derive(Clone, Debug, Default)]
pub struct EconomyApiResult {
    pub ok: bool,
    pub message: String,
    pub balance: Option<i64>,
}

/// Session token returned by the hub's `/api/security/checkin` reply. Economy
/// mutating routes require it; it is signed with the hub's active handshake secret.
static PC_SESSION_TOKEN: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));

fn store_session_token_from_checkin(body: &str) {
    if let Ok(val) = serde_json::from_str::<Value>(body) {
        if let Some(tok) = val.get("session_token").and_then(Value::as_str) {
            let clean = tok.trim();
            if !clean.is_empty() {
                if let Ok(mut guard) = PC_SESSION_TOKEN.lock() {
                    *guard = clean.to_owned();
                }
            }
        }
    }
}

/// Returns the hub-issued session token, or derives the same deterministic
/// HMAC token locally before the first check-in reply arrives.
fn pc_session_token(username: &str) -> String {
    if let Ok(guard) = PC_SESSION_TOKEN.lock() {
        if !guard.is_empty() {
            return guard.clone();
        }
    }
    let canonical = format!(
        "fsmp-session-v1|{}|{}",
        username.trim().to_ascii_lowercase(),
        pc_device_hash(username)
    );
    let mut mac = HmacSha256::new_from_slice(DEFAULT_HANDSHAKE_SECRET.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(canonical.as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Stable pseudonymous device identifier for PC (no hardware serial leaks, consistent per install).
pub fn pc_device_hash(username: &str) -> String {
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "freedom-pc".to_owned());
    let raw = format!("pc|{host}|{}|fsmp_device_salt_v1_2026", username.trim().to_ascii_lowercase());
    let digest = Sha256::digest(raw.as_bytes());
    let mut out = String::with_capacity(32);
    for b in &digest[..16] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn compare_semver(remote: &str, local: &str) -> bool {
    let parse = |s: &str| -> [u32; 3] {
        let mut out = [0u32; 3];
        let trimmed = s.trim().trim_start_matches("pc-v").trim_start_matches('v');
        for (i, part) in trimmed.split('.').take(3).enumerate() {
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            out[i] = digits.parse().unwrap_or(0);
        }
        out
    };
    parse(remote) > parse(local)
}

/// Fetches remote `config.json` for PC auto-update checks and live server/relay endpoints.
pub fn fetch_remote_config() -> Option<RemotePcConfig> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .build();
    let text = agent.get(CONFIG_JSON_URL).call().ok()?.into_string().ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    let pc_version = val
        .get("pc_version")
        .or_else(|| val.get("latest_pc_version"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut server_host = DEFAULT_SERVER_HOST.to_owned();
    let mut server_port = DEFAULT_SERVER_PORT;
    if let Some(arr) = val.get("servers").and_then(Value::as_array)
        && let Some(first) = arr.first()
    {
        if let Some(h) = first.get("host").and_then(Value::as_str) {
            server_host = h.to_owned();
        }
        if let Some(p) = first
            .get("port")
            .and_then(Value::as_u64)
            .filter(|&p| (1..=65535).contains(&p))
        {
            server_port = p as u16;
        }
    }
    let update_available = !pc_version.is_empty() && compare_semver(&pc_version, LAUNCHER_VERSION);
    Some(RemotePcConfig {
        update_available,
        pc_version,
        pc_windows_url: val
            .get("pc_windows_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_linux_url: val
            .get("pc_linux_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_windows_sha256: val
            .get("pc_windows_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_linux_sha256: val
            .get("pc_linux_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_macos_arm64_url: val
            .get("pc_macos_arm64_url")
            .or_else(|| val.get("pc_macos_url"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_macos_arm64_sha256: val
            .get("pc_macos_arm64_sha256")
            .or_else(|| val.get("pc_macos_sha256"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_macos_x64_url: val
            .get("pc_macos_x64_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_macos_x64_sha256: val
            .get("pc_macos_x64_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_linux_arm64_url: val
            .get("pc_linux_arm64_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_linux_arm64_sha256: val
            .get("pc_linux_arm64_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_windows_arm64_url: val
            .get("pc_windows_arm64_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_windows_arm64_sha256: val
            .get("pc_windows_arm64_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        pc_changelog: val
            .get("pc_changelog")
            .or_else(|| val.get("update_changelog"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        maintenance: val
            .get("maintenance")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        maintenance_message: val
            .get("maintenance_message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        announcement: val
            .get("announcement")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        voice_host: val
            .get("voice_host")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        voice_port: val
            .get("voice_port")
            .and_then(Value::as_u64)
            .filter(|&p| (1..=65535).contains(&p))
            .unwrap_or(0) as u16,
        security_udp_host: val
            .get("security_udp_host")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        security_udp_port: val
            .get("security_udp_port")
            .and_then(Value::as_u64)
            .filter(|&p| (1..=65535).contains(&p))
            .unwrap_or(0) as u16,
        server_host,
        server_port,
        kill_switch: val
            .get("kill_switch")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        kill_switch_message: val
            .get("kill_switch_message")
            .and_then(Value::as_str)
            .unwrap_or("This Freedom SMP version is disabled. Please update to the latest version.")
            .to_owned(),
        force_update: val
            .get("force_update")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn hmac16(data: &[u8], secret: &str) -> [u8; HMAC_SIZE] {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(data);
    let full = mac.finalize().into_bytes();
    let mut out = [0u8; HMAC_SIZE];
    out.copy_from_slice(&full[..HMAC_SIZE]);
    out
}

fn build_binary_frame(op_code: u8, req_id: u32, payload: &[u8], secret: &str) -> Option<Vec<u8>> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return None;
    }
    let body_len = HEADER_SIZE + payload.len();
    let mut frame = Vec::with_capacity(body_len + HMAC_SIZE);
    frame.extend_from_slice(&MAGIC);
    frame.push(VERSION);
    frame.push(op_code);
    frame.extend_from_slice(&req_id.to_be_bytes());
    frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    frame.extend_from_slice(payload);
    let tag = hmac16(&frame, secret);
    frame.extend_from_slice(&tag);
    Some(frame)
}

fn parse_verify_reply(packet: &[u8], expected_op: u8, expected_req: u32, secret: &str) -> Option<(u8, Vec<u8>)> {
    if packet.len() < HEADER_SIZE + HMAC_SIZE || packet.len() > MAX_FRAME_BYTES {
        return None;
    }
    if packet[0..4] != MAGIC || packet[4] != VERSION {
        return None;
    }
    let op = packet[5];
    if op != (expected_op | 0x80) && op != OP_ERROR {
        return None;
    }
    let req_id = u32::from_be_bytes([packet[6], packet[7], packet[8], packet[9]]);
    if req_id != expected_req {
        return None;
    }
    let plen = u16::from_be_bytes([packet[10], packet[11]]) as usize;
    if plen > MAX_PAYLOAD_BYTES || packet.len() != HEADER_SIZE + plen + HMAC_SIZE {
        return None;
    }
    let body_len = HEADER_SIZE + plen;
    let expected = hmac16(&packet[..body_len], secret);
    let got = &packet[body_len..body_len + HMAC_SIZE];
    // Constant-time equality fold.
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(got.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return None;
    }
    Some((op, packet[HEADER_SIZE..body_len].to_vec()))
}

fn gzip_bytes(raw: &[u8]) -> Option<Vec<u8>> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).ok()?;
    enc.finish().ok()
}

fn gunzip_bounded(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut dec = GzDecoder::new(data);
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = dec.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        if out.len() + n > limit {
            return None;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Some(out)
}

/// Resolves a host and returns all addresses with IPv4 first.
/// Playit.gg publishes both A and AAAA records while its UDP/TCP tunnels are IPv4;
/// using the first system address picked IPv6 on some Windows PCs and broke connections.
fn preferred_addrs(host: &str, port: u16) -> Vec<std::net::SocketAddr> {
    let mut addrs: Vec<std::net::SocketAddr> = (host.trim(), port)
        .to_socket_addrs()
        .map(|it| it.collect())
        .unwrap_or_default();
    addrs.sort_by_key(|a| u8::from(a.is_ipv6()));
    addrs.dedup();
    addrs
}

pub(crate) fn bind_udp_for_target(host: &str, port: u16) -> Option<(UdpSocket, std::net::SocketAddr)> {
    let addr = preferred_addrs(host, port).into_iter().next()?;
    let bind_addr = if addr.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
    let sock = UdpSocket::bind(bind_addr).ok()?;
    Some((sock, addr))
}

/// Sends a single small signed `FSMP` v1 request (`OP_CHECKIN`, `OP_ACTIVITY`, `OP_PLAYTIME`).
fn udp_send_simple_op(
    host: &str,
    port: u16,
    op_code: u8,
    payload: &Value,
    timeout: Duration,
) -> Option<String> {
    if host.trim().is_empty() || port == 0 {
        return None;
    }
    let body = payload.to_string();
    let frame = build_binary_frame(op_code, next_req_id(), body.as_bytes(), DEFAULT_HANDSHAKE_SECRET)?;
    let req_id = u32::from_be_bytes([frame[6], frame[7], frame[8], frame[9]]);
    let (sock, addr) = bind_udp_for_target(host, port)?;
    let mut recv_buf = vec![0u8; MAX_FRAME_BYTES + 64];
    let overall_deadline = Instant::now() + timeout.clamp(Duration::from_millis(1200), Duration::from_secs(8));
    for attempt in 0..2 {
        if Instant::now() >= overall_deadline {
            break;
        }
        let _ = sock.send_to(&frame, addr);
        let step_deadline = (Instant::now() + Duration::from_millis(1000 + attempt * 400)).min(overall_deadline);
        while Instant::now() < step_deadline {
            let rem = step_deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            let _ = sock.set_read_timeout(Some(rem));
            match sock.recv_from(&mut recv_buf) {
                Ok((n, src)) if src == addr => {
                    if let Some((op, bytes)) =
                        parse_verify_reply(&recv_buf[..n], op_code, req_id, DEFAULT_HANDSHAKE_SECRET)
                    {
                        if op == OP_ERROR {
                            return None;
                        }
                        return String::from_utf8(bytes).ok();
                    }
                }
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                    std::thread::sleep(Duration::from_millis(60));
                    break;
                }
                Err(_) => break,
            }
        }
    }
    None
}

/// Sends a signed chunked `FSMP` v1 `OP_API_PROXY` request over UDP.
pub fn udp_api_proxy(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    query: &str,
    body: &str,
    timeout: Duration,
) -> Option<(i64, String)> {
    let secret = DEFAULT_HANDSHAKE_SECRET;
    let env = json!({
        "m": method.to_ascii_uppercase(),
        "p": path,
        "q": query,
        "b": body,
    })
    .to_string();
    let raw = env.as_bytes();
    if raw.len() > PROXY_MAX_RAW_BYTES {
        return None;
    }
    let gz = if raw.len() > 200 { gzip_bytes(raw) } else { None };
    let (use_gz, payload) = match gz {
        Some(g) if g.len() < raw.len() => (true, g),
        _ => (false, raw.to_vec()),
    };
    if payload.len() > PROXY_MAX_COMPRESSED_BYTES {
        return None;
    }
    let total = payload.len().div_ceil(PROXY_MAX_CHUNK_DATA);
    if total == 0 || total > PROXY_MAX_CHUNKS {
        return None;
    }
    let req_id = next_req_id();
    let flags = u8::from(use_gz) * PROXY_FLAG_GZIP;
    let mut req_frames = Vec::with_capacity(total);
    for i in 0..total {
        let start = i * PROXY_MAX_CHUNK_DATA;
        let end = (start + PROXY_MAX_CHUNK_DATA).min(payload.len());
        let mut p = Vec::with_capacity(PROXY_CHUNK_HEADER_LEN + (end - start));
        p.push(PROXY_SUB_REQ_CHUNK);
        p.push(flags);
        p.extend_from_slice(&(i as u16).to_be_bytes());
        p.extend_from_slice(&(total as u16).to_be_bytes());
        p.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        p.extend_from_slice(&payload[start..end]);
        req_frames.push(build_binary_frame(OP_API_PROXY, req_id, &p, secret)?);
    }

    let (sock, addr) = bind_udp_for_target(host, port)?;
    let overall_deadline = Instant::now() + timeout.clamp(Duration::from_millis(1800), Duration::from_secs(15));
    let mut recv_buf = vec![0u8; MAX_FRAME_BYTES + 64];

    let mut resp_chunks: Vec<Option<Vec<u8>>> = Vec::new();
    let mut resp_total = 0usize;
    let mut resp_len = 0usize;
    let mut resp_flags = 0u8;
    let mut resp_got = 0usize;
    let mut acked = vec![false; total];

    let ingest = |bf: &[u8],
                  resp_chunks: &mut Vec<Option<Vec<u8>>>,
                  resp_total: &mut usize,
                  resp_len: &mut usize,
                  resp_flags: &mut u8,
                  resp_got: &mut usize| {
        if bf.len() <= PROXY_CHUNK_HEADER_LEN || bf[0] != PROXY_SUB_RESP_CHUNK {
            return;
        }
        let ci = u16::from_be_bytes([bf[2], bf[3]]) as usize;
        let ct = u16::from_be_bytes([bf[4], bf[5]]) as usize;
        let tl = u32::from_be_bytes([bf[6], bf[7], bf[8], bf[9]]) as usize;
        if ct == 0 || ct > PROXY_MAX_CHUNKS || tl == 0 || tl > PROXY_MAX_COMPRESSED_BYTES || ci >= ct {
            return;
        }
        if *resp_total == 0 {
            *resp_chunks = vec![None; ct];
            *resp_total = ct;
            *resp_len = tl;
            *resp_flags = bf[1];
        }
        if *resp_total == ct && *resp_len == tl && resp_chunks[ci].is_none() {
            resp_chunks[ci] = Some(bf[PROXY_CHUNK_HEADER_LEN..].to_vec());
            *resp_got += 1;
        }
    };

    if total > 1 {
        for i in 0..total {
            if Instant::now() >= overall_deadline {
                return None;
            }
            let mut done = acked[i] || resp_total > 0;
            for attempt in 0..3 {
                if done {
                    break;
                }
                let _ = sock.send_to(&req_frames[i], addr);
                let wait = Duration::from_millis((400u64 << attempt).min(1200));
                let step_deadline = (Instant::now() + wait).min(overall_deadline);
                while Instant::now() < step_deadline {
                    let rem = step_deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    let _ = sock.set_read_timeout(Some(rem));
                    let Ok((n, _)) = sock.recv_from(&mut recv_buf) else {
                        break;
                    };
                    let Some((op, bf)) = parse_verify_reply(&recv_buf[..n], OP_API_PROXY, req_id, secret) else {
                        continue;
                    };
                    if op == OP_ERROR || bf.len() < 2 {
                        return None;
                    }
                    if bf[0] == PROXY_SUB_REQ_ACK && bf.len() >= 6 {
                        let a_idx = u16::from_be_bytes([bf[2], bf[3]]) as usize;
                        if a_idx < total {
                            acked[a_idx] = true;
                        }
                        if a_idx == i {
                            done = true;
                            break;
                        }
                    } else if bf[0] == PROXY_SUB_RESP_CHUNK {
                        ingest(&bf, &mut resp_chunks, &mut resp_total, &mut resp_len, &mut resp_flags, &mut resp_got);
                        // Keep uploading remaining request chunks unless server already finished responding.
                        if resp_total > 0 && resp_got >= resp_total {
                            done = true;
                            break;
                        }
                    }
                }
            }
            if !done {
                return None;
            }
            if resp_total > 0 && resp_got >= resp_total {
                break;
            }
        }
    } else {
        let _ = sock.send_to(&req_frames[0], addr);
    }

    for round in 0..4 {
        if (resp_total > 0 && resp_got >= resp_total) || Instant::now() >= overall_deadline {
            break;
        }
        if round > 0 {
            if resp_total == 0 {
                for (i, frame) in req_frames.iter().enumerate() {
                    if !acked[i] {
                        let _ = sock.send_to(frame, addr);
                    }
                }
            } else {
                let missing: Vec<usize> = resp_chunks
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| p.is_none().then_some(i))
                    .take(64)
                    .collect();
                if !missing.is_empty() {
                    let mut pull = Vec::with_capacity(2 + missing.len() * 2);
                    pull.push(PROXY_SUB_REQ_RESEND);
                    pull.push(missing.len() as u8);
                    for i in missing {
                        pull.extend_from_slice(&(i as u16).to_be_bytes());
                    }
                    if let Some(frame) = build_binary_frame(OP_API_PROXY, req_id, &pull, secret) {
                        let _ = sock.send_to(&frame, addr);
                    }
                }
            }
        }
        let idle = if resp_total == 0 {
            Duration::from_millis(800 + round * 250)
        } else {
            Duration::from_millis(500)
        };
        let deadline = (Instant::now() + idle).min(overall_deadline);
        while (resp_total == 0 || resp_got < resp_total) && Instant::now() < deadline {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            let _ = sock.set_read_timeout(Some(rem));
            let (n, src) = match sock.recv_from(&mut recv_buf) {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(_) => break,
            };
            if src != addr {
                continue;
            }
            let Some((op, bf)) = parse_verify_reply(&recv_buf[..n], OP_API_PROXY, req_id, secret) else {
                continue;
            };
            if op == OP_ERROR {
                return None;
            }
            ingest(&bf, &mut resp_chunks, &mut resp_total, &mut resp_len, &mut resp_flags, &mut resp_got);
        }
    }

    if resp_total == 0 || resp_got < resp_total || resp_len == 0 {
        return None;
    }
    let mut joined = Vec::with_capacity(resp_len);
    for part in resp_chunks {
        joined.extend_from_slice(&part?);
    }
    if joined.len() != resp_len {
        return None;
    }
    let plain = if (resp_flags & PROXY_FLAG_GZIP) != 0 {
        gunzip_bounded(&joined, PROXY_MAX_RAW_BYTES)?
    } else {
        joined
    };
    let obj: Value = serde_json::from_slice(&plain).ok()?;
    Some((
        obj.get("s").and_then(Value::as_i64).unwrap_or(200),
        obj.get("b").and_then(Value::as_str).unwrap_or("").to_owned(),
    ))
}

fn write_varint(buf: &mut Vec<u8>, mut v: i32) {
    loop {
        let mut temp = (v & 0x7F) as u8;
        v = ((v as u32) >> 7) as i32;
        if v != 0 {
            temp |= 0x80;
        }
        buf.push(temp);
        if v == 0 {
            break;
        }
    }
}

fn read_varint<R: Read>(r: &mut R) -> Option<i32> {
    let mut num_read = 0u32;
    let mut result = 0i32;
    loop {
        if num_read >= 5 {
            return None;
        }
        let mut b = [0u8; 1];
        r.read_exact(&mut b).ok()?;
        let val = (b[0] & 0x7F) as i32;
        result |= val << (7 * num_read);
        num_read += 1;
        if (b[0] & 0x80) == 0 {
            break;
        }
    }
    Some(result)
}

/// Standard Minecraft TCP Server List Ping (protocol 777) for live online players + true RTT.
pub fn minecraft_tcp_ping(host: &str, port: u16) -> Option<ServerLiveStatus> {
    let mut stream = None;
    for addr in preferred_addrs(host, port) {
        if let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_millis(1800)) {
            stream = Some(s);
            break;
        }
    }
    let mut stream = stream?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut hs_body = Vec::new();
    write_varint(&mut hs_body, 0x00); // Handshake packet ID
    write_varint(&mut hs_body, 777); // MC 26.3 protocol
    let hb = host.trim().as_bytes();
    write_varint(&mut hs_body, hb.len() as i32);
    hs_body.extend_from_slice(hb);
    hs_body.extend_from_slice(&port.to_be_bytes());
    write_varint(&mut hs_body, 1); // Next state = status

    let mut pkt = Vec::new();
    write_varint(&mut pkt, hs_body.len() as i32);
    pkt.extend_from_slice(&hs_body);
    pkt.extend_from_slice(&[0x01, 0x00]); // Status request
    let ping_start = Instant::now();
    stream.write_all(&pkt).ok()?;

    let _len = read_varint(&mut stream)?;
    let pid = read_varint(&mut stream)?;
    if pid != 0x00 {
        return None;
    }
    let str_len = read_varint(&mut stream)?.clamp(0, 65536) as usize;
    let mut buf = vec![0u8; str_len];
    stream.read_exact(&mut buf).ok()?;
    let rtt = ping_start.elapsed().as_millis().max(1) as i32;
    let val: Value = serde_json::from_slice(&buf).ok()?;
    let players = val.get("players");
    Some(ServerLiveStatus {
        online: true,
        ping_ms: rtt,
        players_online: players
            .and_then(|p| p.get("online"))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32,
        max_players: players
            .and_then(|p| p.get("max"))
            .and_then(Value::as_i64)
            .unwrap_or(50) as i32,
        tps: 20.0,
        source: "mc-ping",
    })
}

/// Fetches live Freedom SMP status. Minecraft TCP Server List Ping supplies the real
/// network ping (the old code reported the slow HTTP-over-UDP API latency as "ping").
/// The UDP API enriches TPS/player counts when reachable, and is a fallback when SLP fails.
pub fn fetch_server_status(
    udp_host: &str,
    udp_port: u16,
    mc_host: &str,
    mc_port: u16,
) -> ServerLiveStatus {
    if let Some(mut st) = minecraft_tcp_ping(mc_host, mc_port) {
        if let Some((status, body)) =
            udp_api_proxy(udp_host, udp_port, "GET", "/api/features/status", "", "", Duration::from_millis(1600))
            && status == 200
            && let Ok(obj) = serde_json::from_str::<Value>(&body)
        {
            if let Some(v) = obj.get("players_online").and_then(Value::as_i64) {
                st.players_online = v.max(0) as i32;
            }
            if let Some(v) = obj.get("max_players").and_then(Value::as_i64) {
                st.max_players = v.max(1) as i32;
            }
            st.tps = obj.get("tps").and_then(Value::as_f64).unwrap_or(20.0) as f32;
            st.source = "mc-ping+api";
        }
        return st;
    }
    if let Some((status, body)) =
        udp_api_proxy(udp_host, udp_port, "GET", "/api/features/status", "", "", Duration::from_millis(2400))
        && status == 200
        && let Ok(obj) = serde_json::from_str::<Value>(&body)
    {
        return ServerLiveStatus {
            online: obj.get("online").and_then(Value::as_bool).unwrap_or(false),
            // API proxy latency includes server/DB work, so it is not a real Minecraft ping.
            ping_ms: -1,
            players_online: obj.get("players_online").and_then(Value::as_i64).unwrap_or(0) as i32,
            max_players: obj.get("max_players").and_then(Value::as_i64).unwrap_or(50).max(1) as i32,
            tps: obj.get("tps").and_then(Value::as_f64).unwrap_or(20.0) as f32,
            source: "udp-api",
        };
    }
    ServerLiveStatus {
        online: false,
        ping_ms: -1,
        players_online: 0,
        max_players: 50,
        tps: 0.0,
        source: "offline",
    }
}

pub fn fetch_shop_catalog(udp_host: &str, udp_port: u16) -> Vec<ShopCatalogItem> {
    let Some((200, body)) =
        udp_api_proxy(udp_host, udp_port, "GET", "/api/economy/catalog", "", "", Duration::from_secs(5))
    else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let arr = val
        .get("items")
        .or_else(|| val.get("catalog"))
        .and_then(Value::as_array);
    let Some(list) = arr else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|o| {
            let id = o.get("id").and_then(Value::as_u64)? as u16;
            let key = o
                .get("item_key")
                .or_else(|| o.get("key"))
                .and_then(Value::as_str)?
                .to_owned();
            let qty = o.get("qty").and_then(Value::as_u64).unwrap_or(1).max(1) as u32;
            let price = o.get("price").or_else(|| o.get("buy_price")).and_then(Value::as_i64).unwrap_or(0);
            let sell = o.get("sell_price").and_then(Value::as_i64).unwrap_or(0);
            let unit_buy = o
                .get("unit_buy")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| if price > 0 { (price as f64 / qty as f64).round().max(1.0) as i64 } else { 0 });
            let unit_sell = o
                .get("unit_sell")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| if sell > 0 { (sell as f64 / qty as f64).round().max(1.0) as i64 } else { 0 });
            Some(ShopCatalogItem {
                id,
                name: o
                    .get("name")
                    .or_else(|| o.get("display_name"))
                    .and_then(Value::as_str)
                    .unwrap_or(&key)
                    .to_owned(),
                category: o
                    .get("category")
                    .and_then(Value::as_str)
                    .unwrap_or("Blocks")
                    .to_owned(),
                item_key: key,
                qty,
                buy_price: price,
                sell_price: sell,
                unit_buy,
                unit_sell,
            })
        })
        .collect()
}

pub fn fetch_balance(udp_host: &str, udp_port: u16, username: &str) -> Option<i64> {
    let payload = json!({
        "username": username,
        "device_hash": pc_device_hash(username),
        "session_token": pc_session_token(username),
    })
    .to_string();
    let (200, body) =
        udp_api_proxy(udp_host, udp_port, "POST", "/api/economy/balance", "", &payload, Duration::from_secs(4))?
    else {
        return None;
    };
    let val: Value = serde_json::from_str(&body).ok()?;
    val.get("balance").and_then(Value::as_i64)
}

pub fn economy_post(udp_host: &str, udp_port: u16, path: &str, mut body: Value, username: &str) -> EconomyApiResult {
    body["username"] = json!(username);
    body["device_hash"] = json!(pc_device_hash(username));
    body["session_token"] = json!(pc_session_token(username));
    let Some((status, raw)) =
        udp_api_proxy(udp_host, udp_port, "POST", path, "", &body.to_string(), Duration::from_secs(5))
    else {
        return EconomyApiResult {
            ok: false,
            message: "Network timeout".to_owned(),
            balance: None,
        };
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return EconomyApiResult {
            ok: false,
            message: format!("Server error (HTTP {status})"),
            balance: None,
        };
    };
    let http_ok = (200..300).contains(&status);
    EconomyApiResult {
        ok: http_ok && val.get("ok").and_then(Value::as_bool).unwrap_or(false),
        message: val
            .get("message")
            .or_else(|| val.get("error"))
            .and_then(Value::as_str)
            .unwrap_or(if http_ok { "" } else { "Request rejected" })
            .to_owned(),
        balance: val.get("balance").and_then(Value::as_i64),
    }
}

pub fn fetch_online_players(udp_host: &str, udp_port: u16) -> Vec<OnlinePlayer> {
    let Some((200, body)) =
        udp_api_proxy(udp_host, udp_port, "GET", "/api/economy/online", "", "", Duration::from_secs(4))
    else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    val.get("players")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    Some(OnlinePlayer {
                        username: o.get("username")?.as_str()?.to_owned(),
                        team: o.get("team").and_then(Value::as_str).unwrap_or("").to_owned(),
                        ping_ms: o.get("ping_ms").and_then(Value::as_i64).unwrap_or(-1) as i32,
                        dimension: o
                            .get("dimension")
                            .and_then(Value::as_str)
                            .unwrap_or("Overworld")
                            .to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Achievement level card (`/api/features/profile`), matching Android `FreedomSkinsTab`.
#[derive(Clone, Debug, Default)]
pub struct ProfileStats {
    pub level: u32,
    pub ap: u64,
    pub next_level_ap: u64,
    pub playtime_secs: u64,
    pub badges: u32,
}

pub fn fetch_profile(udp_host: &str, udp_port: u16, username: &str) -> Option<ProfileStats> {
    let query = format!("username={}&device_hash={}", username, pc_device_hash(username));
    let (status, body) = udp_api_proxy(
        udp_host,
        udp_port,
        "GET",
        "/api/features/profile",
        &query,
        "",
        Duration::from_secs(5),
    )?;
    if !(200..300).contains(&status) {
        return None;
    }
    let val: Value = serde_json::from_str(&body).ok()?;
    if !val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let ap = val.get("ap").and_then(Value::as_u64).unwrap_or(0);
    Some(ProfileStats {
        level: val.get("level").and_then(Value::as_u64).unwrap_or(1).max(1) as u32,
        ap,
        next_level_ap: val
            .get("next_level_ap")
            .and_then(Value::as_u64)
            .unwrap_or(ap + 100)
            .max(ap + 1),
        playtime_secs: val.get("playtime_secs").and_then(Value::as_u64).unwrap_or(0),
        badges: val
            .get("achievements")
            .and_then(Value::as_array)
            .map_or(0, |a| a.len() as u32),
    })
}

/// One incoming TPA request (`/api/features/tpa/inbox`).
#[derive(Clone, Debug, Default)]
pub struct TpaEntry {
    pub id: String,
    pub requester: String,
    pub target: String,
    pub mode: String,
}

pub fn fetch_tpa_inbox(udp_host: &str, udp_port: u16, username: &str) -> Vec<TpaEntry> {
    let query = format!("username={}&device_hash={}", username, pc_device_hash(username));
    let Some((status, body)) = udp_api_proxy(
        udp_host,
        udp_port,
        "GET",
        "/api/features/tpa/inbox",
        &query,
        "",
        Duration::from_secs(4),
    ) else {
        return Vec::new();
    };
    if !(200..300).contains(&status) {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    val.get("incoming")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let id = o.get("tpa_id").and_then(Value::as_str)?.to_owned();
                    if id.is_empty() {
                        return None;
                    }
                    Some(TpaEntry {
                        id,
                        requester: o.get("requester").and_then(Value::as_str).unwrap_or("").to_owned(),
                        target: o.get("target").and_then(Value::as_str).unwrap_or("").to_owned(),
                        mode: o.get("mode").and_then(Value::as_str).unwrap_or("tpa").to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn tpa_send(udp_host: &str, udp_port: u16, username: &str, target: &str, mode: &str) -> EconomyApiResult {
    economy_post(
        udp_host,
        udp_port,
        "/api/features/tpa/send",
        json!({ "target": target, "mode": if mode == "tpahere" { "tpahere" } else { "tpa" } }),
        username,
    )
}

pub fn tpa_respond(udp_host: &str, udp_port: u16, username: &str, tpa_id: &str, action: &str) -> EconomyApiResult {
    economy_post(
        udp_host,
        udp_port,
        "/api/features/tpa/respond",
        json!({ "tpa_id": tpa_id, "action": if action == "accept" { "accept" } else { "deny" } }),
        username,
    )
}

/// Downloads and SHA-256 verifies the active event resource pack / mod (`/api/features/event/active`),
/// matching Android `FreedomSkinsTab.syncManualEventAsync`.
pub fn sync_active_event(home: &std::path::Path, udp_host: &str, udp_port: u16) {
    let Some((status, body)) = udp_api_proxy(
        udp_host,
        udp_port,
        "GET",
        "/api/features/event/active",
        "",
        "",
        Duration::from_secs(5),
    ) else {
        return;
    };
    if !(200..300).contains(&status) {
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return;
    };
    let marker = home.join("freedom_event_pack.txt");
    let old = std::fs::read_to_string(&marker).unwrap_or_default();
    if !val.get("active").and_then(Value::as_bool).unwrap_or(false) {
        if !old.is_empty() {
            for (kind, name) in old.lines().filter_map(|l| l.split_once('|')) {
                let sub = if kind == "hmod" { "horizon-mods" } else { "resourcepacks" };
                let _ = std::fs::remove_file(home.join(sub).join(name));
            }
            let _ = std::fs::remove_file(&marker);
        }
        return;
    }
    let id = val.get("id").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let url = val.get("pack_url").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let sha = val
        .get("pack_sha256")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let kind = val.get("kind").and_then(Value::as_str).unwrap_or("resourcepack").trim().to_ascii_lowercase();
    if id.is_empty() || !url.starts_with("https://") || sha.len() != 64 {
        return;
    }
    let safe_id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(48)
        .collect();
    if safe_id.is_empty() {
        return;
    }
    let is_hmod = kind == "hmod";
    let fname = format!(
        "freedom_event_{}{}",
        safe_id,
        if is_hmod { ".hmod" } else { ".zip" }
    );
    if old.trim() == format!("{fname}|{id}") && home.join(if is_hmod { "horizon-mods" } else { "resourcepacks" }).join(&fname).is_file() {
        return;
    }
    let Ok(resp) = ureq::get(&url).timeout(Duration::from_secs(15)).call() else {
        return;
    };
    let mut bytes = Vec::new();
    use std::io::Read;
    if resp
        .into_reader()
        .take(24 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > 24 * 1024 * 1024
    {
        return;
    }
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if hex != sha {
        return;
    }
    let sub = home.join(if is_hmod { "horizon-mods" } else { "resourcepacks" });
    let _ = std::fs::create_dir_all(&sub);
    let dst = sub.join(&fname);
    let part = dst.with_extension(format!("{}.part", dst.extension().and_then(|e| e.to_str()).unwrap_or("tmp")));
    if std::fs::write(&part, &bytes).is_ok() && std::fs::rename(&part, &dst).is_ok() {
        if !old.is_empty() && old.trim() != format!("{fname}|{id}") {
            for (okind, oname) in old.lines().filter_map(|l| l.split_once('|')) {
                let osub = home.join(if okind == "hmod" { "horizon-mods" } else { "resourcepacks" });
                let _ = std::fs::remove_file(osub.join(oname));
            }
        }
        let _ = std::fs::write(&marker, format!("{fname}|{id}"));
    }
}

/// Syncs selected skin PNG (`<= 64 KB`) to Freedom SMP so Android & PC players see each other's skins.
pub fn upload_skin_sync(
    udp_host: &str,
    udp_port: u16,
    username: &str,
    png_bytes: &[u8],
    model: &str,
) -> bool {
    use base64::Engine as _;
    if username.trim().is_empty() || png_bytes.is_empty() || png_bytes.len() > 64 * 1024 {
        return false;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    let digest = Sha256::digest(png_bytes);
    let sha: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let payload = json!({
        "username": username.trim(),
        "device_hash": pc_device_hash(username),
        "model": if model == "slim" { "slim" } else { "classic" },
        "skin_png_b64": b64,
        "sha256": sha,
    });
    udp_api_proxy(
        udp_host,
        udp_port,
        "POST",
        "/api/features/skin/set",
        "",
        &payload.to_string(),
        Duration::from_secs(10),
    )
    .is_some_and(|(s, _)| s == 200)
}

/// Fetches the compact (`< 4 KB`) active player + NPC 3D model-id map.
pub fn fetch_models_list(udp_host: &str, udp_port: u16) -> Option<String> {
    let (status, raw) = udp_api_proxy(
        udp_host,
        udp_port,
        "GET",
        "/api/features/models/list",
        "",
        "",
        Duration::from_secs(5),
    )?;
    if status != 200 {
        return None;
    }
    Some(raw)
}

/// Syncs `POST /api/features/model/set` (3D model id + automatic 2D fallback skin).
pub fn set_model_3d(udp_host: &str, udp_port: u16, username: &str, model_id: &str) -> bool {
    let payload = json!({
        "username": username.trim(),
        "device_hash": pc_device_hash(username),
        "model_id": model_id.trim(),
    });
    udp_api_proxy(
        udp_host,
        udp_port,
        "POST",
        "/api/features/model/set",
        "",
        &payload.to_string(),
        Duration::from_secs(8),
    )
    .is_some_and(|(s, _)| (200..300).contains(&s))
}

/// Sends device & launcher check-in (`OP_CHECKIN`, `/api/security/checkin`) matching Android schema.
pub fn send_security_checkin(
    udp_host: &str,
    udp_port: u16,
    username: &str,
    gpu_name: &str,
    backend: &str,
    current_server: &str,
) -> bool {
    let exe_sha = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::metadata(&p).ok().map(|m| format!("size:{}", m.len())))
        .unwrap_or_default();
    let specs = super::build_device_specs_json(
        gpu_name,
        backend,
        "",
        "",
        0,
        100,
        "",
        "",
    );
    let payload = json!({
        "username": username.trim(),
        "device_hash": pc_device_hash(username),
        "device_model": super::detect_device_model(gpu_name),
        "os_version": super::detect_os_version(),
        "total_ram_mb": super::system_total_ram_mb(),
        "graphics_backend": backend,
        "version_code": super::LAUNCHER_VERSION_CODE,
        "version_name": LAUNCHER_VERSION,
        "cert_sha256": "pc-official",
        "dex_sha256": "",
        "so_sha256": exe_sha,
        "current_server": current_server,
        "tamper_flags": [],
        "specs": specs,
    });
    match udp_send_simple_op(udp_host, udp_port, OP_CHECKIN, &payload, Duration::from_secs(3)) {
        Some(body) => {
            store_session_token_from_checkin(&body);
            true
        }
        None => false,
    }
}

/// Sends live server activity report (`OP_ACTIVITY`, `/api/security/activity`) matching Android schema.
pub fn send_security_activity(
    udp_host: &str,
    udp_port: u16,
    username: &str,
    gpu_name: &str,
    server_name: &str,
    server_address: &str,
) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let addr = if server_address.trim().is_empty() {
        "Singleplayer"
    } else {
        server_address.trim()
    };
    let name = if server_name.trim().is_empty() {
        addr
    } else {
        server_name.trim()
    };
    let payload = json!({
        "username": username.trim(),
        "device_hash": pc_device_hash(username),
        "device_model": super::detect_device_model(gpu_name),
        "launcher_version": LAUNCHER_VERSION,
        "version_code": super::LAUNCHER_VERSION_CODE,
        "integrity_status": "OFFICIAL_VERIFIED",
        "server_name": name,
        "server_address": addr,
        "timestamp": now,
    });
    udp_send_simple_op(udp_host, udp_port, OP_ACTIVITY, &payload, Duration::from_secs(3)).is_some()
}

/// Sends per-server playtime telemetry (`OP_PLAYTIME`, `/api/security/playtime`: join/heartbeat/leave).
pub fn send_playtime_event(
    udp_host: &str,
    udp_port: u16,
    ev: &crate::freedom_bridge::PlaytimeEvent,
    gpu_name: &str,
) -> bool {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let payload = json!({
        "event": ev.kind,
        "username": ev.username,
        "device_hash": pc_device_hash(&ev.username),
        "device_model": super::detect_device_model(gpu_name),
        "launcher_version": LAUNCHER_VERSION,
        "version_code": super::LAUNCHER_VERSION_CODE,
        "mode": ev.mode,
        "server_address": ev.server_address,
        "server_name": ev.server_address,
        "session_id": ev.session_id,
        "elapsed_secs": ev.elapsed_secs,
        "timestamp": now,
    });
    udp_send_simple_op(udp_host, udp_port, OP_PLAYTIME, &payload, Duration::from_secs(3)).is_some()
}

fn pending_crashes_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join("reports").join("pending_crash_uploads.json")
}

fn seen_crashes_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join("reports").join("uploaded_crash_ids.json")
}

fn extract_crash_summary(text: &str) -> String {
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Description:")
            || t.starts_with("panicked at")
            || t.contains("Exception")
            || t.contains("EventLoop")
            || t.contains("error")
        {
            return t.chars().take(260).collect();
        }
    }
    text.lines()
        .map(str::trim)
        .find(|t| !t.is_empty() && !t.starts_with("----"))
        .unwrap_or("PC_CRASH")
        .chars()
        .take(260)
        .collect()
}

/// Scans `<home>/crash-reports/crash-*.txt`, queues unseen reports, flushes pending uploads over
/// `OP_API_PROXY` (`/api/security/crash-report`), and returns the newest crash text for UI display.
pub fn scan_and_flush_crash_reports(
    home: &std::path::Path,
    udp_host: &str,
    udp_port: u16,
    username: &str,
    gpu_name: &str,
    active_shader: &str,
    gfx_tier: &str,
) -> Option<(String, String)> {
    let reports_dir = home.join("reports");
    let _ = std::fs::create_dir_all(&reports_dir);

    let mut seen: Vec<String> = std::fs::read_to_string(seen_crashes_path(home))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut queue: Vec<Value> = std::fs::read_to_string(pending_crashes_path(home))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let mut newest_ui: Option<(String, String)> = None;
    let crash_dir = home.join("crash-reports");
    if let Ok(entries) = std::fs::read_dir(&crash_dir) {
        let mut files: Vec<_> = entries
            .flatten()
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("txt"))
            })
            .collect();
        files.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
        if let Some(latest) = files.last()
            && let Ok(text) = std::fs::read_to_string(latest.path())
        {
            let name = latest.file_name().to_string_lossy().to_string();
            let summary = extract_crash_summary(&text);
            newest_ui = Some((name.clone(), format!("{summary}\n\n{text}")));
            if !seen.iter().any(|id| id == &name)
                && !queue
                    .iter()
                    .any(|v| v.get("report_id").and_then(Value::as_str) == Some(name.as_str()))
            {
                let ts = latest
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let trimmed_log: String = if text.chars().count() > MAX_CRASH_LOG_CHARS {
                    format!(
                        "{}\n...[truncated]",
                        text.chars().take(MAX_CRASH_LOG_CHARS).collect::<String>()
                    )
                } else {
                    text
                };
                let log_tail = read_latest_log_tail(home, 6_000);
                let perf_snap = crate::perf_telemetry::latest_snapshot_json();
                let combined_log = {
                    let mut s = trimmed_log;
                    if !perf_snap.is_empty() {
                        s.push_str("\n\n--- LATEST PERF SNAPSHOT ---\n");
                        s.push_str(&perf_snap);
                    }
                    if !log_tail.is_empty() {
                        s.push_str("\n\n--- LATEST.LOG TAIL ---\n");
                        s.push_str(&log_tail);
                    }
                    s
                };
                queue.insert(
                    0,
                    json!({
                        "report_id": name,
                        "timestamp": ts,
                        "username": if username.trim().is_empty() { "Unknown" } else { username.trim() },
                        "device_hash": pc_device_hash(username),
                        "device_model": super::detect_device_model(gpu_name),
                        "android_version": super::detect_os_version(),
                        "api_level": 0,
                        "app_version": LAUNCHER_VERSION,
                        "version_code": super::LAUNCHER_VERSION_CODE,
                        "total_ram_mb": super::system_total_ram_mb(),
                        "rss_mb": super::current_ram_mb(),
                        "active_shader": active_shader,
                        "graphics_tier": gfx_tier,
                        "crash_type": "PC_CRASH",
                        "summary": summary,
                        "specs": super::build_device_specs_json(
                            gpu_name,
                            if cfg!(windows) { "windows" } else { "linux" },
                            "",
                            "",
                            0,
                            100,
                            "",
                            active_shader,
                        ),
                        "log": combined_log,
                    }),
                );
                queue.truncate(MAX_PENDING_CRASH_REPORTS);
            }
        }
    }

    if !queue.is_empty() && !udp_host.trim().is_empty() && udp_port > 0 {
        let mut remaining = Vec::new();
        for item in queue {
            let id = item
                .get("report_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let sent = udp_api_proxy(
                udp_host,
                udp_port,
                "POST",
                "/api/security/crash-report",
                "",
                &item.to_string(),
                Duration::from_secs(6),
            )
            .is_some_and(|(s, body)| {
                (200..300).contains(&s)
                    && (body.contains("\"ok\":true") || body.contains("\"ok\": true"))
            });
            if sent {
                if !id.is_empty() && !seen.iter().any(|x| x == &id) {
                    seen.push(id);
                }
            } else {
                remaining.push(item);
            }
        }
        if seen.len() > 32 {
            seen.drain(0..seen.len() - 32);
        }
        if let Ok(j) = serde_json::to_string(&seen) {
            let _ = std::fs::write(seen_crashes_path(home), j);
        }
        if let Ok(j) = serde_json::to_string(&remaining) {
            let _ = std::fs::write(pending_crashes_path(home), j);
        }
    } else if !queue.is_empty()
        && let Ok(j) = serde_json::to_string(&queue)
    {
        let _ = std::fs::write(pending_crashes_path(home), j);
    }

    newest_ui
}

pub fn read_latest_log_tail(home: &std::path::Path, max_chars: usize) -> String {
    let path = home.join("logs").join("latest.log");
    let Ok(bytes) = std::fs::read(&path) else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let total = text.chars().count();
    let tail = if total <= max_chars {
        text.into_owned()
    } else {
        text.chars().skip(total - max_chars).collect()
    };
    redact_sensitive_log_lines(&tail)
}

/// Drops any accidental secret/credential lines before auto-uploading logs.
pub fn redact_sensitive_log_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        let sensitive = lower.contains("authorization:")
            || lower.contains("bearer ")
            || lower.contains("api_key=")
            || lower.contains("api-key:")
            || lower.contains("x-goog-api-key")
            || lower.contains("aq.ab8")
            || lower.contains("aizasy")
            || lower.contains("secret=");
        if sensitive {
            out.push_str("[redacted sensitive line]\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Automatically uploads the PC client's `logs/latest.log` tail + live specs/perf snapshot
/// to `/api/security/crash-report` over signed UDP so freezes, disconnects, and driver bugs
/// are captured even when the player never hits a Rust panic or presses "Send Diagnostics".
#[allow(clippy::too_many_arguments)]
pub fn auto_upload_session_log(
    home: &std::path::Path,
    udp_host: &str,
    udp_port: u16,
    username: &str,
    gpu_name: &str,
    backend: &str,
    active_shader: &str,
    event_kind: &str,
    summary: &str,
    render_distance: i32,
    render_scale: u32,
    present_mode: &str,
    perf_json: &str,
) -> bool {
    if udp_host.trim().is_empty() || udp_port == 0 {
        return false;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let tail = read_latest_log_tail(home, 8_000);
    let mut log_body = String::new();
    if !perf_json.trim().is_empty() {
        log_body.push_str("=== PERF SNAPSHOT ===\n");
        log_body.push_str(perf_json);
        log_body.push_str("\n\n");
    }
    if !tail.is_empty() {
        log_body.push_str("=== LATEST.LOG TAIL ===\n");
        log_body.push_str(&tail);
    }
    let uname = if username.trim().is_empty() {
        "Unknown"
    } else {
        username.trim()
    };
    let clean_kind = match event_kind {
        "PC_FREEZE_WATCHDOG" | "PC_SESSION_LEAVE" | "PC_AUTO_LOG" => event_kind,
        _ => "PC_AUTO_LOG",
    };
    let report = json!({
        "report_id": format!("autolog_{clean_kind}_{ts}_{uname}"),
        "timestamp": ts,
        "username": uname,
        "device_hash": pc_device_hash(uname),
        "device_model": super::detect_device_model(gpu_name),
        "android_version": super::detect_os_version(),
        "api_level": 0,
        "app_version": LAUNCHER_VERSION,
        "version_code": super::LAUNCHER_VERSION_CODE,
        "total_ram_mb": super::system_total_ram_mb(),
        "rss_mb": super::current_ram_mb(),
        "active_shader": active_shader,
        "graphics_tier": if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "macos" } else { "linux" },
        "crash_type": clean_kind,
        "summary": summary.chars().take(240).collect::<String>(),
        "specs": super::build_device_specs_json(
            gpu_name,
            backend,
            "",
            "",
            render_distance,
            render_scale,
            present_mode,
            active_shader,
        ),
        "log": log_body,
    });
    udp_api_proxy(
        udp_host,
        udp_port,
        "POST",
        "/api/security/crash-report",
        "",
        &report.to_string(),
        Duration::from_secs(6),
    )
    .is_some_and(|(s, body)| (200..300).contains(&s) && (body.contains("\"ok\":true") || body.contains("\"ok\": true")))
}

pub fn send_manual_diagnostics(
    home: &std::path::Path,
    udp_host: &str,
    udp_port: u16,
    username: &str,
    gpu_name: &str,
    active_shader: &str,
    perf_json: &str,
) -> bool {
    if udp_host.trim().is_empty() || udp_port == 0 {
        return false;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let tail = read_latest_log_tail(home, 6_000);
    let mut log_body = String::new();
    if !perf_json.trim().is_empty() {
        log_body.push_str("=== PERF SNAPSHOT ===\n");
        log_body.push_str(perf_json);
        log_body.push_str("\n\n");
    }
    if !tail.is_empty() {
        log_body.push_str("=== LATEST.LOG TAIL ===\n");
        log_body.push_str(&tail);
    }
    let report = json!({
        "report_id": format!("diag_{ts}_{}", username.trim()),
        "timestamp": ts,
        "username": if username.trim().is_empty() { "Unknown" } else { username.trim() },
        "device_hash": pc_device_hash(username),
        "device_model": super::detect_device_model(gpu_name),
        "android_version": super::detect_os_version(),
        "api_level": 0,
        "app_version": LAUNCHER_VERSION,
        "version_code": super::LAUNCHER_VERSION_CODE,
        "total_ram_mb": super::system_total_ram_mb(),
        "rss_mb": super::current_ram_mb(),
        "active_shader": active_shader,
        "graphics_tier": if cfg!(windows) { "windows" } else { "linux" },
        "crash_type": "MANUAL_DIAG",
        "summary": "Manual FPS & Logs upload",
        "specs": super::build_device_specs_json(
            gpu_name,
            if cfg!(windows) { "windows" } else { "linux" },
            "",
            "",
            0,
            100,
            "",
            active_shader,
        ),
        "log": log_body,
    });
    udp_api_proxy(
        udp_host,
        udp_port,
        "POST",
        "/api/security/crash-report",
        "",
        &report.to_string(),
        Duration::from_secs(6),
    )
    .is_some_and(|(s, body)| (200..300).contains(&s) && (body.contains("\"ok\":true") || body.contains("\"ok\": true")))
}

/// Sends a user-submitted problem report / comment with full cached specs, live perf snapshot,
/// and `logs/latest.log` tail over signed UDP `OP_API_PROXY`.
#[allow(clippy::too_many_arguments)]
pub fn send_user_feedback(
    home: &std::path::Path,
    udp_host: &str,
    udp_port: u16,
    username: &str,
    gpu_name: &str,
    backend: &str,
    active_shader: &str,
    render_distance: i32,
    render_scale: u32,
    present_mode: &str,
    category: &str,
    comment: &str,
    perf_json: &str,
) -> bool {
    if udp_host.trim().is_empty() || udp_port == 0 {
        return false;
    }
    let clean_comment: String = comment.trim().chars().take(500).collect();
    if clean_comment.is_empty() {
        return false;
    }
    let clean_cat = match category.trim() {
        "FPS / Lag" | "Crash" | "Voice" | "Graphics" | "Other" => category.trim(),
        _ => "Other",
    };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let tail = read_latest_log_tail(home, 6_000);
    let mut log_body = String::new();
    if !perf_json.trim().is_empty() {
        log_body.push_str("=== PERF SNAPSHOT ===\n");
        log_body.push_str(perf_json);
        log_body.push_str("\n\n");
    }
    if !tail.is_empty() {
        log_body.push_str("=== LATEST.LOG TAIL ===\n");
        log_body.push_str(&tail);
    }
    let uname = if username.trim().is_empty() {
        "Unknown"
    } else {
        username.trim()
    };
    let summary: String = format!("[{clean_cat}] {clean_comment}").chars().take(280).collect();
    let specs = super::build_device_specs_json(
        gpu_name,
        backend,
        "",
        "",
        render_distance,
        render_scale,
        present_mode,
        active_shader,
    );
    let report = json!({
        "report_id": format!("fb_{ts}_{uname}"),
        "timestamp": ts,
        "username": uname,
        "device_hash": pc_device_hash(uname),
        "device_model": super::detect_device_model(gpu_name),
        "android_version": super::detect_os_version(),
        "api_level": 0,
        "app_version": LAUNCHER_VERSION,
        "version_code": super::LAUNCHER_VERSION_CODE,
        "total_ram_mb": super::system_total_ram_mb(),
        "rss_mb": super::current_ram_mb(),
        "active_shader": active_shader,
        "graphics_tier": if cfg!(windows) { "windows" } else { "linux" },
        "crash_type": "USER_FEEDBACK",
        "issue_category": clean_cat,
        "user_comment": clean_comment,
        "summary": summary,
        "specs": specs,
        "log": log_body,
    });
    udp_api_proxy(
        udp_host,
        udp_port,
        "POST",
        "/api/security/crash-report",
        "",
        &report.to_string(),
        Duration::from_secs(6),
    )
    .is_some_and(|(s, body)| (200..300).contains(&s) && (body.contains("\"ok\":true") || body.contains("\"ok\": true")))
}

/// Sends a lightweight pre-game Launcher heartbeat to `/api/security/perf-live` so `/perf`
/// shows who currently has the Freedom SMP Launcher open even before entering a world.
#[allow(clippy::too_many_arguments)]
pub fn send_launcher_perf_heartbeat(
    udp_host: &str,
    udp_port: u16,
    username: &str,
    state: &str,
    server: &str,
    gpu_name: &str,
    backend: &str,
    fps: f32,
    render_distance: i32,
    render_scale: u32,
    present_mode: &str,
    shader: &str,
) -> bool {
    if udp_host.trim().is_empty() || udp_port == 0 {
        return false;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let uname = if username.trim().is_empty() {
        "Guest"
    } else {
        username.trim()
    };
    let platform = if cfg!(windows) { "windows" } else { "linux" };
    let fps_clean = if fps.is_finite() {
        ((fps.clamp(0.0, 999.0)) * 10.0).round() / 10.0
    } else {
        0.0
    };
    let specs = super::build_device_specs_json(
        gpu_name,
        backend,
        "",
        "",
        render_distance,
        render_scale,
        present_mode,
        shader,
    );
    let payload = json!({
        "ts": ts,
        "username": uname,
        "platform": platform,
        "state": state,
        "server": server,
        "device_model": super::detect_device_model(gpu_name),
        "app_version": LAUNCHER_VERSION,
        "gpu": gpu_name.trim(),
        "backend": backend.trim(),
        "fps": fps_clean,
        "p1_low_fps": fps_clean,
        "avg_frame_ms": if fps_clean > 0.5 { ((1000.0 / fps_clean) * 10.0).round() / 10.0 } else { 0.0 },
        "peak_frame_ms": 0.0,
        "stutters_50ms": 0,
        "cpu_ms": 0.0,
        "gpu_wait_ms": 0.0,
        "top_stages": [],
        "draw_calls": 0,
        "drawn_sections": 0,
        "terrain_pass_draws": [0, 0, 0],
        "entity_count": 0,
        "render_distance": render_distance,
        "resolution_scale": render_scale,
        "preset": "Launcher",
        "shader": shader,
        "present_mode": present_mode,
        "ram_total_mb": super::system_total_ram_mb(),
        "rss_mb": super::current_ram_mb(),
        "thermal_status": 0,
        "bottleneck": "SMOOTH",
        "recommendation": "Pre-game launcher active.",
        "specs": specs,
    });
    udp_api_proxy(
        udp_host,
        udp_port,
        "POST",
        "/api/security/perf-live",
        "",
        &payload.to_string(),
        Duration::from_secs(3),
    )
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_and_fsmp_hmac_roundtrip() {
        assert!(compare_semver("2.6.0", "2.5.1"));
        assert!(compare_semver("pc-v2.5.2", "2.5.1"));
        assert!(!compare_semver("2.5.1", "2.5.1"));
        assert!(!compare_semver("2.4.9", "2.5.1"));

        // Overlong varint (>5 bytes) must return None instead of shift-overflow panicking.
        let bad = [0x80u8; 7];
        assert_eq!(read_varint(&mut std::io::Cursor::new(&bad[..])), None);

        let frame = build_binary_frame(OP_API_PROXY, 0x12345678, b"hello", DEFAULT_HANDSHAKE_SECRET).unwrap();
        let (op, payload) = parse_verify_reply(&{
            let mut reply = frame.clone();
            reply[5] = OP_API_PROXY | 0x80;
            let body_len = reply.len() - HMAC_SIZE;
            let tag = hmac16(&reply[..body_len], DEFAULT_HANDSHAKE_SECRET);
            reply[body_len..].copy_from_slice(&tag);
            reply
        }, OP_API_PROXY, 0x12345678, DEFAULT_HANDSHAKE_SECRET).unwrap();
        assert_eq!(op, OP_API_PROXY | 0x80);
        assert_eq!(payload, b"hello");
    }

    #[test]
    fn redacts_sensitive_log_lines() {
        let raw = "INFO started ok\nAuthorization: Bearer abc123\nWARN api_key=AQ.Ab8secret\nINFO fps=120\n";
        let clean = redact_sensitive_log_lines(raw);
        assert!(clean.contains("INFO started ok"));
        assert!(clean.contains("INFO fps=120"));
        assert!(!clean.contains("abc123"));
        assert!(!clean.contains("AQ.Ab8secret"));
    }
}

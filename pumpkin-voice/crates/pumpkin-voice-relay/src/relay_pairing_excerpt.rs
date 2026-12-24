// === main.rs lines 1-60 ===
//! Ultra-lightweight pure-Rust 3D proximity UDP voice relay server (`pumpkin-voice-relay` v1.5.0).
//! Designed for headless Android servers (Samsung A6+, armv7, ~2 MB RSS, zero GC pauses).
//!
//! Features:
//! - Listens on UDP `0.0.0.0:24454` (Playit.gg tunnel target)
//! - `/voice` 4-digit pairing code -> persistent 32-byte session token
//! - Whisper (8m) / Normal (32m) / Shout (64m) proximity attenuation & 3D stereo pan
//! - Dimension isolation (Overworld / Nether / End)
//! - Live Online Players Roster broadcast (`PKT_ROSTER`)
//! - In-app Team Invite / Accept / Decline workflow (`PKT_TEAM_INVITE`, `PKT_TEAM_RESPOND`, `PKT_TEAM_EVENT`)
//! - Hybrid Team Routing (Off / Team Only / Team + Nearby)
//! - Admin moderation: Global Mute, Unmute, Mute All, Server-Wide Broadcast (Megaphone)

mod shop;

use std::collections::{HashMap, HashSet};
use std::env;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pumpkin_voice_core::protocol::*;
use pumpkin_voice_core::spatial::{compute_spatial, PlayerPos, VoiceRange};

const ROSTER_FLAG_ADMIN: u8 = 1 << 0;
const ROSTER_FLAG_SERVER_MUTED: u8 = 1 << 1;
const ROSTER_FLAG_SPEAKING: u8 = 1 << 2;
const ROSTER_FLAG_LEADER: u8 = 1 << 3;
const ROSTER_FLAG_COLEADER: u8 = 1 << 4;

const ROLE_MEMBER: u8 = 0;
const ROLE_COLEADER: u8 = 1;
const ROLE_LEADER: u8 = 2;

const TEAM_ACT_LEAVE: u8 = 1;
const TEAM_ACT_KICK: u8 = 2;
const TEAM_ACT_PROMOTE: u8 = 3;
const TEAM_ACT_DEMOTE: u8 = 4;
const TEAM_ACT_TRANSFER: u8 = 5;
const TEAM_ACT_DISBAND: u8 = 6;

const PAIR_CODE_TTL_SECS: u64 = 300;
const PAIR_MAX_FAILS: u32 = 5;
const PAIR_FAIL_WINDOW: Duration = Duration::from_secs(60);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Minimal JSON string-field reader for the feature KV file (`"key": "value"`).
fn json_get_str(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let after_key = &json[idx + needle.len()..];
    let colon = after_key.find(':')?;
    let after_colon = after_key[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {

// === main.rs lines 118-225 ===

/// Auto-detects the player who typed `/voice` from the 4-digit code alone.
fn find_player_by_pair_code(code: &str, kv_path: &str) -> Result<String, String> {
    if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Enter 4-digit /voice code".to_string());
    }
    let text = std::fs::read_to_string(kv_path)
        .map_err(|_| "Voice pairing unavailable. Run /voice in Minecraft first.".to_string())?;
    let kv = parse_kv_strings(&text);
    let now = unix_now();
    let mut matches: Vec<String> = Vec::new();
    for (k, v) in &kv {
        if v != code {
            continue;
        }
        let Some(rest) = k.strip_prefix("p:") else {
            continue;
        };
        let Some(lname) = rest.strip_suffix(":voice_code") else {
            continue;
        };
        if !is_safe_player_key(lname) {
            continue;
        }
        let Some(ts_str) = kv.get(&format!("p:{lname}:voice_code_ts")) else {
            continue;
        };
        let Ok(ts) = ts_str.parse::<u64>() else {
            continue;
        };
        if now > ts && now - ts > PAIR_CODE_TTL_SECS {
            continue;
        }
        matches.push(lname.to_string());
    }
    if matches.is_empty() {
        return Err("Wrong or expired /voice code. Run /voice in Minecraft.".to_string());
    }
    if matches.len() > 1 {
        return Err("Code matched two players. Run /voice in Minecraft again.".to_string());
    }
    let lname = &matches[0];
    // Preserve original casing from `voice_last_code_<OriginalName>` when present.
    for (k, v) in &kv {
        if v == code {
            if let Some(orig) = k.strip_prefix("voice_last_code_") {
                if orig.to_ascii_lowercase() == *lname && is_safe_player_key(orig) {
                    return Ok(orig.to_string());
                }
            }
        }
    }
    Ok(lname.clone())
}

/// Checks the 4-digit `/voice` pairing code written by the Pumpkin feature script into kv.json.
fn verify_pair_code(name: &str, code: &str, kv_path: &str) -> Result<(), String> {
    if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Enter 4-digit /voice code".to_string());
    }
    let text = std::fs::read_to_string(kv_path)
        .map_err(|_| "Voice pairing unavailable. Run /voice in Minecraft first.".to_string())?;
    let lname = name.to_ascii_lowercase();
    let missing = || "No /voice code found. Run /voice in Minecraft first.".to_string();
    let stored = json_get_str(&text, &format!("p:{lname}:voice_code")).ok_or_else(missing)?;
    let ts_str = json_get_str(&text, &format!("p:{lname}:voice_code_ts")).ok_or_else(missing)?;
    let ts: u64 = ts_str.parse().map_err(|_| "Invalid /voice code record".to_string())?;
    let now = unix_now();
    if now > ts && now - ts > PAIR_CODE_TTL_SECS {
        return Err("Your /voice code expired. Run /voice in Minecraft again.".to_string());
    }
    if stored != code {
        return Err("Wrong /voice code. Check the code in Minecraft chat.".to_string());
    }
    Ok(())
}

/// Applies a `PKT_POS` payload to connected voice clients.
/// Player names match case-insensitively (Java `DON_GAMER` and Bedrock `.LonelyBug6477`
/// are both stored by their lowercase key). Returns the number of updated clients.
fn apply_pos_payload(clients: &mut HashMap<String, Client>, payload: &[u8]) -> usize {
    if payload.is_empty() {
        return 0;
    }
    let count = payload[0] as usize;
    let mut off = 1usize;
    let mut updated = 0usize;
    for _ in 0..count {
        if off >= payload.len() {
            break;
        }
        let nlen = payload[off] as usize;
        off += 1;
        if nlen == 0 || off + nlen + 17 > payload.len() {
            break;
        }
        let name = String::from_utf8_lossy(&payload[off..off + nlen]).to_string();
        off += nlen;
        let x = f32::from_le_bytes([payload[off], payload[off + 1], payload[off + 2], payload[off + 3]]);
        let y = f32::from_le_bytes([payload[off + 4], payload[off + 5], payload[off + 6], payload[off + 7]]);
        let z = f32::from_le_bytes([payload[off + 8], payload[off + 9], payload[off + 10], payload[off + 11]]);
        let yaw = f32::from_le_bytes([payload[off + 12], payload[off + 13], payload[off + 14], payload[off + 15]]);
        let dim = payload[off + 16];
        off += 17;
        let key = name.trim().to_ascii_lowercase();
        if let Some(c) = clients.get_mut(&key) {
            c.pos = PlayerPos { x, y, z, yaw_deg: yaw, dim };
            c.has_pos = true;


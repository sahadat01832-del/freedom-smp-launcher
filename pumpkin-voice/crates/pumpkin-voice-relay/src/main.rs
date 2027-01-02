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

mod npc_ai;
mod npc_audio;
mod npc_config;
mod npc_gemini;
mod npc_http;
mod npc_text;
mod shop;

use std::collections::{HashMap, HashSet};
use std::env;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pumpkin_voice_core::codec::has_opus;
use pumpkin_voice_core::protocol::*;
use pumpkin_voice_core::spatial::{compute_spatial, PlayerPos, VoiceRange};

fn relay_codec_caps() -> u8 {
    if has_opus() {
        CAPS_OPUS_FULL
    } else {
        CAP_ADPCM_16K
    }
}

fn room_codec_caps(clients: &HashMap<String, Client>, room: &str) -> u8 {
    let relay_caps = relay_codec_caps();
    let mut eff = relay_caps;
    let mut saw_any = false;
    for c in clients.values() {
        if c.room == room {
            eff &= c.caps | CAP_ADPCM_16K;
            saw_any = true;
        }
    }
    if !saw_any {
        relay_caps
    } else {
        eff | CAP_ADPCM_16K
    }
}

fn broadcast_room_codec_caps(
    socket: &UdpSocket,
    clients: &HashMap<String, Client>,
    room: &str,
    buf: &mut Vec<u8>,
) {
    let relay_caps = relay_codec_caps();
    let eff = room_codec_caps(clients, room);
    encode_codec_caps_res(buf, relay_caps, eff);
    for c in clients.values() {
        if c.room == room && (c.caps & CAP_OPUS_16K) != 0 {
            let _ = socket.send_to(buf, c.addr);
        }
    }
}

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
const POS_STALE_SECS: u64 = 15;
const PAIR_MAX_FAILS: u32 = 5;
const PAIR_FAIL_WINDOW: Duration = Duration::from_secs(60);
const DEFAULT_ROOM: &str = "freedom_smp";
const MAX_EXT_CLIENTS: usize = 256;
const MAX_EXT_PER_ROOM: usize = 64;

fn is_safe_room_id(room: &str) -> bool {
    let len = room.len();
    len >= 3
        && len <= 48
        && room != DEFAULT_ROOM
        && room
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-' || b == b'.')
}

fn client_team_id(room: &str, team: &str) -> String {
    if room == DEFAULT_ROOM {
        team.to_string()
    } else {
        format!("{room}|{team}")
    }
}

fn display_team_name(room_team: &str) -> &str {
    match room_team.split_once('|') {
        Some((_, t)) => t,
        None => room_team,
    }
}

fn default_room() -> String {
    DEFAULT_ROOM.to_string()
}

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
        return None;
    }
    let body = &after_colon[1..];
    let end = body.find('"')?;
    Some(body[..end].to_string())
}

/// Parses flat `"key": "value"` string pairs from the feature KV JSON file.
fn parse_kv_strings(json: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let parse_str = |start: usize| -> Option<(String, usize)> {
        if start >= bytes.len() || bytes[start] != b'"' {
            return None;
        }
        let mut out = String::new();
        let mut j = start + 1;
        while j < bytes.len() {
            if bytes[j] == b'\\' && j + 1 < bytes.len() {
                out.push(bytes[j + 1] as char);
                j += 2;
                continue;
            }
            if bytes[j] == b'"' {
                return Some((out, j + 1));
            }
            out.push(bytes[j] as char);
            j += 1;
        }
        None
    };
    while i < bytes.len() {
        while i < bytes.len() && bytes[i] != b'"' {
            i += 1;
        }
        let Some((key, next_i)) = parse_str(i) else {
            break;
        };
        i = next_i;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if let Some((val, end_i)) = parse_str(i) {
            map.insert(key, val);
            i = end_i;
        }
    }
    map
}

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
            c.pos_seen = Some(Instant::now());
            updated += 1;
        }
    }
    updated
}

fn send_error(socket: &UdpSocket, dst: SocketAddr, msg: &str, buf: &mut Vec<u8>) {
    write_header(buf, PKT_ERROR);
    buf.push(1);
    let mb = msg.as_bytes();
    let mlen = mb.len().min(120);
    buf.push(mlen as u8);
    buf.extend_from_slice(&mb[..mlen]);
    let _ = socket.send_to(buf, dst);
}

#[derive(Clone, Debug)]
struct Client {
    name: String,
    room: String,
    addr: SocketAddr,
    token: [u8; 32],
    is_admin: bool,
    team: String,
    team_mode: u8, // 0 = off, 1 = team_only, 2 = team_and_nearby
    pos: PlayerPos,
    has_pos: bool,
    pos_seen: Option<Instant>, // last PKT_POS update; shop buys require freshness <= 10s
    caps: u8,
    last_seen: Instant,
    last_spoke: Option<Instant>,
}

fn generate_random_token() -> Result<[u8; 32], String> {
    let mut f = std::fs::File::open("/dev/urandom")
        .map_err(|_| "Secure RNG unavailable on server".to_string())?;
    let mut out = [0u8; 32];
    f.read_exact(&mut out)
        .map_err(|_| "Failed to generate session token".to_string())?;
    if out.iter().all(|&b| b == 0) {
        return Err("Invalid RNG output".to_string());
    }
    Ok(out)
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn to_hex(bytes: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn from_hex(hex: &str) -> Option<[u8; 32]> {
    let s = hex.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn is_safe_player_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 32
        && !key.contains('=')
        && !key.chars().any(|c| c.is_control())
}

fn load_tokens(path: &str) -> HashMap<String, [u8; 32]> {
    let mut map = HashMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return map;
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        if !is_safe_player_key(&key) {
            continue;
        }
        if let Some(tok) = from_hex(v) {
            map.insert(key, tok);
        }
    }
    map
}

fn save_tokens(path: &str, tokens: &HashMap<String, [u8; 32]>) -> std::io::Result<()> {
    use std::io::Write;
    let mut entries: Vec<(&String, &[u8; 32])> = tokens.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut body = String::with_capacity(entries.len() * 80);
    for (k, tok) in entries {
        if !is_safe_player_key(k) {
            continue;
        }
        body.push_str(k);
        body.push('=');
        body.push_str(&to_hex(tok));
        body.push('\n');
    }
    let tmp = format!("{path}.tmp");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn is_pair_rate_limited(
    fails: &HashMap<(IpAddr, String), (u32, Instant)>,
    ip: IpAddr,
    key: &str,
    now: Instant,
) -> bool {
    if let Some((count, since)) = fails.get(&(ip, key.to_string())) {
        return now.duration_since(*since) < PAIR_FAIL_WINDOW && *count >= PAIR_MAX_FAILS;
    }
    false
}

fn record_pair_fail(
    fails: &mut HashMap<(IpAddr, String), (u32, Instant)>,
    ip: IpAddr,
    key: &str,
    now: Instant,
) {
    let entry = fails.entry((ip, key.to_string())).or_insert((0, now));
    if now.duration_since(entry.1) >= PAIR_FAIL_WINDOW {
        *entry = (1, now);
    } else {
        entry.0 = entry.0.saturating_add(1);
    }
}

fn member_role(teams: &HashMap<String, HashMap<String, u8>>, team: &str, key: &str) -> u8 {
    teams
        .get(team)
        .and_then(|m| m.get(key))
        .copied()
        .unwrap_or(ROLE_MEMBER)
}

fn team_remove_member(
    teams: &mut HashMap<String, HashMap<String, u8>>,
    clients: &mut HashMap<String, Client>,
    key: &str,
) -> Option<(String, Option<String>)> {
    let team = clients.get(key).map(|c| c.team.clone()).unwrap_or_default();
    if team.is_empty() {
        return None;
    }
    if let Some(c) = clients.get_mut(key) {
        c.team.clear();
        c.team_mode = 0;
    }
    let mut promoted = None;
    let mut delete_team = false;
    if let Some(members) = teams.get_mut(&team) {
        let was_leader = members.remove(key) == Some(ROLE_LEADER);
        if members.is_empty() {
            delete_team = true;
        } else if was_leader {
            // Promote Co-Leader first, otherwise any remaining member alphabetically.
            let mut next_pick: Option<(String, u8)> = None;
            for (mk, &r) in members.iter() {
                let replace = match &next_pick {
                    None => true,
                    Some((pk, pr)) => r > *pr || (r == *pr && mk < pk),
                };
                if replace {
                    next_pick = Some((mk.clone(), r));
                }
            }
            if let Some((nk, _)) = next_pick {
                members.insert(nk.clone(), ROLE_LEADER);
                promoted = Some(nk);
            }
        }
    }
    if delete_team {
        teams.remove(&team);
    }
    Some((team, promoted))
}

fn team_join_or_create(
    teams: &mut HashMap<String, HashMap<String, u8>>,
    clients: &mut HashMap<String, Client>,
    key: &str,
    new_team: &str,
    invited: bool,
) -> Result<u8, &'static str> {
    if new_team.is_empty() {
        return Err("Team name required");
    }
    let cur_team = clients.get(key).map(|c| c.team.clone()).unwrap_or_default();
    if cur_team == new_team {
        return Ok(member_role(teams, new_team, key));
    }
    if let Some(existing) = teams.get(new_team) {
        if !existing.contains_key(key) && !invited {
            return Err("Team is invite-only. Ask the Leader or Co-Leader to invite you.");
        }
    }
    if !cur_team.is_empty() {
        team_remove_member(teams, clients, key);
    }
    let role = if let Some(members) = teams.get_mut(new_team) {
        *members.entry(key.to_string()).or_insert(ROLE_MEMBER)
    } else {
        let mut m = HashMap::new();
        m.insert(key.to_string(), ROLE_LEADER);
        teams.insert(new_team.to_string(), m);
        ROLE_LEADER
    };
    if let Some(c) = clients.get_mut(key) {
        c.team = new_team.to_string();
        if c.team_mode == 0 {
            c.team_mode = 2;
        }
    }
    Ok(role)
}

fn team_manage(
    teams: &mut HashMap<String, HashMap<String, u8>>,
    clients: &mut HashMap<String, Client>,
    actor_key: &str,
    action: u8,
    target_key: &str,
) -> Result<(u8, String, Vec<String>), &'static str> {
    let team = clients.get(actor_key).map(|c| c.team.clone()).unwrap_or_default();
    if team.is_empty() {
        return Err("You are not in a team.");
    }
    let actor_role = member_role(teams, &team, actor_key);
    match action {
        TEAM_ACT_LEAVE => {
            let promoted = team_remove_member(teams, clients, actor_key)
                .and_then(|(_, p)| p)
                .into_iter()
                .collect();
            Ok((TEAM_ACT_LEAVE, team, promoted))
        }
        TEAM_ACT_KICK => {
            if actor_role < ROLE_COLEADER {
                return Err("Only Leader or Co-Leader can kick members.");
            }
            if target_key.is_empty() || target_key == actor_key {
                return Err("Select a valid member to kick.");
            }
            let target_role = member_role(teams, &team, target_key);
            if !teams.get(&team).map(|m| m.contains_key(target_key)).unwrap_or(false) {
                return Err("Player is not in your team.");
            }
            if target_role >= actor_role {
                return Err("You cannot kick someone with equal or higher role.");
            }
            team_remove_member(teams, clients, target_key);
            Ok((TEAM_ACT_KICK, team, vec![target_key.to_string()]))
        }
        TEAM_ACT_PROMOTE => {
            if actor_role != ROLE_LEADER {
                return Err("Only the Team Leader can promote members.");
            }
            let members = teams.get_mut(&team).ok_or("Team not found.")?;
            let r = members.get_mut(target_key).ok_or("Player is not in your team.")?;
            if *r == ROLE_MEMBER {
                *r = ROLE_COLEADER;
            }
            Ok((TEAM_ACT_PROMOTE, team, vec![target_key.to_string()]))
        }
        TEAM_ACT_DEMOTE => {
            if actor_role != ROLE_LEADER {
                return Err("Only the Team Leader can demote Co-Leaders.");
            }
            let members = teams.get_mut(&team).ok_or("Team not found.")?;
            let r = members.get_mut(target_key).ok_or("Player is not in your team.")?;
            if *r == ROLE_COLEADER {
                *r = ROLE_MEMBER;
            }
            Ok((TEAM_ACT_DEMOTE, team, vec![target_key.to_string()]))
        }
        TEAM_ACT_TRANSFER => {
            if actor_role != ROLE_LEADER {
                return Err("Only the Team Leader can transfer leadership.");
            }
            if target_key == actor_key {
                return Err("You are already the Leader.");
            }
            let members = teams.get_mut(&team).ok_or("Team not found.")?;
            if !members.contains_key(target_key) {
                return Err("Player is not in your team.");
            }
            members.insert(actor_key.to_string(), ROLE_COLEADER);
            members.insert(target_key.to_string(), ROLE_LEADER);
            Ok((TEAM_ACT_TRANSFER, team, vec![target_key.to_string()]))
        }
        TEAM_ACT_DISBAND => {
            if actor_role != ROLE_LEADER {
                return Err("Only the Team Leader can disband the team.");
            }
            let affected: Vec<String> = teams
                .remove(&team)
                .map(|m| m.into_keys().collect())
                .unwrap_or_default();
            for mk in &affected {
                if let Some(c) = clients.get_mut(mk) {
                    if c.team == team {
                        c.team.clear();
                        c.team_mode = 0;
                    }
                }
            }
            Ok((TEAM_ACT_DISBAND, team, affected))
        }
        _ => Err("Unknown team action."),
    }
}

fn send_roster_to_all(
    socket: &UdpSocket,
    clients: &HashMap<String, Client>,
    server_muted: &HashSet<String>,
    teams: &HashMap<String, HashMap<String, u8>>,
    buf: &mut Vec<u8>,
) {
    if clients.is_empty() {
        return;
    }
    let mut rooms: HashSet<&str> = HashSet::new();
    for c in clients.values() {
        rooms.insert(c.room.as_str());
    }
    for room in rooms {
        let mut body: Vec<u8> = Vec::with_capacity(512);
        let mut included = 0usize;
        for (key, c) in clients.iter().filter(|(_, c)| c.room == room).take(64) {
            let nb = c.name.as_bytes();
            let nlen = nb.len().min(32);
            let shown_team = display_team_name(&c.team);
            let tb = shown_team.as_bytes();
            let tlen = tb.len().min(24);
            let mut flags = 0u8;
            if room == DEFAULT_ROOM && c.is_admin {
                flags |= ROSTER_FLAG_ADMIN;
            }
            if room == DEFAULT_ROOM && server_muted.contains(key) {
                flags |= ROSTER_FLAG_SERVER_MUTED;
            }
            if let Some(ls) = c.last_spoke {
                if ls.elapsed() <= Duration::from_millis(800) {
                    flags |= ROSTER_FLAG_SPEAKING;
                }
            }
            if !c.team.is_empty() {
                match member_role(teams, &c.team, key) {
                    ROLE_LEADER => flags |= ROSTER_FLAG_LEADER,
                    ROLE_COLEADER => flags |= ROSTER_FLAG_COLEADER,
                    _ => {}
                }
            }
            if body.len() + 3 + nlen + tlen > 1050 {
                break;
            }
            body.push(nlen as u8);
            body.extend_from_slice(&nb[..nlen]);
            body.push(flags);
            body.push(tlen as u8);
            body.extend_from_slice(&tb[..tlen]);
            included += 1;
        }
        write_header(buf, PKT_ROSTER);
        buf.push(included as u8);
        buf.extend_from_slice(&body);
        for c in clients.values().filter(|c| c.room == room) {
            let _ = socket.send_to(buf, c.addr);
        }
    }
}

fn send_auth_state(
    socket: &UdpSocket,
    client: &Client,
    key: &str,
    mute_all: bool,
    server_muted: &HashSet<String>,
    buf: &mut Vec<u8>,
) {
    write_header(buf, PKT_AUTH_OK);
    buf.push(if client.is_admin { 1 } else { 0 });
    buf.push(if mute_all { 1 } else { 0 });
    buf.push(if server_muted.contains(key) { 1 } else { 0 });
    let _ = socket.send_to(buf, client.addr);
}

fn send_team_event(socket: &UdpSocket, dst: SocketAddr, kind: u8, from: &str, team: &str, buf: &mut Vec<u8>) {
    write_header(buf, PKT_TEAM_EVENT);
    buf.push(kind);
    let fb = from.as_bytes();
    let flen = fb.len().min(32);
    buf.push(flen as u8);
    buf.extend_from_slice(&fb[..flen]);
    let tb = team.as_bytes();
    let tlen = tb.len().min(24);
    buf.push(tlen as u8);
    buf.extend_from_slice(&tb[..tlen]);
    let _ = socket.send_to(buf, dst);
}

/// Timeout budget for panel shop calls. Must exceed the panel's worst-case
/// processing time (player lookup + command RPC + console-log verification >= 6s).
const PANEL_SHOP_TIMEOUT_SECS: u64 = 15;

fn json_bool_field(text: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let idx = text.find(&needle)?;
    let after = &text[idx + needle.len()..];
    let colon = after.find(':')?;
    let rest = after[colon + 1..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn json_str_field(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = text.find(&needle)?;
    let after = &text[idx + needle.len()..];
    let colon = after.find(':')?;
    let rest = after[colon + 1..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = String::new();
    let mut i = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Some(out),
            b'\\' if i + 1 < bytes.len() => {
                let e = bytes[i + 1] as char;
                out.push(match e {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    other => other,
                });
                i += 2;
            }
            _ => {
                out.push(bytes[i] as char);
                i += 1;
            }
        }
    }
    None
}

enum PanelPostError {
    /// Request was not sent, or the panel gave a definitive failure.
    Rejected(String),
    /// Request was sent but the response was lost/timed out: outcome unknown.
    Ambiguous(String),
}

fn post_panel_shop(token: &str, path: &str, body: &str) -> Result<(u16, String), PanelPostError> {
    if token.trim().is_empty() {
        return Err(PanelPostError::Rejected("panel token not configured".to_string()));
    }
    let mut stream = TcpStream::connect("127.0.0.1:8088")
        .map_err(|e| PanelPostError::Rejected(format!("panel connect: {e}")))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(PANEL_SHOP_TIMEOUT_SECS)))
        .ok();
    stream
        .set_write_timeout(Some(Duration::from_secs(PANEL_SHOP_TIMEOUT_SECS)))
        .ok();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:8088\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        token.trim(),
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| PanelPostError::Rejected(format!("panel write: {e}")))?;
    let mut resp = String::new();
    stream
        .read_to_string(&mut resp)
        .map_err(|e| PanelPostError::Ambiguous(format!("panel read: {e}")))?;
    let status = resp
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    Ok((status, resp))
}

/// Delivers a purchased item through the local PumpkinPocket panel gift API
/// (`POST 127.0.0.1:8088/api/shop/gift`, Bearer `PV_PANEL_TOKEN`) with honest
/// response checking. `name`/`item_key` were strictly validated by the shop
/// engine before this runs (command-injection safe).
fn deliver_via_panel(
    token: &str,
    exact_name: &str,
    item_key: &str,
    qty: u16,
) -> Result<(), shop::DeliveryError> {
    let body = format!(
        "{{\"player\": \"{}\", \"item_key\": \"{}\", \"qty\": {}}}",
        exact_name.replace('\\', "\\\\").replace('"', "\\\""),
        item_key.replace('\\', "\\\\").replace('"', "\\\""),
        qty
    );
    match post_panel_shop(token, "/api/shop/gift", &body) {
        Ok((status, resp)) => {
            let err_msg = json_str_field(&resp, "error")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("panel HTTP {status}"));
            if status == 200 && json_bool_field(&resp, "ok") == Some(true) {
                return Ok(());
            }
            if json_bool_field(&resp, "pending") == Some(true) || status >= 500 {
                return Err(shop::DeliveryError::Pending(err_msg));
            }
            Err(shop::DeliveryError::Rejected(err_msg))
        }
        Err(PanelPostError::Ambiguous(e)) => Err(shop::DeliveryError::Pending(e)),
        Err(PanelPostError::Rejected(e)) => Err(shop::DeliveryError::Rejected(e)),
    }
}

/// Minimal std-only HTTP POST to the local PumpkinPocket panel; returns the body.
fn post_panel(token: &str, path: &str, content_type: &str, body: &str) -> Result<String, String> {
    if token.trim().is_empty() {
        return Err("panel token not configured".to_string());
    }
    let mut stream = TcpStream::connect("127.0.0.1:8088").map_err(|e| format!("panel connect: {e}"))?;
    // Same generous budget as POST /api/shop/gift; the panel verifies removals
    // via console logs (worst case >= 6s), so the relay must wait longer.
    stream.set_read_timeout(Some(Duration::from_secs(PANEL_SHOP_TIMEOUT_SECS))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(PANEL_SHOP_TIMEOUT_SECS))).ok();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:8088\r\nAuthorization: Bearer {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        token.trim(),
        body.len()
    );
    stream.write_all(req.as_bytes()).map_err(|e| format!("panel write: {e}"))?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp).map_err(|e| format!("panel read: {e}"))?;
    let status = resp.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("panel HTTP {status}"));
    }
    Ok(resp)
}

fn json_int_field(text: &str, key: &str) -> Option<i64> {
    let needle = format!("\"{key}\"");
    let idx = text.find(&needle)?;
    let after = &text[idx + needle.len()..];
    let colon = after.find(':')?;
    let rest = after[colon + 1..].trim_start();
    let mut end = 0usize;
    for (i, c) in rest.char_indices() {
        if c == '-' || c.is_ascii_digit() {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    rest[..end].parse::<i64>().ok()
}

/// Verified item-take via the panel endpoint: dry-run count + atomic `/clear`,
/// confirmed from server console output. Returns `(removed, have)`; `removed == 0`
/// with `have` set means the player verifiably lacks the items (no coins may move).
fn take_via_panel(token: &str, exact_name: &str, item_key: &str, qty: u16) -> Result<(u16, u16), String> {
    let body = format!(
        "{{\"player\": \"{}\", \"item_key\": \"{}\", \"qty\": {}}}",
        exact_name.replace('\\', "\\\\").replace('"', "\\\""),
        item_key.replace('\\', "\\\\").replace('"', "\\\""),
        qty
    );
    let resp = post_panel(token, "/api/shop/take", "application/json", &body)?;
    let ok = resp.contains("\"ok\":true") || resp.contains("\"ok\": true");
    let removed = json_int_field(&resp, "removed").unwrap_or(0).clamp(0, u16::MAX as i64) as u16;
    let have = json_int_field(&resp, "have").unwrap_or(removed as i64).clamp(0, u16::MAX as i64) as u16;
    if ok && removed > 0 {
        return Ok((removed, have));
    }
    if !ok && resp.contains("Not enough items") {
        return Ok((0, have));
    }
    Err("panel did not confirm removal".to_string())
}

/// Hub/Node split renamed the app package from `org.pumpkinpocket` to
/// `org.pumpkinpocket.hub`. Existing Magisk service scripts may still export
/// the old data paths; remap them to the Hub package when that data dir exists
/// so the relay and the panel share one shop/features directory.
fn remap_legacy_package_path(raw: &str) -> String {
    let legacy = ["/data/user/0/org.pumpkinpocket/", "/data/data/org.pumpkinpocket/"];
    let hub_base = "/data/user/0/org.pumpkinpocket.hub";
    if !std::path::Path::new(hub_base).exists() {
        return raw.to_string();
    }
    for prefix in legacy {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return format!("{hub_base}/{rest}");
        }
    }
    raw.to_string()
}

/// Shop actions are only allowed for authenticated clients in the default room
/// (no `|` partner-scoped player keys). Applied to sync, sync-v2, buy and sell.
fn shop_client_allowed(clients: &HashMap<String, Client>, player_key: &str) -> bool {
    !player_key.contains('|')
        && clients.get(player_key).map(|c| c.room.as_str()) == Some(DEFAULT_ROOM)
}

fn main() {
    let bind_addr = env::var("PV_BIND").unwrap_or_else(|_| "0.0.0.0:24454".to_string());
    let admins_env = env::var("PV_ADMINS").unwrap_or_default();
    let admins: HashSet<String> = admins_env
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let kv_path = remap_legacy_package_path(&env::var("PV_KV_PATH")
        .unwrap_or_else(|_| "/data/user/0/org.pumpkinpocket.hub/files/pumpkin-server/features/kv.json".to_string()));
    let token_store_path = env::var("PV_TOKEN_STORE").unwrap_or_else(|_| "relay_tokens.db".to_string());
    let shop_dir = remap_legacy_package_path(&env::var("PV_SHOP_DIR")
        .unwrap_or_else(|_| "/data/user/0/org.pumpkinpocket.hub/files/pumpkin-server/data".to_string()));
    let panel_token = env::var("PV_PANEL_TOKEN").unwrap_or_default();
    let mut shop_engine = shop::ShopEngine::new(std::path::PathBuf::from(&shop_dir));
    let mut issued_tokens: HashMap<String, [u8; 32]> = load_tokens(&token_store_path);
    let mut pair_fails: HashMap<(IpAddr, String), (u32, Instant)> = HashMap::new();
    let socket = UdpSocket::bind(&bind_addr).expect("failed to bind UDP socket");
    socket
        .set_read_timeout(Some(Duration::from_millis(400)))
        .ok();
    let npc_config_path = npc_config::resolve_config_path();
    let npc_ai = match socket.try_clone() {
        Ok(npc_sock) => {
            let _ = npc_sock.set_read_timeout(None);
            npc_ai::NpcAiHandle::spawn(npc_config_path.clone(), npc_sock)
        }
        Err(e) => {
            eprintln!("[NPC_AI] WARN could not clone UDP socket, AI NPC disabled: {e}");
            npc_ai::NpcAiHandle::disabled()
        }
    };

    eprintln!(
        "[PumpkinVoiceRelay v1.6.0] Listening on udp://{} | admins={:?} | kv={} | tokens={} | shop={} | npc_cfg={}",
        bind_addr,
        admins,
        kv_path,
        issued_tokens.len(),
        shop_dir,
        npc_config_path.display()
    );

    let sync_npc_listeners = |clients: &HashMap<String, Client>| {
        let snap = clients
            .values()
            .map(|c| npc_ai::ListenerSnapshot {
                room: c.room.clone(),
                addr: c.addr,
                pos: c.pos,
                has_pos: c.has_pos,
            })
            .collect();
        npc_ai.update_listeners(snap);
    };

    let mut clients: HashMap<String, Client> = HashMap::new();
    let mut addr_to_name: HashMap<SocketAddr, String> = HashMap::new();
    let mut server_muted: HashSet<String> = HashSet::new();
    let mut teams: HashMap<String, HashMap<String, u8>> = HashMap::new();
    let mut pending_invites: HashSet<(String, String)> = HashSet::new();
    let mut mute_all = false;
    let mut recv_buf = [0u8; 1024];
    let mut send_buf = Vec::with_capacity(1200);
    let mut last_gc = Instant::now();
    let mut last_roster = Instant::now();

    loop {
        if last_roster.elapsed() >= Duration::from_secs(2) {
            last_roster = Instant::now();
            send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
        }

        match socket.recv_from(&mut recv_buf) {
            Ok((len, src)) => {
                let Some((pkt_type, payload)) = parse_header(&recv_buf[..len]) else {
                    continue;
                };
                match pkt_type {
                    PKT_PING => {
                        if let Some(key) = addr_to_name.get(&src) {
                            if let Some(c) = clients.get_mut(key) {
                                c.last_seen = Instant::now();
                            }
                        }
                        write_header(&mut send_buf, PKT_PING);
                        let _ = socket.send_to(&send_buf, src);
                    }
                    PKT_PAIR_REQ => {
                        if payload.len() < 5 {
                            continue;
                        }
                        let Ok(code) = std::str::from_utf8(&payload[0..4]) else {
                            send_error(&socket, src, "Invalid /voice code", &mut send_buf);
                            continue;
                        };
                        let nlen = payload[4] as usize;
                        if payload.len() < 5 + nlen {
                            continue;
                        }
                        let raw_name = if nlen > 0 {
                            String::from_utf8_lossy(&payload[5..5 + nlen]).trim().to_string()
                        } else {
                            String::new()
                        };
                        let rate_key = if raw_name.is_empty() {
                            "*".to_string()
                        } else {
                            raw_name.to_ascii_lowercase()
                        };
                        if !raw_name.is_empty() && !is_safe_player_key(&rate_key) {
                            send_error(&socket, src, "Invalid player name", &mut send_buf);
                            continue;
                        }
                        let now_inst = Instant::now();
                        if is_pair_rate_limited(&pair_fails, src.ip(), &rate_key, now_inst) {
                            eprintln!("[PAIR] RATE_LIMIT from {src} key={rate_key:?}");
                            send_error(&socket, src, "Too many wrong codes. Wait 60s and try again.", &mut send_buf);
                            continue;
                        }
                        let resolved_name = if raw_name.is_empty() {
                            match find_player_by_pair_code(code, &kv_path) {
                                Ok(found) => found,
                                Err(reason) => {
                                    record_pair_fail(&mut pair_fails, src.ip(), &rate_key, now_inst);
                                    eprintln!("[PAIR] REJECT from {src} mode=auto code={code} reason={reason}");
                                    send_error(&socket, src, &reason, &mut send_buf);
                                    continue;
                                }
                            }
                        } else if let Err(reason) = verify_pair_code(&raw_name, code, &kv_path) {
                            record_pair_fail(&mut pair_fails, src.ip(), &rate_key, now_inst);
                            eprintln!("[PAIR] REJECT from {src} name={raw_name:?} code={code} reason={reason}");
                            send_error(&socket, src, &reason, &mut send_buf);
                            continue;
                        } else {
                            raw_name
                        };
                        let name = resolved_name;
                        let key = name.to_ascii_lowercase();
                        pair_fails.remove(&(src.ip(), rate_key));
                        let is_admin = admins.contains(&key);
                        // Reuse existing persistent token when re-pairing with a verified /voice code
                        // so UDP retries over Playit.gg or dual-device pairing (Android + PC) never
                        // invalidate an already-paired client's saved token.
                        let (token, reused_token) = if let Some(existing) = issued_tokens.get(&key).copied() {
                            (existing, true)
                        } else {
                            match generate_random_token() {
                                Ok(t) => (t, false),
                                Err(err) => {
                                    eprintln!("[PAIR] RNG_ERR name={key:?}: {err}");
                                    send_error(&socket, src, &err, &mut send_buf);
                                    continue;
                                }
                            }
                        };
                        if !reused_token {
                            issued_tokens.insert(key.clone(), token);
                            if let Err(err) = save_tokens(&token_store_path, &issued_tokens) {
                                eprintln!("[PAIR] WARN failed to persist token store: {err}");
                            }
                        }
                        let prev = clients.get(&key).cloned();
                        if let Some(p) = &prev {
                            if p.addr != src {
                                addr_to_name.remove(&p.addr);
                            }
                        }
                        clients.insert(
                            key.clone(),
                            Client {
                                name: name.clone(),
                                room: default_room(),
                                addr: src,
                                token,
                                is_admin,
                                team: prev.as_ref().map(|p| p.team.clone()).unwrap_or_default(),
                                team_mode: prev.as_ref().map(|p| p.team_mode).unwrap_or(0),
                                pos: prev.as_ref().map(|p| p.pos).unwrap_or_default(),
                                has_pos: prev.as_ref().map(|p| p.has_pos).unwrap_or(false),
                                pos_seen: prev.as_ref().and_then(|p| p.pos_seen),
                                caps: CAP_ADPCM_16K,
                                last_seen: Instant::now(),
                                last_spoke: None,
                            },
                        );
                        addr_to_name.insert(src, key.clone());
                        eprintln!("[PAIR] OK from {src} name={name:?} admin={is_admin} reused={reused_token}");
                        write_header(&mut send_buf, PKT_PAIR_OK);
                        send_buf.extend_from_slice(&token);
                        send_buf.push(if is_admin { 1 } else { 0 });
                        let rnb = name.as_bytes();
                        let rnlen = rnb.len().min(32);
                        send_buf.push(rnlen as u8);
                        send_buf.extend_from_slice(&rnb[..rnlen]);
                        let _ = socket.send_to(&send_buf, src);
                        if let Some(c) = clients.get(&key) {
                            send_auth_state(&socket, c, &key, mute_all, &server_muted, &mut send_buf);
                        }
                        broadcast_room_codec_caps(&socket, &clients, DEFAULT_ROOM, &mut send_buf);
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                        sync_npc_listeners(&clients);
                    }
                    PKT_AUTH => {
                        if payload.len() < 33 {
                            continue;
                        }
                        let mut tok = [0u8; 32];
                        tok.copy_from_slice(&payload[..32]);
                        let nlen = payload[32] as usize;
                        if nlen == 0 || payload.len() < 33 + nlen {
                            continue;
                        }
                        let name = String::from_utf8_lossy(&payload[33..33 + nlen]).trim().to_string();
                        if name.is_empty() {
                            continue;
                        }
                        let key = name.to_ascii_lowercase();
                        let valid = issued_tokens
                            .get(&key)
                            .map(|expected| ct_eq(&tok, expected))
                            .unwrap_or(false);
                        if !valid {
                            let reason = if issued_tokens.contains_key(&key) {
                                "mismatch"
                            } else {
                                "unknown_player"
                            };
                            eprintln!("[AUTH] REJECT from {src} name={name:?} bad token ({reason})");
                            send_error(
                                &socket,
                                src,
                                "Saved voice link is invalid. Run /voice in Minecraft and pair again.",
                                &mut send_buf,
                            );
                            continue;
                        }
                        let is_admin = admins.contains(&key);
                        let prev_addr = clients.get(&key).map(|c| c.addr);
                        if let Some(old) = prev_addr {
                            if old != src {
                                addr_to_name.remove(&old);
                            }
                        }
                        let entry = clients.entry(key.clone()).or_insert_with(|| Client {
                            name: name.clone(),
                            room: default_room(),
                            addr: src,
                            token: tok,
                            is_admin,
                            team: String::new(),
                            team_mode: 0,
                            pos: PlayerPos::default(),
                            has_pos: false,
                            pos_seen: None,
                            caps: CAP_ADPCM_16K,
                            last_seen: Instant::now(),
                            last_spoke: None,
                        });
                        entry.name = name;
                        entry.addr = src;
                        entry.is_admin = is_admin;
                        entry.token = tok;
                        entry.caps = CAP_ADPCM_16K;
                        entry.last_seen = Instant::now();
                        addr_to_name.insert(src, key.clone());
                        send_auth_state(&socket, entry, &key, mute_all, &server_muted, &mut send_buf);
                        broadcast_room_codec_caps(&socket, &clients, DEFAULT_ROOM, &mut send_buf);
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                        sync_npc_listeners(&clients);
                    }
                    PKT_TEAM_SET => {
                        let Some(key) = addr_to_name.get(&src).cloned() else { continue };
                        if payload.len() < 2 {
                            continue;
                        }
                        let mode = payload[0].min(2);
                        let tlen = payload[1] as usize;
                        if payload.len() < 2 + tlen {
                            continue;
                        }
                        let raw_team = String::from_utf8_lossy(&payload[2..2 + tlen])
                            .trim()
                            .to_ascii_lowercase();
                        let sender_room = clients
                            .get(&key)
                            .map(|c| c.room.clone())
                            .unwrap_or_else(default_room);
                        let team = if raw_team.is_empty() {
                            String::new()
                        } else {
                            client_team_id(&sender_room, &raw_team)
                        };
                        if mode == 0 {
                            if let Some(c) = clients.get_mut(&key) {
                                c.team_mode = 0;
                                c.last_seen = Instant::now();
                            }
                        } else if !team.is_empty() {
                            let allow_auto_join = sender_room != DEFAULT_ROOM;
                            if let Err(reason) = team_join_or_create(&mut teams, &mut clients, &key, &team, allow_auto_join) {
                                send_error(&socket, src, reason, &mut send_buf);
                                continue;
                            }
                            if let Some(c) = clients.get_mut(&key) {
                                c.team_mode = mode;
                                c.last_seen = Instant::now();
                            }
                        }
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                    }
                    PKT_TEAM_INVITE => {
                        // [u8 target_len][target][u8 team_len][team]
                        let Some(sender_key) = addr_to_name.get(&src).cloned() else { continue };
                        if clients.get(&sender_key).map(|c| c.room.as_str()) != Some(DEFAULT_ROOM) {
                            continue;
                        }
                        if payload.len() < 2 {
                            continue;
                        }
                        let tlen = payload[0] as usize;
                        if payload.len() < 1 + tlen + 1 {
                            continue;
                        }
                        let target_raw = String::from_utf8_lossy(&payload[1..1 + tlen]).trim().to_string();
                        let team_len = payload[1 + tlen] as usize;
                        if payload.len() < 2 + tlen + team_len {
                            continue;
                        }
                        let mut team = String::from_utf8_lossy(&payload[2 + tlen..2 + tlen + team_len])
                            .trim()
                            .to_ascii_lowercase();
                        let cur_team = clients.get(&sender_key).map(|s| s.team.clone()).unwrap_or_default();
                        if team.is_empty() {
                            team = if !cur_team.is_empty() {
                                cur_team
                            } else {
                                format!("{}_team", sender_key)
                            };
                        }
                        if let Err(reason) = team_join_or_create(&mut teams, &mut clients, &sender_key, &team, false) {
                            send_error(&socket, src, reason, &mut send_buf);
                            continue;
                        }
                        if member_role(&teams, &team, &sender_key) < ROLE_COLEADER {
                            send_error(&socket, src, "Only Leader or Co-Leader can invite players.", &mut send_buf);
                            continue;
                        }
                        let sender_name = if let Some(s) = clients.get_mut(&sender_key) {
                            s.last_seen = Instant::now();
                            s.name.clone()
                        } else {
                            continue;
                        };
                        let target_key = target_raw.to_ascii_lowercase();
                        if !target_key.is_empty() && target_key != sender_key {
                            pending_invites.insert((target_key.clone(), team.clone()));
                            if let Some(target_client) = clients.get(&target_key) {
                                let dst = target_client.addr;
                                send_team_event(&socket, dst, 1, &sender_name, &team, &mut send_buf);
                            }
                        }
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                    }
                    PKT_TEAM_RESPOND => {
                        // [u8 accept (0/1)][u8 from_len][from][u8 team_len][team]
                        let Some(resp_key) = addr_to_name.get(&src).cloned() else { continue };
                        if clients.get(&resp_key).map(|c| c.room.as_str()) != Some(DEFAULT_ROOM) {
                            continue;
                        }
                        if payload.len() < 3 {
                            continue;
                        }
                        let accept = payload[0] != 0;
                        let flen = payload[1] as usize;
                        if payload.len() < 2 + flen + 1 {
                            continue;
                        }
                        let from_name = String::from_utf8_lossy(&payload[2..2 + flen]).trim().to_string();
                        let tlen = payload[2 + flen] as usize;
                        if payload.len() < 3 + flen + tlen {
                            continue;
                        }
                        let team = String::from_utf8_lossy(&payload[3 + flen..3 + flen + tlen])
                            .trim()
                            .to_ascii_lowercase();
                        let had_invite = pending_invites.remove(&(resp_key.clone(), team.clone()));
                        if !accept {
                            continue;
                        }
                        if !had_invite {
                            send_error(&socket, src, "Invite expired or invalid.", &mut send_buf);
                            continue;
                        }
                        if let Err(reason) = team_join_or_create(&mut teams, &mut clients, &resp_key, &team, true) {
                            send_error(&socket, src, reason, &mut send_buf);
                            continue;
                        }
                        let resp_name = if let Some(c) = clients.get_mut(&resp_key) {
                            c.last_seen = Instant::now();
                            c.name.clone()
                        } else {
                            continue;
                        };
                        let from_key = from_name.to_ascii_lowercase();
                        if let Some(inviter) = clients.get(&from_key) {
                            let dst = inviter.addr;
                            send_team_event(&socket, dst, 2, &resp_name, &team, &mut send_buf);
                        }
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                    }
                    PKT_TEAM_MANAGE => {
                        // [u8 action][u8 target_len][target]
                        let Some(actor_key) = addr_to_name.get(&src).cloned() else { continue };
                        if clients.get(&actor_key).map(|c| c.room.as_str()) != Some(DEFAULT_ROOM) {
                            continue;
                        }
                        if payload.len() < 2 {
                            continue;
                        }
                        let action = payload[0];
                        let tlen = payload[1] as usize;
                        if payload.len() < 2 + tlen {
                            continue;
                        }
                        let target_key = String::from_utf8_lossy(&payload[2..2 + tlen])
                            .trim()
                            .to_ascii_lowercase();
                        if let Some(a) = clients.get_mut(&actor_key) {
                            a.last_seen = Instant::now();
                        }
                        match team_manage(&mut teams, &mut clients, &actor_key, action, &target_key) {
                            Ok((act, team, affected)) => {
                                let actor_name = clients.get(&actor_key).map(|c| c.name.clone()).unwrap_or_default();
                                match act {
                                    TEAM_ACT_LEAVE => {
                                        send_team_event(&socket, src, 3, &actor_name, &team, &mut send_buf);
                                    }
                                    TEAM_ACT_KICK => {
                                        for mk in affected {
                                            if let Some(tc) = clients.get(&mk) {
                                                send_team_event(&socket, tc.addr, 3, &actor_name, &team, &mut send_buf);
                                            }
                                        }
                                    }
                                    TEAM_ACT_DISBAND => {
                                        for mk in affected {
                                            if let Some(tc) = clients.get(&mk) {
                                                send_team_event(&socket, tc.addr, 4, &actor_name, &team, &mut send_buf);
                                            }
                                        }
                                    }
                                    TEAM_ACT_PROMOTE | TEAM_ACT_DEMOTE | TEAM_ACT_TRANSFER => {
                                        for mk in affected {
                                            if let Some(tc) = clients.get(&mk) {
                                                send_team_event(&socket, tc.addr, 5, &actor_name, &team, &mut send_buf);
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                                send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                            }
                            Err(reason) => {
                                send_error(&socket, src, reason, &mut send_buf);
                            }
                        }
                    }
                    PKT_ADMIN_CMD => {
                        let Some(key) = addr_to_name.get(&src).cloned() else { continue };
                        let Some(sender) = clients.get(&key) else { continue };
                        if sender.room != DEFAULT_ROOM || !sender.is_admin || payload.len() < 2 {
                            continue;
                        }
                        let action = payload[0];
                        let tlen = payload[1] as usize;
                        let target = if payload.len() >= 2 + tlen {
                            String::from_utf8_lossy(&payload[2..2 + tlen])
                                .trim()
                                .to_ascii_lowercase()
                        } else {
                            String::new()
                        };
                        match action {
                            1 if !target.is_empty() => {
                                server_muted.insert(target.clone());
                                if let Some(tc) = clients.get(&target) {
                                    send_auth_state(&socket, tc, &target, mute_all, &server_muted, &mut send_buf);
                                }
                            }
                            2 if !target.is_empty() => {
                                server_muted.remove(&target);
                                if let Some(tc) = clients.get(&target) {
                                    send_auth_state(&socket, tc, &target, mute_all, &server_muted, &mut send_buf);
                                }
                            }
                            3 => {
                                mute_all = true;
                                for (ck, c) in &clients {
                                    send_auth_state(&socket, c, ck, mute_all, &server_muted, &mut send_buf);
                                }
                            }
                            4 => {
                                mute_all = false;
                                for (ck, c) in &clients {
                                    send_auth_state(&socket, c, ck, mute_all, &server_muted, &mut send_buf);
                                }
                            }
                            _ => {}
                        }
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                    }
                    PKT_CODEC_CAPS => {
                        let Some(key) = addr_to_name.get(&src).cloned() else { continue };
                        if payload.is_empty() {
                            continue;
                        }
                        let client_caps = (payload[0] | CAP_ADPCM_16K) & relay_codec_caps();
                        let Some(room) = clients.get_mut(&key).map(|c| {
                            c.caps = client_caps;
                            c.last_seen = Instant::now();
                            c.room.clone()
                        }) else {
                            continue;
                        };
                        let eff = room_codec_caps(&clients, &room);
                        // Always reply directly to sender, and notify Opus peers if room_caps shifted.
                        encode_codec_caps_res(&mut send_buf, relay_codec_caps(), eff);
                        let _ = socket.send_to(&send_buf, src);
                        broadcast_room_codec_caps(&socket, &clients, &room, &mut send_buf);
                    }
                    PKT_AUDIO_UP => {
                        let Some(sender_key) = addr_to_name.get(&src).cloned() else { continue };
                        if payload.len() < 8 {
                            continue;
                        }
                        let seq = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                        let range = VoiceRange::from_u8(payload[4]);
                        let req_flags = payload[5];
                        let codec_flags = req_flags & CODEC_FLAG_MASK;
                        let is_opus = (codec_flags & FLAG_OPUS) != 0;
                        let audio_len = u16::from_le_bytes([payload[6], payload[7]]) as usize;
                        if payload.len() < 8 + audio_len {
                            continue;
                        }
                        let audio = &payload[8..8 + audio_len];

                        let Some(sender) = clients.get_mut(&sender_key) else { continue };
                        let now = Instant::now();
                        sender.last_seen = now;
                        sender.last_spoke = Some(now);
                        let s_name = sender.name.clone();
                        let s_room = sender.room.clone();
                        let s_pos = sender.pos;
                        let s_pos_fresh = sender.has_pos
                            && sender
                                .pos_seen
                                .is_some_and(|t| now.duration_since(t) <= Duration::from_secs(POS_STALE_SECS));
                        let s_team = sender.team.clone();
                        let s_team_mode = sender.team_mode;
                        let s_admin = s_room == DEFAULT_ROOM && sender.is_admin;

                        if s_room == DEFAULT_ROOM && !s_admin && (mute_all || server_muted.contains(&sender_key)) {
                            continue;
                        }
                        let is_mega = s_admin && (req_flags & FLAG_MEGAPHONE) != 0;

                        for (l_key, listener) in &clients {
                            if l_key == &sender_key || listener.room != s_room {
                                continue;
                            }
                            // Never feed raw Opus bytes into a legacy ADPCM-only listener.
                            if is_opus && (listener.caps & CAP_OPUS_16K) == 0 {
                                continue;
                            }
                            let same_team = !s_team.is_empty() && s_team == listener.team;
                            let (gain, pan, dist, out_flags) = if is_mega {
                                (1.0, 0.0, 0.0, FLAG_MEGAPHONE)
                            } else if same_team && s_team_mode > 0 {
                                (1.0, 0.0, 0.0, FLAG_TEAM)
                            } else if s_team_mode == 1 {
                                continue; // Team Only blocks non-teammates
                            } else {
                                // Wait for fresh PKT_POS positions so default (0,0,0) or stale
                                // coordinates never mis-route spatial audio across the map.
                                let l_pos_fresh = listener.has_pos
                                    && listener
                                        .pos_seen
                                        .is_some_and(|t| now.duration_since(t) <= Duration::from_secs(POS_STALE_SECS));
                                if !s_pos_fresh || !l_pos_fresh {
                                    continue;
                                }
                                let (g, p, d) = compute_spatial(s_pos, listener.pos, range);
                                if g <= 0.005 {
                                    continue;
                                }
                                (g, p, d, 0)
                            };
                            encode_audio_down(
                                &mut send_buf,
                                seq,
                                gain,
                                pan,
                                dist,
                                out_flags | codec_flags,
                                &s_name,
                                audio,
                            );
                            let _ = socket.send_to(&send_buf, listener.addr);
                        }
                        // Private Team-Only P2P chat (team_mode == 1) does not wake AI NPCs.
                        if s_pos_fresh && s_team_mode != 1 && s_room == DEFAULT_ROOM && !audio.is_empty() {
                            npc_ai.try_feed_audio(&s_name, &s_room, s_pos, audio, is_opus);
                        }
                    }
                    PKT_POS => {
                        // Position feed from the local Minecraft server only.
                        if !src.ip().is_loopback() {
                            continue;
                        }
                        if apply_pos_payload(&mut clients, payload) > 0 {
                            sync_npc_listeners(&clients);
                        }
                    }
                    PKT_SHOP_SYNC_REQ => {
                        // Shop packets are request-driven only and require an
                        // authenticated /voice session — unauthenticated senders
                        // are silently ignored (v1.6.0 clients never send these).
                        let Some(player_key) = addr_to_name.get(&src).cloned() else {
                            eprintln!("[SHOP] REJECT sync from unauthenticated {src}");
                            continue;
                        };
                        if !shop_client_allowed(&clients, &player_key) {
                            continue;
                        }
                        let page = payload.first().copied().unwrap_or(0);
                        if let Some(c) = clients.get_mut(&player_key) {
                            c.last_seen = Instant::now();
                        }
                        let (balance, page, total, items) = shop_engine.sync_page(&player_key, page);
                        encode_shop_sync_res(&mut send_buf, balance, page, total, &items);
                        let _ = socket.send_to(&send_buf, src);
                    }
                    PKT_SHOP_BUY_REQ => {
                        let Some(player_key) = addr_to_name.get(&src).cloned() else {
                            eprintln!("[SHOP] REJECT buy from unauthenticated {src}");
                            continue;
                        };
                        if !shop_client_allowed(&clients, &player_key) {
                            eprintln!("[SHOP] REJECT buy from non-default room/partner {player_key}");
                            continue;
                        }
                        if payload.len() < 6 {
                            continue;
                        }
                        // Client sends ONLY req_id + item_id_num — price/qty/name
                        // always come from the server-side catalog (anti-cheat).
                        let req_id = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                        let item_id_num = u16::from_le_bytes([payload[4], payload[5]]);
                        let (exact_name, online_in_game) = match clients.get_mut(&player_key) {
                            Some(c) => {
                                c.last_seen = Instant::now();
                                let online = c
                                    .pos_seen
                                    .map(|t| t.elapsed() <= shop::SHOP_ONLINE_WINDOW)
                                    .unwrap_or(false);
                                (c.name.clone(), online)
                            }
                            None => continue,
                        };
                        let token = panel_token.clone();
                        let outcome = shop_engine.buy_at(
                            &player_key,
                            &exact_name,
                            req_id,
                            item_id_num,
                            online_in_game,
                            Instant::now(),
                            move |name, key, qty| deliver_via_panel(&token, name, key, qty),
                        );
                        eprintln!(
                            "[SHOP] {} player={player_key} item_id={item_id_num} req={req_id} ok={} balance={} msg={:?}",
                            if outcome.ok { "OK" } else { "REJECT" },
                            outcome.ok,
                            outcome.new_balance,
                            outcome.message
                        );
                        encode_shop_buy_res(&mut send_buf, req_id, outcome.ok, outcome.new_balance, &outcome.message);
                        let _ = socket.send_to(&send_buf, src);
                    }
                    PKT_SHOP_SYNC_V2_REQ => {
                        let Some(player_key) = addr_to_name.get(&src).cloned() else {
                            eprintln!("[SHOP] REJECT sync-v2 from unauthenticated {src}");
                            continue;
                        };
                        if !shop_client_allowed(&clients, &player_key) {
                            continue;
                        }
                        let page = payload.first().copied().unwrap_or(0);
                        if let Some(c) = clients.get_mut(&player_key) {
                            c.last_seen = Instant::now();
                        }
                        let (balance, page, total, items) = shop_engine.sync_page_v2(&player_key, page);
                        encode_shop_sync_v2_res(&mut send_buf, balance, page, total, &items);
                        let _ = socket.send_to(&send_buf, src);
                    }
                    PKT_SHOP_SELL_REQ => {
                        let Some(player_key) = addr_to_name.get(&src).cloned() else {
                            eprintln!("[SHOP] REJECT sell from unauthenticated {src}");
                            continue;
                        };
                        if !shop_client_allowed(&clients, &player_key) {
                            continue;
                        }
                        if payload.len() < 6 {
                            continue;
                        }
                        // Client sends ONLY req_id + item_id_num; the panel verifies
                        // actual inventory removal before any coin is credited.
                        let req_id = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                        let item_id_num = u16::from_le_bytes([payload[4], payload[5]]);
                        let (exact_name, online_in_game) = match clients.get_mut(&player_key) {
                            Some(c) => {
                                c.last_seen = Instant::now();
                                let online = c
                                    .pos_seen
                                    .map(|t| t.elapsed() <= shop::SHOP_ONLINE_WINDOW)
                                    .unwrap_or(false);
                                (c.name.clone(), online)
                            }
                            None => continue,
                        };
                        let token = panel_token.clone();
                        let outcome = shop_engine.sell_at(
                            &player_key,
                            &exact_name,
                            req_id,
                            item_id_num,
                            online_in_game,
                            Instant::now(),
                            move |name, key, qty| take_via_panel(&token, name, key, qty),
                        );
                        eprintln!(
                            "[SHOP] {} player={player_key} sell_item_id={item_id_num} req={req_id} ok={} balance={} msg={:?}",
                            if outcome.ok { "SELL_OK" } else { "SELL_REJECT" },
                            outcome.ok,
                            outcome.new_balance,
                            outcome.message
                        );
                        encode_shop_sell_res(&mut send_buf, req_id, outcome.ok, outcome.new_balance, &outcome.message);
                        let _ = socket.send_to(&send_buf, src);
                    }
                    PKT_EXT_JOIN => {
                        // C -> S: [u8 room_len][room_id][u8 name_len][name][u8 dim][f32 x][f32 y][f32 z]
                        if payload.len() < 2 {
                            continue;
                        }
                        let rlen = payload[0] as usize;
                        if rlen == 0 || payload.len() < 1 + rlen + 1 {
                            continue;
                        }
                        let room_id = String::from_utf8_lossy(&payload[1..1 + rlen])
                            .trim()
                            .to_ascii_lowercase();
                        if !is_safe_room_id(&room_id) {
                            send_error(&socket, src, "Invalid external voice room_id.", &mut send_buf);
                            continue;
                        }
                        let n_off = 1 + rlen;
                        let nlen = payload[n_off] as usize;
                        if nlen == 0 || nlen > 32 || payload.len() < n_off + 1 + nlen + 13 {
                            continue;
                        }
                        let name = String::from_utf8_lossy(&payload[n_off + 1..n_off + 1 + nlen])
                            .trim()
                            .to_string();
                        let name_lc = name.to_ascii_lowercase();
                        if !is_safe_player_key(&name_lc) {
                            send_error(&socket, src, "Invalid player name.", &mut send_buf);
                            continue;
                        }
                        let p_off = n_off + 1 + nlen;
                        let dim = payload[p_off];
                        let x = f32::from_le_bytes([payload[p_off + 1], payload[p_off + 2], payload[p_off + 3], payload[p_off + 4]]);
                        let y = f32::from_le_bytes([payload[p_off + 5], payload[p_off + 6], payload[p_off + 7], payload[p_off + 8]]);
                        let z = f32::from_le_bytes([payload[p_off + 9], payload[p_off + 10], payload[p_off + 11], payload[p_off + 12]]);
                        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                            continue;
                        }
                        let ext_key = format!("{room_id}|{name_lc}");
                        if !clients.contains_key(&ext_key) {
                            let ext_total = clients.values().filter(|c| c.room != DEFAULT_ROOM).count();
                            let room_total = clients.values().filter(|c| c.room == room_id).count();
                            if ext_total >= MAX_EXT_CLIENTS || room_total >= MAX_EXT_PER_ROOM {
                                send_error(&socket, src, "External voice room is full.", &mut send_buf);
                                continue;
                            }
                        }
                        let token = match generate_random_token() {
                            Ok(t) => t,
                            Err(err) => {
                                send_error(&socket, src, &err, &mut send_buf);
                                continue;
                            }
                        };
                        let prev = clients.get(&ext_key).cloned();
                        if let Some(p) = &prev {
                            if p.addr != src {
                                addr_to_name.remove(&p.addr);
                            }
                        }
                        clients.insert(
                            ext_key.clone(),
                            Client {
                                name: name.clone(),
                                room: room_id.clone(),
                                addr: src,
                                token,
                                is_admin: false,
                                team: prev.as_ref().map(|p| p.team.clone()).unwrap_or_default(),
                                team_mode: prev.as_ref().map(|p| p.team_mode).unwrap_or(0),
                                pos: PlayerPos { x, y, z, yaw_deg: 0.0, dim },
                                has_pos: true,
                                pos_seen: Some(Instant::now()),
                                caps: CAP_ADPCM_16K,
                                last_seen: Instant::now(),
                                last_spoke: None,
                            },
                        );
                        addr_to_name.insert(src, ext_key);
                        eprintln!("[EXT_VOICE] JOIN room={room_id} name={name:?} from={src}");
                        write_header(&mut send_buf, PKT_EXT_OK);
                        send_buf.extend_from_slice(&token);
                        let rb = room_id.as_bytes();
                        send_buf.push(rb.len() as u8);
                        send_buf.extend_from_slice(rb);
                        let nb = name.as_bytes();
                        send_buf.push(nb.len().min(32) as u8);
                        send_buf.extend_from_slice(&nb[..nb.len().min(32)]);
                        let _ = socket.send_to(&send_buf, src);
                        broadcast_room_codec_caps(&socket, &clients, &room_id, &mut send_buf);
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                    }
                    PKT_EXT_POS => {
                        let Some(key) = addr_to_name.get(&src).cloned() else { continue };
                        if payload.len() < 13 {
                            continue;
                        }
                        let dim = payload[0];
                        let x = f32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
                        let y = f32::from_le_bytes([payload[5], payload[6], payload[7], payload[8]]);
                        let z = f32::from_le_bytes([payload[9], payload[10], payload[11], payload[12]]);
                        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                            continue;
                        }
                        if let Some(c) = clients.get_mut(&key) {
                            // Never allow external position updates to touch freedom_smp clients.
                            if c.room != DEFAULT_ROOM {
                                c.pos = PlayerPos { x, y, z, yaw_deg: 0.0, dim };
                                c.has_pos = true;
                                c.pos_seen = Some(Instant::now());
                                c.last_seen = Instant::now();
                            }
                        }
                    }
                    _ => {}
                }
            }
            Err(_) => {
                if last_gc.elapsed() >= Duration::from_secs(15) {
                    last_gc = Instant::now();
                    let stale: Vec<String> = clients
                        .iter()
                        .filter(|(_, c)| c.last_seen.elapsed() > Duration::from_secs(60))
                        .map(|(k, _)| k.clone())
                        .collect();
                    let removed = !stale.is_empty();
                    let mut touched_rooms: HashSet<String> = HashSet::new();
                    for k in stale {
                        if let Some(c) = clients.remove(&k) {
                            addr_to_name.remove(&c.addr);
                            touched_rooms.insert(c.room);
                        }
                    }
                    if removed {
                        for r in &touched_rooms {
                            broadcast_room_codec_caps(&socket, &clients, r, &mut send_buf);
                        }
                        send_roster_to_all(&socket, &clients, &server_muted, &teams, &mut send_buf);
                        sync_npc_listeners(&clients);
                    }
                    let now_inst = Instant::now();
                    pair_fails.retain(|_, (_, since)| now_inst.duration_since(*since) < PAIR_FAIL_WINDOW);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn legacy_package_paths_remap_to_hub_when_present() {
        let hub = "/data/user/0/org.pumpkinpocket.hub";
        let shop = "/data/user/0/org.pumpkinpocket/files/pumpkin-server/data";
        let kv = "/data/data/org.pumpkinpocket/files/pumpkin-server/features/kv.json";
        if std::path::Path::new(hub).exists() {
            assert_eq!(
                remap_legacy_package_path(shop),
                "/data/user/0/org.pumpkinpocket.hub/files/pumpkin-server/data"
            );
            assert_eq!(
                remap_legacy_package_path(kv),
                "/data/user/0/org.pumpkinpocket.hub/files/pumpkin-server/features/kv.json"
            );
        } else {
            assert_eq!(remap_legacy_package_path(shop), shop);
        }
        // Unrelated paths are never rewritten.
        assert_eq!(remap_legacy_package_path("/tmp/x/shop"), "/tmp/x/shop");
    }

    #[test]
    fn panel_json_field_parsing_is_honest() {
        let ok = "{\"ok\":true,\"pending\":false,\"error\":\"\"}";
        assert_eq!(json_bool_field(ok, "ok"), Some(true));
        assert_eq!(json_bool_field(ok, "pending"), Some(false));
        let pend = "{\"ok\":false,\"pending\":true,\"error\":\"Delivery unconfirmed\"}";
        assert_eq!(json_bool_field(pend, "ok"), Some(false));
        assert_eq!(json_bool_field(pend, "pending"), Some(true));
        assert_eq!(json_str_field(pend, "error").as_deref(), Some("Delivery unconfirmed"));
        assert_eq!(json_bool_field("{\"ok\": true}", "ok"), Some(true));
        assert_eq!(json_bool_field("not json", "ok"), None);
    }

    #[test]
    fn shop_client_allowed_requires_default_room_and_no_pipe() {
        let mut clients = HashMap::new();
        let c = mock_client("don_gamer");
        clients.insert("don_gamer".to_string(), c);
        assert!(shop_client_allowed(&clients, "don_gamer"));
        assert!(!shop_client_allowed(&clients, "don_gamer|guest"));
        let mut other = mock_client("other");
        other.room = "ext_0123456789ab".to_string();
        clients.insert("other".to_string(), other);
        assert!(!shop_client_allowed(&clients, "other"));
        assert!(!shop_client_allowed(&clients, "missing"));
    }

    #[test]
    fn random_tokens_are_unique_and_nonzero() {
        let a = generate_random_token().unwrap();
        let b = generate_random_token().unwrap();
        assert!(a.iter().any(|&x| x != 0));
        assert!(b.iter().any(|&x| x != 0));
        assert!(!ct_eq(&a, &b));
        assert!(ct_eq(&a, &a));
    }

    #[test]
    fn token_store_round_trips_and_skips_bad_lines() {
        let dir = std::env::temp_dir().join(format!("pv_tok_test_{}", unix_now()));
        let path = dir.to_string_lossy().to_string();
        let mut map = HashMap::new();
        let t1 = generate_random_token().unwrap();
        let t2 = generate_random_token().unwrap();
        map.insert("don_gamer".to_string(), t1);
        map.insert(".lonelybug6477".to_string(), t2);
        save_tokens(&path, &map).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"badline\ninvalid=1234\n")
            .unwrap();
        let loaded = load_tokens(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.len(), 2);
        assert!(ct_eq(&loaded["don_gamer"], &t1));
        assert!(ct_eq(&loaded[".lonelybug6477"], &t2));
    }

    #[test]
    fn pair_rate_limit_blocks_after_five_failures() {
        let mut fails = HashMap::new();
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        let now = Instant::now();
        for _ in 0..PAIR_MAX_FAILS {
            assert!(!is_pair_rate_limited(&fails, ip, "don_gamer", now));
            record_pair_fail(&mut fails, ip, "don_gamer", now);
        }
        assert!(is_pair_rate_limited(&fails, ip, "don_gamer", now));
        assert!(!is_pair_rate_limited(&fails, ip, "other", now));
    }

    #[test]
    fn verify_pair_code_checks_value_and_ttl() {
        let path = std::env::temp_dir()
            .join(format!("pv_kv_test_{}.json", unix_now()))
            .to_string_lossy()
            .to_string();
        let now = unix_now();
        let json = format!(
            "{{\"p:don_gamer:voice_code\":\"4321\",\"p:don_gamer:voice_code_ts\":\"{now}\",\"p:old:voice_code\":\"1111\",\"p:old:voice_code_ts\":\"{}\"}}",
            now.saturating_sub(PAIR_CODE_TTL_SECS + 10)
        );
        std::fs::write(&path, json).unwrap();
        assert!(verify_pair_code("DON_GAMER", "4321", &path).is_ok());
        assert!(verify_pair_code("DON_GAMER", "9999", &path).is_err());
        assert!(verify_pair_code("old", "1111", &path).is_err());
        assert!(verify_pair_code("DON_GAMER", "abcd", &path).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn auto_detect_finds_exact_player_by_code_only() {
        let path = std::env::temp_dir()
            .join(format!("pv_kv_auto_{}.json", unix_now()))
            .to_string_lossy()
            .to_string();
        let now = unix_now();
        let json = format!(
            "{{\"p:.lonelybug6477:voice_code\":\"2054\",\"p:.lonelybug6477:voice_code_ts\":\"{now}\",\"voice_last_code_.LonelyBug6477\":\"2054\",\"p:a:voice_code\":\"7777\",\"p:a:voice_code_ts\":\"{now}\",\"p:b:voice_code\":\"7777\",\"p:b:voice_code_ts\":\"{now}\",\"p:exp:voice_code\":\"3333\",\"p:exp:voice_code_ts\":\"{}\"}}",
            now.saturating_sub(PAIR_CODE_TTL_SECS + 10)
        );
        std::fs::write(&path, json).unwrap();
        assert_eq!(find_player_by_pair_code("2054", &path).unwrap(), ".LonelyBug6477");
        assert!(find_player_by_pair_code("9999", &path).is_err());
        assert!(find_player_by_pair_code("3333", &path).is_err());
        assert!(find_player_by_pair_code("7777", &path).is_err());
        assert!(find_player_by_pair_code("12ab", &path).is_err());
        let _ = std::fs::remove_file(&path);
    }

    fn mock_client(name: &str) -> Client {
        Client {
            name: name.to_string(),
            room: default_room(),
            addr: "127.0.0.1:12345".parse().unwrap(),
            token: [0u8; 32],
            is_admin: false,
            team: String::new(),
            team_mode: 0,
            pos: PlayerPos::default(),
            has_pos: false,
            pos_seen: None,
            caps: CAP_ADPCM_16K,
            last_seen: Instant::now(),
            last_spoke: None,
        }
    }

    #[test]
    fn room_codec_caps_falls_back_in_mixed_rooms() {
        let mut clients = HashMap::new();
        let mut opus_a = mock_client("alice");
        opus_a.caps = CAPS_OPUS_FULL;
        let mut opus_b = mock_client("bob");
        opus_b.caps = CAP_ADPCM_16K | CAP_OPUS_16K | CAP_INBAND_FEC | CAP_DTX;
        clients.insert("alice".into(), opus_a);
        clients.insert("bob".into(), opus_b);
        let eff_opus = room_codec_caps(&clients, DEFAULT_ROOM);
        if has_opus() {
            assert_ne!(eff_opus & CAP_OPUS_16K, 0);
            assert_eq!(eff_opus & CAP_OPUS_24K, 0);
        } else {
            assert_eq!(eff_opus, CAP_ADPCM_16K);
        }
        // Adding a legacy ADPCM-only client drops the room cleanly to ADPCM.
        clients.insert("legacy".into(), mock_client("legacy"));
        assert_eq!(room_codec_caps(&clients, DEFAULT_ROOM), CAP_ADPCM_16K);
        // External rooms are negotiated independently.
        let mut ext = mock_client("eve");
        ext.room = "ext_room_123".into();
        ext.caps = CAPS_OPUS_FULL;
        clients.insert("ext_room_123|eve".into(), ext);
        if has_opus() {
            assert_eq!(room_codec_caps(&clients, "ext_room_123"), CAPS_OPUS_FULL);
        }
    }

    #[test]
    fn external_voice_rooms_reject_freedom_smp_and_scope_teams() {
        assert!(!is_safe_room_id("freedom_smp"));
        assert!(!is_safe_room_id(""));
        assert!(!is_safe_room_id("ab"));
        assert!(!is_safe_room_id("Bad Room!"));
        assert!(is_safe_room_id("ext_0123456789ab"));
        assert!(is_safe_room_id("smp_myserver_1a2b"));
        assert_eq!(client_team_id("freedom_smp", "red"), "red");
        assert_eq!(client_team_id("ext_aaa111", "red"), "ext_aaa111|red");
        assert_eq!(display_team_name("ext_aaa111|red"), "red");
        assert_eq!(display_team_name("red"), "red");
        assert_ne!(client_team_id("ext_aaa111", "red"), client_team_id("ext_bbb222", "red"));
        assert_ne!(client_team_id("ext_aaa111", "red"), client_team_id("freedom_smp", "red"));
    }

    fn encode_pos_entry(out: &mut Vec<u8>, name: &str, x: f32, y: f32, z: f32, yaw: f32, dim: u8) {
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
        out.extend_from_slice(&z.to_le_bytes());
        out.extend_from_slice(&yaw.to_le_bytes());
        out.push(dim);
    }

    #[test]
    fn pos_feed_matches_java_and_bedrock_names_case_insensitively() {
        let mut clients = HashMap::new();
        clients.insert("don_gamer".into(), mock_client("DON_GAMER"));
        clients.insert(".lonelybug6477".into(), mock_client(".LonelyBug6477"));
        let mut payload = vec![2u8];
        encode_pos_entry(&mut payload, "DON_GAMER", 100.0, 64.0, -20.0, 90.0, 0);
        encode_pos_entry(&mut payload, ".LonelyBug6477", 110.0, 64.0, -20.0, 180.0, 0);
        assert_eq!(apply_pos_payload(&mut clients, &payload), 2);
        let don = &clients["don_gamer"];
        assert!(don.has_pos);
        assert_eq!(don.pos.x, 100.0);
        assert_eq!(don.pos.z, -20.0);
        assert_eq!(don.pos.yaw_deg, 90.0);
        let bug = &clients[".lonelybug6477"];
        assert!(bug.has_pos);
        assert_eq!(bug.pos.x, 110.0);

        // Movement updates the same client smoothly and unknown names are ignored.
        let mut move_payload = vec![2u8];
        encode_pos_entry(&mut move_payload, "don_gamer", 103.0, 64.0, -20.0, 90.0, 0);
        encode_pos_entry(&mut move_payload, "Ghost", 1.0, 2.0, 3.0, 0.0, 0);
        assert_eq!(apply_pos_payload(&mut clients, &move_payload), 1);
        assert_eq!(clients["don_gamer"].pos.x, 103.0);

        // Spatial spacing responds to the updated position.
        let (gain, _, dist) = compute_spatial(
            clients["don_gamer"].pos,
            clients[".lonelybug6477"].pos,
            VoiceRange::Normal,
        );
        assert!((dist - 7.0).abs() < 0.01);
        assert!(gain > 0.0 && gain <= 1.0);

        // Truncated payloads are rejected safely.
        assert_eq!(apply_pos_payload(&mut clients, &[1u8, 5u8, b'a']), 0);
    }

    #[test]
    fn team_roles_invite_only_kick_promote_leave_disband() {
        let mut teams = HashMap::new();
        let mut clients = HashMap::new();
        clients.insert("alice".into(), mock_client("Alice"));
        clients.insert("bob".into(), mock_client("Bob"));
        clients.insert("charlie".into(), mock_client("Charlie"));
        clients.insert("mallory".into(), mock_client("Mallory"));

        // Creator becomes Leader
        assert_eq!(team_join_or_create(&mut teams, &mut clients, "alice", "alpha", false).unwrap(), ROLE_LEADER);
        // Uninvited stranger blocked from joining private team
        assert!(team_join_or_create(&mut teams, &mut clients, "mallory", "alpha", false).is_err());
        // Invited members join as Member
        assert_eq!(team_join_or_create(&mut teams, &mut clients, "bob", "alpha", true).unwrap(), ROLE_MEMBER);
        assert_eq!(team_join_or_create(&mut teams, &mut clients, "charlie", "alpha", true).unwrap(), ROLE_MEMBER);

        // Member cannot kick or promote
        assert!(team_manage(&mut teams, &mut clients, "bob", TEAM_ACT_KICK, "charlie").is_err());
        assert!(team_manage(&mut teams, &mut clients, "bob", TEAM_ACT_PROMOTE, "charlie").is_err());

        // Leader promotes Bob to Co-Leader; Co-Leader can kick Member but not Leader
        assert!(team_manage(&mut teams, &mut clients, "alice", TEAM_ACT_PROMOTE, "bob").is_ok());
        assert_eq!(member_role(&teams, "alpha", "bob"), ROLE_COLEADER);
        assert!(team_manage(&mut teams, &mut clients, "bob", TEAM_ACT_KICK, "alice").is_err());
        assert!(team_manage(&mut teams, &mut clients, "bob", TEAM_ACT_KICK, "charlie").is_ok());
        assert!(clients["charlie"].team.is_empty());

        // Leader leaves -> Co-Leader auto-promoted to Leader
        assert!(team_manage(&mut teams, &mut clients, "alice", TEAM_ACT_LEAVE, "").is_ok());
        assert_eq!(member_role(&teams, "alpha", "bob"), ROLE_LEADER);

        // Leader disbands -> clears remaining members and removes team
        assert!(team_manage(&mut teams, &mut clients, "bob", TEAM_ACT_DISBAND, "").is_ok());
        assert!(clients["bob"].team.is_empty());
        assert!(!teams.contains_key("alpha"));
    }

    /// (f) Backward compatibility: a simulated v1.6.0 client (PKT_AUTH, PKT_PING,
    /// PKT_AUDIO_UP, PKT_TEAM_SET only) must work normally against the live relay
    /// and receive ZERO shop packets; unauthenticated shop requests get no reply.
    #[test]
    fn v160_client_gets_no_shop_traffic_but_v170_sync_works() {
        use std::process::{Command, Stdio};

        let dir = std::env::temp_dir().join(format!("pv_v160_test_{}_{}", std::process::id(), unix_now()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("shop")).unwrap();
        std::fs::write(dir.join("kv.json"), "{}").unwrap();
        let token = [7u8; 32];
        std::fs::write(dir.join("tokens.db"), format!("don_gamer={}\n", to_hex(&token))).unwrap();

        let port = 26000u16 + (((std::process::id() * 31) as u64 + (unix_now() % 997)) % 4000) as u16;
        let bind = format!("127.0.0.1:{port}");
        let bin_path = std::env::var("CARGO_BIN_EXE_pumpkin-voice-relay")
            .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/debug/pumpkin-voice-relay").to_string());
        if !std::path::Path::new(&bin_path).exists() {
            // `cargo test` compiles the harness but not always the plain binary.
            let workspace = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
            let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string()))
                .args(["build", "-p", "pumpkin-voice-relay", "--bin", "pumpkin-voice-relay"])
                .current_dir(workspace)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("cargo build relay for integration test");
            assert!(status.success(), "cargo build relay failed for integration test");
        }
        let mut child = Command::new(bin_path)
            .env("PV_BIND", &bind)
            .env("PV_KV_PATH", dir.join("kv.json").to_string_lossy().as_ref())
            .env("PV_TOKEN_STORE", dir.join("tokens.db").to_string_lossy().as_ref())
            .env("PV_SHOP_DIR", dir.join("shop").to_string_lossy().as_ref())
            .env("PV_ADMINS", "don_gamer")
            .env("PV_PANEL_TOKEN", "test-panel-token")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn relay");

        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.connect(&bind).unwrap();
        client.set_read_timeout(Some(Duration::from_millis(150))).ok();
        let mut buf = Vec::with_capacity(256);
        let mut packet_types = |sock: &UdpSocket, window: Duration| -> Vec<u8> {
            let deadline = Instant::now() + window;
            let mut types = Vec::new();
            let mut recv = [0u8; 2048];
            while Instant::now() < deadline {
                match sock.recv_from(&mut recv) {
                    Ok((len, _)) => {
                        if let Some((t, _)) = parse_header(&recv[..len]) {
                            types.push(t);
                        }
                    }
                    Err(_) => {}
                }
            }
            types
        };

        // Wait until the relay answers PING (v1.6.0 keepalive path).
        let ready_deadline = Instant::now() + Duration::from_secs(5);
        let relay_up = loop {
            write_header(&mut buf, PKT_PING);
            let _ = client.send_to(&buf, &bind);
            let mut recv = [0u8; 64];
            if let Ok((len, _)) = client.recv_from(&mut recv) {
                if let Some((PKT_PING, _)) = parse_header(&recv[..len]) {
                    break true;
                }
            }
            if Instant::now() >= ready_deadline {
                break false;
            }
        };

        let mut v160_types: Vec<u8> = Vec::new();
        if relay_up {
            // v1.6.0 saved-token auth.
            write_header(&mut buf, PKT_AUTH);
            buf.extend_from_slice(&token);
            buf.push(9);
            buf.extend_from_slice(b"DON_GAMER");
            let _ = client.send_to(&buf, &bind);
            v160_types.extend(packet_types(&client, Duration::from_millis(700)));

            // v1.6.0 team set.
            write_header(&mut buf, PKT_TEAM_SET);
            buf.push(2);
            buf.push(5);
            buf.extend_from_slice(b"squad");
            let _ = client.send_to(&buf, &bind);

            // v1.6.0 audio up (empty ADPCM frame, no listeners).
            write_header(&mut buf, PKT_AUDIO_UP);
            buf.extend_from_slice(&1u32.to_le_bytes());
            buf.push(1);
            buf.push(0);
            buf.extend_from_slice(&0u16.to_le_bytes());
            let _ = client.send_to(&buf, &bind);

            // v1.6.0 ping.
            write_header(&mut buf, PKT_PING);
            let _ = client.send_to(&buf, &bind);
            v160_types.extend(packet_types(&client, Duration::from_millis(900)));
        }

        // Unauthenticated shop requests must be silently rejected.
        let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
        stranger.connect(&bind).unwrap();
        stranger.set_read_timeout(Some(Duration::from_millis(120))).ok();
        write_header(&mut buf, PKT_SHOP_SYNC_REQ);
        buf.push(0);
        let _ = stranger.send_to(&buf, &bind);
        buf.clear();
        encode_shop_buy_req(&mut buf, 1, 1);
        let _ = stranger.send_to(&buf, &bind);
        buf.clear();
        encode_shop_sell_req(&mut buf, 1, 3);
        let _ = stranger.send_to(&buf, &bind);
        let stranger_types = packet_types(&stranger, Duration::from_millis(700));

        // Authenticated v1.7.0 sync works and returns the seeded catalog.
        let mut sync_ok = false;
        if relay_up {
            write_header(&mut buf, PKT_SHOP_SYNC_REQ);
            buf.push(0);
            let _ = client.send_to(&buf, &bind);
            // ROSTER broadcasts may arrive first — keep reading until SYNC_RES.
            let mut recv = [0u8; 2048];
            let sync_deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < sync_deadline && !sync_ok {
                if let Ok((len, _)) = client.recv_from(&mut recv) {
                    if let Some((PKT_SHOP_SYNC_RES, payload)) = parse_header(&recv[..len]) {
                        if let Some((balance, page, total, items)) = decode_shop_sync_res(payload) {
                            sync_ok = balance == 0 && page == 0 && total >= 1 && items.len() == 10;
                        }
                    }
                }
            }
        }

        // v1.7.0 compatibility: the frozen v1 BUY packet (0x62/0x63) still works.
        // This test client has no fresh PKT_POS and 0 coins, so it must be rejected
        // (offline first), proving the v1 path is alive without granting anything.
        let mut v1_buy_rejected = false;
        if relay_up {
            buf.clear();
            encode_shop_buy_req(&mut buf, 99, 1);
            let _ = client.send_to(&buf, &bind);
            let mut recv = [0u8; 2048];
            let buy_deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < buy_deadline && !v1_buy_rejected {
                if let Ok((len, _)) = client.recv_from(&mut recv) {
                    if let Some((PKT_SHOP_BUY_RES, payload)) = parse_header(&recv[..len]) {
                        if let Some((req_id, ok, _, _)) = decode_shop_buy_res(payload) {
                            v1_buy_rejected = req_id == 99 && !ok;
                        }
                    }
                }
            }
        }

        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(relay_up, "relay did not answer PKT_PING within 5s");
        assert!(v1_buy_rejected, "v1.7.0 PKT_SHOP_BUY_REQ (0x62) must still be answered by the relay");
        assert!(
            v160_types.contains(&PKT_AUTH_OK),
            "v1.6.0 AUTH must succeed, got packet types {v160_types:02x?}"
        );
        assert!(
            v160_types.iter().all(|t| !(0x60..=0x63).contains(t)),
            "v1.6.0 client received shop packets: {v160_types:02x?}"
        );
        assert!(stranger_types.is_empty(), "unauthenticated shop sender got replies: {stranger_types:02x?}");
        assert!(sync_ok, "authenticated PKT_SHOP_SYNC_REQ must return seeded catalog");
    }
}

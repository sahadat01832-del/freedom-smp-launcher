//! Server-authoritative in-game shop economy for `pumpkin-voice-relay` (v1.7.0).
//! Zero external crates: catalog/balances are plain JSON files in `PV_SHOP_DIR`,
//! rewritten atomically (tmp -> fsync -> rename, mode 0600) and auto-reloaded
//! when their mtime changes, so Web Panel edits apply within ~1s without a relay restart.
//! The client is never trusted: buys reference only `(req_id, item_id_num)` and the
//! price/quantity/item-key always come from `shop_catalog.json` on the server.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pumpkin_voice_core::protocol::{ShopSyncItem, ShopSyncItemV2};

/// Delivery result: a definitive rejection may safely refund the coins, while
/// `Pending` (timeout / unconfirmed) must NOT auto-refund because the items
/// may already have been delivered.
#[derive(Clone, Debug, PartialEq)]
pub enum DeliveryError {
    Rejected(String),
    Pending(String),
}

pub const SHOP_REPLAY_TTL: Duration = Duration::from_secs(60);
pub const SHOP_BUY_COOLDOWN: Duration = Duration::from_millis(1500);
pub const SHOP_ONLINE_WINDOW: Duration = Duration::from_secs(10);
/// Maximum encoded `PKT_SHOP_SYNC_RES` datagram size (header + payload), fragments stay tiny.
pub const SHOP_PAGE_MAX_BYTES: usize = 1050;

#[derive(Clone, Debug, PartialEq)]
pub struct ShopItem {
    pub id: u16,
    pub item_key: String,
    pub name: String,
    pub category: String,
    pub qty: u16,
    /// Buy price in coins; `0` means sell-only (not buyable).
    pub price: u32,
    /// Sell-back price in coins for the full `qty` stack; `0` means not sellable.
    pub sell_price: u32,
    pub enabled: bool,
}

/// Consumer-safe defaults migrated into legacy (v1) catalogs that lack `sell_price`.
fn default_sell_price_for(item_key: &str) -> u32 {
    match item_key {
        "diamond" => 80,
        "iron_ingot" => 25,
        "ender_pearl" => 30,
        "obsidian" => 25,
        "cooked_beef" => 15,
        _ => 0,
    }
}

#[derive(Clone, Debug)]
pub struct BuyOutcome {
    pub ok: bool,
    pub new_balance: i64,
    pub message: String,
}

/// `item_key` must be a bare Minecraft item id (`^[a-z0-9_]+$`) — blocks command injection.
pub fn is_valid_item_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Exact in-game player name (`^[A-Za-z0-9_.]{1,32}$`) used in the `give` command.
pub fn is_valid_player_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Cross-process POSIX record lock (`fcntl F_SETLKW`) matching the Java
/// `FileChannel.lock()` used by PumpkinPocket, so relay and panel exclude each
/// other during read-modify-write of the shared shop files.
struct FileLockGuard {
    file: std::fs::File,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            unsafe {
                let mut fl: libc::flock = std::mem::zeroed();
                fl.l_type = libc::F_UNLCK as libc::c_short;
                fl.l_whence = libc::SEEK_SET as libc::c_short;
                libc::fcntl(self.file.as_raw_fd(), libc::F_SETLK, &fl);
            }
        }
    }
}

#[cfg(unix)]
fn lock_exclusive(path: &std::path::Path) -> std::io::Result<FileLockGuard> {
    use std::os::unix::io::AsRawFd;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(path)?;
    let mut fl: libc::flock = unsafe { std::mem::zeroed() };
    fl.l_type = libc::F_WRLCK as libc::c_short;
    fl.l_whence = libc::SEEK_SET as libc::c_short;
    fl.l_start = 0;
    fl.l_len = 0;
    loop {
        let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLKW, &fl) };
        if rc == 0 {
            break;
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
    Ok(FileLockGuard { file })
}

#[cfg(not(unix))]
fn lock_exclusive(path: &std::path::Path) -> std::io::Result<FileLockGuard> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(path)?;
    Ok(FileLockGuard { file })
}

/// Atomic file write: `write unique .tmp -> fsync -> rename`, mode 0600 on the final file.
fn atomic_write(path: &std::path::Path, body: &str) -> std::io::Result<()> {
    // PID-suffixed temp file keeps concurrent writers from clobbering each other's temp.
    let tmp = PathBuf::from(format!("{}.tmp.{}", path.to_string_lossy(), std::process::id()));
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        // The relay runs as root, while the PumpkinPocket app (uid 10234 on hub,
        // 10233 on legacy) must read/write these files inside its private data dir.
        // Inherit the parent directory's actual owner so any package UID works.
        if let Some(parent) = path.parent() {
            if let Ok(meta) = std::fs::metadata(parent) {
                let _ = std::os::unix::fs::chown(path, Some(meta.uid()), Some(meta.gid()));
            }
        }
    }
    Ok(())
}

fn mtime_of(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

/// Minimal `"key": "value"` string reader for one flat JSON object.
fn field_str(obj: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = obj.find(&needle)?;
    let after = &obj[idx + needle.len()..];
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
                let start = i;
                let mut end = i + 1;
                while end < bytes.len() && (bytes[end] & 0xC0) == 0x80 {
                    end += 1;
                }
                out.push_str(std::str::from_utf8(&bytes[start..end]).unwrap_or(""));
                i = end;
            }
        }
    }
    None
}

fn field_i64(obj: &str, key: &str) -> Option<i64> {
    let needle = format!("\"{key}\"");
    let idx = obj.find(&needle)?;
    let after = &obj[idx + needle.len()..];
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

fn field_bool(obj: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let idx = obj.find(&needle)?;
    let after = &obj[idx + needle.len()..];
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

/// Splits a JSON array text into its top-level object substrings.
fn json_objects(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'{' {
            i += 1;
            continue;
        }
        let start = i;
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if esc {
                    esc = false;
                } else if b == b'\\' {
                    esc = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
                if depth == 0 {
                    out.push(text[start..=i].to_string());
                    i += 1;
                    break;
                }
            }
            i += 1;
        }
        if depth != 0 {
            break;
        }
    }
    out
}

fn parse_catalog(text: &str) -> Vec<ShopItem> {
    let mut items = Vec::new();
    for obj in json_objects(text) {
        let Some(id) = field_i64(&obj, "id") else { continue };
        if id <= 0 || id > u16::MAX as i64 {
            continue;
        }
        let Some(item_key) = field_str(&obj, "item_key") else { continue };
        if item_key.is_empty() {
            continue;
        }
        items.push(ShopItem {
            id: id as u16,
            name: field_str(&obj, "name").filter(|s| !s.is_empty()).unwrap_or_else(|| item_key.clone()),
            category: field_str(&obj, "category").unwrap_or_default(),
            qty: field_i64(&obj, "qty").unwrap_or(1).clamp(1, 64) as u16,
            price: field_i64(&obj, "price").unwrap_or(0).clamp(0, u32::MAX as i64) as u32,
            sell_price: field_i64(&obj, "sell_price").unwrap_or(0).clamp(0, u32::MAX as i64) as u32,
            enabled: field_bool(&obj, "enabled").unwrap_or(true),
            item_key,
        });
    }
    items.sort_by_key(|i| i.id);
    items
}

fn parse_balances(text: &str) -> HashMap<String, i64> {
    let mut map = HashMap::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        // Parse the string key.
        let mut j = i + 1;
        let mut key = String::new();
        let mut closed = false;
        while j < bytes.len() {
            match bytes[j] {
                b'"' => {
                    closed = true;
                    break;
                }
                b'\\' if j + 1 < bytes.len() => {
                    key.push(bytes[j + 1] as char);
                    j += 2;
                }
                b => {
                    key.push(b as char);
                    j += 1;
                }
            }
        }
        if !closed {
            break;
        }
        let mut k = j + 1;
        while k < bytes.len() && (bytes[k] as char).is_ascii_whitespace() {
            k += 1;
        }
        if k < bytes.len() && bytes[k] == b':' {
            k += 1;
            while k < bytes.len() && (bytes[k] as char).is_ascii_whitespace() {
                k += 1;
            }
            let start = k;
            if k < bytes.len() && bytes[k] == b'-' {
                k += 1;
            }
            while k < bytes.len() && bytes[k].is_ascii_digit() {
                k += 1;
            }
            if k > start {
                if let Ok(v) = text[start..k].parse::<i64>() {
                    if !key.is_empty() {
                        map.insert(key.to_ascii_lowercase(), v);
                    }
                }
            }
            i = k;
        } else {
            i = j + 1;
        }
    }
    map
}

fn catalog_to_json(items: &[ShopItem]) -> String {
    let mut out = String::from("[\n");
    for (n, it) in items.iter().enumerate() {
        if n > 0 {
            out.push_str(",\n");
        }
        out.push_str(&format!(
            "  {{\"id\": {}, \"item_key\": \"{}\", \"name\": \"{}\", \"category\": \"{}\", \"qty\": {}, \"price\": {}, \"sell_price\": {}, \"enabled\": {}}}",
            it.id,
            json_escape(&it.item_key),
            json_escape(&it.name),
            json_escape(&it.category),
            it.qty,
            it.price,
            it.sell_price,
            if it.enabled { "true" } else { "false" }
        ));
    }
    out.push_str("\n]\n");
    out
}

fn balances_to_json(balances: &HashMap<String, i64>) -> String {
    let mut keys: Vec<&String> = balances.keys().collect();
    keys.sort();
    let mut out = String::from("{\n");
    for (n, k) in keys.iter().enumerate() {
        if n > 0 {
            out.push_str(",\n");
        }
        out.push_str(&format!("  \"{}\": {}", json_escape(k), balances[*k]));
    }
    out.push_str("\n}\n");
    out
}

fn seed_catalog() -> Vec<ShopItem> {
    // (item_key, name, category, qty, buy_price, sell_price) — sell prices only on
    // safe stackables; special/non-stackable items stay sell_price=0 until an admin opts in.
    let seed: [(&str, &str, &str, u16, u32, u32); 10] = [
        ("golden_apple", "Golden Apple", "Food", 4, 40, 0),
        ("ender_pearl", "Ender Pearl", "Utility", 8, 60, 30),
        ("diamond", "Diamond", "Minerals", 2, 250, 80),
        ("experience_bottle", "Experience Bottle", "Utility", 16, 80, 0),
        ("torch", "Torch", "Utility", 64, 20, 0),
        ("cooked_beef", "Cooked Beef", "Food", 32, 30, 15),
        ("iron_ingot", "Iron Ingot", "Minerals", 16, 120, 25),
        ("obsidian", "Obsidian", "Blocks", 8, 90, 25),
        ("firework_rocket", "Firework Rocket", "Utility", 16, 45, 0),
        ("totem_of_undying", "Totem of Undying", "Combat", 1, 500, 0),
    ];
    seed.iter()
        .enumerate()
        .map(|(i, (key, name, cat, qty, price, sell_price))| ShopItem {
            id: (i + 1) as u16,
            item_key: key.to_string(),
            name: name.to_string(),
            category: cat.to_string(),
            qty: *qty,
            price: *price,
            sell_price: *sell_price,
            enabled: true,
        })
        .collect()
}

fn elapsed(now: Instant, since: Instant) -> Duration {
    if now >= since {
        now.duration_since(since)
    } else {
        Duration::ZERO
    }
}

pub struct ShopEngine {
    dir: PathBuf,
    catalog: Vec<ShopItem>,
    catalog_mtime: Option<SystemTime>,
    balances: HashMap<String, i64>,
    balances_mtime: Option<SystemTime>,
    /// Idempotency cache scoped by (operation kind, player_key, req_id).
    seen_ops: HashMap<(String, String, u32), (Instant, BuyOutcome)>,
    last_buy_at: HashMap<String, Instant>,
    last_sell_at: HashMap<String, Instant>,
}

impl ShopEngine {
    /// Opens (creating if needed) the shop data directory and seeds the starter
    /// catalog only when `shop_catalog.json` is missing. Never panics on IO errors —
    /// an unreadable directory simply yields an empty catalog with 0 balances.
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let catalog_path = dir.join("shop_catalog.json");
        if !catalog_path.exists() {
            if let Err(e) = atomic_write(&catalog_path, &catalog_to_json(&seed_catalog())) {
                eprintln!("[SHOP] WARN could not seed catalog in {}: {e}", dir.display());
            }
        }
        let mut engine = Self {
            dir,
            catalog: Vec::new(),
            catalog_mtime: None,
            balances: HashMap::new(),
            balances_mtime: None,
            seen_ops: HashMap::new(),
            last_buy_at: HashMap::new(),
            last_sell_at: HashMap::new(),
        };
        engine.reload_if_changed();
        engine.migrate_sell_defaults();
        engine
    }

    /// One-time v1 -> v2 catalog migration: a legacy catalog file without any
    /// `sell_price` field gets safe defaults on stackables, then is rewritten
    /// atomically. Admin edits in the Web Panel always win afterwards.
    fn migrate_sell_defaults(&mut self) {
        if self.catalog.is_empty() {
            return;
        }
        let Ok(text) = std::fs::read_to_string(self.catalog_path()) else {
            return;
        };
        if text.contains("\"sell_price\"") {
            return;
        }
        for item in &mut self.catalog {
            item.sell_price = default_sell_price_for(&item.item_key);
        }
        if let Err(e) = self.save_catalog() {
            eprintln!("[SHOP] WARN sell_price migration persist failed: {e}");
        } else {
            eprintln!("[SHOP] migrated legacy catalog with default sell_price values");
        }
    }

    fn save_catalog(&mut self) -> std::io::Result<()> {
        let lock_path = self.dir.join("shop_catalog.json.lock");
        let _guard = match lock_exclusive(&lock_path) {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("[SHOP] WARN catalog lock failed: {e}");
                None
            }
        };
        let path = self.catalog_path();
        atomic_write(&path, &catalog_to_json(&self.catalog))?;
        self.catalog_mtime = mtime_of(&path);
        Ok(())
    }

    fn catalog_path(&self) -> PathBuf {
        self.dir.join("shop_catalog.json")
    }

    fn balances_path(&self) -> PathBuf {
        self.dir.join("shop_balances.json")
    }

    fn log_path(&self) -> PathBuf {
        self.dir.join("shop_log.jsonl")
    }

    /// Reloads catalog and balances from disk when their mtime changed
    /// (Web Panel writes are picked up within ~1s, no relay restart needed).
    pub fn reload_if_changed(&mut self) {
        let cpath = self.catalog_path();
        let cmtime = mtime_of(&cpath);
        if cmtime.is_some() && cmtime != self.catalog_mtime {
            if let Ok(text) = std::fs::read_to_string(&cpath) {
                self.catalog = parse_catalog(&text);
                self.catalog_mtime = cmtime;
            }
        }
        let bpath = self.balances_path();
        let bmtime = mtime_of(&bpath);
        if bmtime.is_some() && bmtime != self.balances_mtime {
            if let Ok(text) = std::fs::read_to_string(&bpath) {
                self.balances = parse_balances(&text);
                self.balances_mtime = bmtime;
            }
        }
    }

    pub fn prune(&mut self, now: Instant) {
        self.seen_ops.retain(|_, (at, _)| elapsed(now, *at) < SHOP_REPLAY_TTL);
        self.last_buy_at.retain(|_, at| elapsed(now, *at) < SHOP_BUY_COOLDOWN);
        self.last_sell_at.retain(|_, at| elapsed(now, *at) < SHOP_BUY_COOLDOWN);
    }

    pub fn balance(&mut self, player_key: &str) -> i64 {
        self.reload_if_changed();
        self.balances.get(player_key).copied().unwrap_or(0)
    }

    /// Sets a balance directly (used by tests; the Web Panel writes the file itself).
    pub fn set_balance(&mut self, player_key: &str, amount: i64) -> std::io::Result<()> {
        let key = player_key.to_ascii_lowercase();
        self.locked_balances(|engine| {
            engine.balances.insert(key.clone(), amount);
            engine.persist_balances()
        })
    }

    fn persist_balances(&mut self) -> std::io::Result<()> {
        let path = self.balances_path();
        atomic_write(&path, &balances_to_json(&self.balances))?;
        self.balances_mtime = mtime_of(&path);
        Ok(())
    }

    /// Runs `f` while holding the cross-process balances file lock, after
    /// re-reading `shop_balances.json` so concurrent panel/relay edits are kept.
    fn locked_balances<T, F>(&mut self, f: F) -> T
    where
        F: FnOnce(&mut Self) -> T,
    {
        let lock_path = self.dir.join("shop_balances.json.lock");
        let guard = match lock_exclusive(&lock_path) {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("[SHOP] WARN balance lock failed: {e}");
                None
            }
        };
        if let Ok(text) = std::fs::read_to_string(self.balances_path()) {
            self.balances = parse_balances(&text);
        }
        let out = f(self);
        drop(guard);
        out
    }

    /// Enabled items for `page`, greedily packed so every datagram stays under
    /// `SHOP_PAGE_MAX_BYTES`. Returns `(balance, page, total_pages, items)`.
    pub fn sync_page(&mut self, player_key: &str, page: u8) -> (i64, u8, u8, Vec<ShopSyncItem>) {
        self.reload_if_changed();
        let balance = self.balances.get(player_key).copied().unwrap_or(0);
        // v1 sync is buy-only: sell-only items (price == 0) have no v1 meaning.
        let enabled: Vec<&ShopItem> = self.catalog.iter().filter(|i| i.enabled && i.price > 0).collect();
        // Greedy page packing: 5B PV01 header + 11B sync header + per-item wire bytes.
        let mut pages: Vec<Vec<ShopSyncItem>> = Vec::new();
        let mut current: Vec<ShopSyncItem> = Vec::new();
        let mut current_len = 5 + 11usize;
        for item in &enabled {
            let sync = ShopSyncItem {
                item_id_num: item.id,
                item_key: item.item_key.clone(),
                display_name: item.name.clone(),
                category: item.category.clone(),
                qty: item.qty,
                price: item.price,
            };
            let wlen = sync.wire_len();
            if !current.is_empty() && current_len + wlen > SHOP_PAGE_MAX_BYTES {
                pages.push(std::mem::take(&mut current));
                current_len = 5 + 11;
            }
            current_len += wlen;
            current.push(sync);
        }
        if !current.is_empty() || pages.is_empty() {
            pages.push(current);
        }
        let total = pages.len().min(u8::MAX as usize) as u8;
        let page_usize = (page as usize).min(pages.len().saturating_sub(1));
        let items = pages.into_iter().nth(page_usize).unwrap_or_default();
        (balance, page_usize as u8, total.max(1), items)
    }

    /// v2 sync page: every enabled item with both buy and sell prices.
    pub fn sync_page_v2(&mut self, player_key: &str, page: u8) -> (i64, u8, u8, Vec<ShopSyncItemV2>) {
        self.reload_if_changed();
        let balance = self.balances.get(player_key).copied().unwrap_or(0);
        let enabled: Vec<&ShopItem> = self.catalog.iter().filter(|i| i.enabled).collect();
        let mut pages: Vec<Vec<ShopSyncItemV2>> = Vec::new();
        let mut current: Vec<ShopSyncItemV2> = Vec::new();
        let mut current_len = 5 + 11usize;
        for item in &enabled {
            let sync = ShopSyncItemV2 {
                item_id_num: item.id,
                item_key: item.item_key.clone(),
                display_name: item.name.clone(),
                category: item.category.clone(),
                qty: item.qty,
                buy_price: item.price,
                sell_price: item.sell_price,
            };
            let wlen = sync.wire_len();
            if !current.is_empty() && current_len + wlen > SHOP_PAGE_MAX_BYTES {
                pages.push(std::mem::take(&mut current));
                current_len = 5 + 11;
            }
            current_len += wlen;
            current.push(sync);
        }
        if !current.is_empty() || pages.is_empty() {
            pages.push(current);
        }
        let total = pages.len().min(u8::MAX as usize) as u8;
        let page_usize = (page as usize).min(pages.len().saturating_sub(1));
        let items = pages.into_iter().nth(page_usize).unwrap_or_default();
        (balance, page_usize as u8, total.max(1), items)
    }

    fn append_sell_log(&self, player: &str, item: &ShopItem, removed: u16, credit: i64, balance_after: i64, req_id: u32) {
        let line = format!(
            "{{\"type\": \"sell\", \"ts\": {}, \"player\": \"{}\", \"item_key\": \"{}\", \"qty\": {}, \"price\": {}, \"balance_after\": {}, \"req_id\": {}}}\n",
            unix_now(),
            json_escape(player),
            json_escape(&item.item_key),
            removed,
            credit,
            balance_after,
            req_id
        );
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o666);
        }
        if let Ok(mut f) = opts.open(self.log_path()) {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }

    /// Server-authoritative sale. `take(exact_name, item_key, qty)` must return the
    /// VERIFIED removed count from the panel's dry-run + atomic clear (never a guess).
    /// Coins are credited only after `take` confirms `removed > 0`: full `sell_price`
    /// for a complete stack, proportional credit for a partial removal.
    pub fn sell_at<F>(
        &mut self,
        player_key: &str,
        exact_player_name: &str,
        req_id: u32,
        item_id_num: u16,
        online_in_game: bool,
        now: Instant,
        take: F,
    ) -> BuyOutcome
    where
        F: FnOnce(&str, &str, u16) -> Result<(u16, u16), String>,
    {
        self.reload_if_changed();
        self.prune(now);
        let balance_now = self.balances.get(player_key).copied().unwrap_or(0);

        let seen_key = ("sell".to_string(), player_key.to_string(), req_id);
        if let Some((_, outcome)) = self.seen_ops.get(&seen_key) {
            return outcome.clone();
        }
        if let Some(last) = self.last_sell_at.get(player_key) {
            if elapsed(now, *last) < SHOP_BUY_COOLDOWN {
                return BuyOutcome {
                    ok: false,
                    new_balance: balance_now,
                    message: "Please wait a moment before selling again.".to_string(),
                };
            }
        }
        let record = |engine: &mut Self, outcome: BuyOutcome| -> BuyOutcome {
            engine.seen_ops.insert(seen_key.clone(), (now, outcome.clone()));
            // Cooldown is recorded on failures too so repeated UDP packets cannot stall the loop.
            engine.last_sell_at.insert(player_key.to_string(), now);
            outcome
        };
        let cannot = |engine: &mut Self| {
            record(
                engine,
                BuyOutcome { ok: false, new_balance: balance_now, message: "Item cannot be sold.".to_string() },
            )
        };

        let Some(item) = self.catalog.iter().find(|i| i.id == item_id_num).cloned() else {
            return cannot(self);
        };
        if !item.enabled || item.sell_price == 0 || !is_valid_item_key(&item.item_key) {
            return cannot(self);
        }
        if !is_valid_player_name(exact_player_name) {
            return record(
                self,
                BuyOutcome { ok: false, new_balance: balance_now, message: "Invalid player name for delivery.".to_string() },
            );
        }
        if !online_in_game {
            return record(
                self,
                BuyOutcome {
                    ok: false,
                    new_balance: balance_now,
                    message: "Join Freedom SMP in Minecraft first to sell items.".to_string(),
                },
            );
        }

        // Verified removal first — no coins move before the panel confirms it.
        let (removed_raw, have) = match take(exact_player_name, &item.item_key, item.qty) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[SHOP] sell take failed for {player_key} item={} err={e}", item.item_key);
                return record(
                    self,
                    BuyOutcome {
                        ok: false,
                        new_balance: balance_now,
                        message: "Could not confirm item removal".to_string(),
                    },
                );
            }
        };
        let removed = removed_raw.min(item.qty);
        if removed == 0 {
            return record(
                self,
                BuyOutcome {
                    ok: false,
                    new_balance: balance_now,
                    message: format!("Not enough items in inventory (have {}, need {})", have, item.qty),
                },
            );
        }
        let credit: i64 = if removed >= item.qty {
            item.sell_price as i64
        } else {
            (item.sell_price as u64 * removed as u64 / item.qty as u64) as i64
        };
        let (after, persisted) = self.locked_balances(|engine| {
            let cur = engine.balances.get(player_key).copied().unwrap_or(0);
            let next = cur.saturating_add(credit);
            engine.balances.insert(player_key.to_string(), next);
            match engine.persist_balances() {
                Ok(()) => (next, Ok(())),
                Err(e) => {
                    // Never report silent success: roll back the in-memory credit.
                    engine.balances.insert(player_key.to_string(), cur);
                    (cur, Err(e))
                }
            }
        });
        if let Err(e) = persisted {
            eprintln!("[SHOP] ERROR sell balance persist failed for {player_key}: {e}");
            return record(
                self,
                BuyOutcome {
                    ok: false,
                    new_balance: after,
                    message: "Balance save failed; coins were not credited. Try again.".to_string(),
                },
            );
        }
        self.append_sell_log(exact_player_name, &item, removed, credit, after, req_id);
        record(
            self,
            BuyOutcome {
                ok: true,
                new_balance: after,
                message: format!("Sold {}x {} (+{} Coins)!", removed, item.name, credit),
            },
        )
    }

    fn append_log(&self, player: &str, item: &ShopItem, balance_after: i64, req_id: u32) {
        let line = format!(
            "{{\"ts\": {}, \"player\": \"{}\", \"item_key\": \"{}\", \"qty\": {}, \"price\": {}, \"balance_after\": {}, \"req_id\": {}}}\n",
            unix_now(),
            json_escape(player),
            json_escape(&item.item_key),
            item.qty,
            item.price,
            balance_after,
            req_id
        );
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o666); // shared append with the panel app inside its private dir
        }
        if let Ok(mut f) = opts.open(self.log_path()) {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }

    /// Server-authoritative purchase. `deliver(exact_name, item_key, qty)` performs the
    /// in-game `give` and must fail loudly so coins can be refunded automatically.
    pub fn buy_at<F>(
        &mut self,
        player_key: &str,
        exact_player_name: &str,
        req_id: u32,
        item_id_num: u16,
        online_in_game: bool,
        now: Instant,
        deliver: F,
    ) -> BuyOutcome
    where
        F: FnOnce(&str, &str, u16) -> Result<(), DeliveryError>,
    {
        self.reload_if_changed();
        self.prune(now);
        let balance_now = self.balances.get(player_key).copied().unwrap_or(0);

        // Idempotency: a replayed (buy, player, req_id) returns the original outcome
        // without deducting or delivering a second time.
        let seen_key = ("buy".to_string(), player_key.to_string(), req_id);
        if let Some((_, outcome)) = self.seen_ops.get(&seen_key) {
            return outcome.clone();
        }

        // Per-player cooldown: max 1 purchase per 1.5s.
        if let Some(last) = self.last_buy_at.get(player_key) {
            if elapsed(now, *last) < SHOP_BUY_COOLDOWN {
                return BuyOutcome {
                    ok: false,
                    new_balance: balance_now,
                    message: "Please wait a moment before buying again.".to_string(),
                };
            }
        }

        let record = |engine: &mut Self, outcome: BuyOutcome| -> BuyOutcome {
            engine.seen_ops.insert(seen_key.clone(), (now, outcome.clone()));
            // Cooldown is recorded on failures too so repeated UDP packets cannot stall the loop.
            engine.last_buy_at.insert(player_key.to_string(), now);
            outcome
        };

        // Strict catalog lookup — the client's item id is the only thing trusted.
        let Some(item) = self.catalog.iter().find(|i| i.id == item_id_num && i.enabled).cloned() else {
            return record(
                self,
                BuyOutcome { ok: false, new_balance: balance_now, message: "Item not available.".to_string() },
            );
        };
        if item.price == 0 {
            // Sell-only item: never buyable, even for free.
            return record(
                self,
                BuyOutcome { ok: false, new_balance: balance_now, message: "Item not available.".to_string() },
            );
        }
        if !is_valid_item_key(&item.item_key) {
            return record(
                self,
                BuyOutcome { ok: false, new_balance: balance_now, message: "Item not available.".to_string() },
            );
        }
        if !is_valid_player_name(exact_player_name) {
            return record(
                self,
                BuyOutcome { ok: false, new_balance: balance_now, message: "Invalid player name for delivery.".to_string() },
            );
        }
        if !online_in_game {
            return record(
                self,
                BuyOutcome {
                    ok: false,
                    new_balance: balance_now,
                    message: "Join Freedom SMP in Minecraft first to receive items.".to_string(),
                },
            );
        }
        if balance_now < item.price as i64 {
            return record(
                self,
                BuyOutcome {
                    ok: false,
                    new_balance: balance_now,
                    message: format!("Not enough coins (need {}, have {})", item.price, balance_now),
                },
            );
        }

        // Atomic deduct + persist inside the cross-process file lock (re-reads first).
        let deduct = self.locked_balances(|engine| {
            let cur = engine.balances.get(player_key).copied().unwrap_or(0);
            if cur < item.price as i64 {
                return Err((cur, "insufficient".to_string()));
            }
            let next = cur - item.price as i64;
            engine.balances.insert(player_key.to_string(), next);
            match engine.persist_balances() {
                Ok(()) => Ok(next),
                Err(e) => {
                    engine.balances.insert(player_key.to_string(), cur);
                    Err((cur, format!("persist: {e}")))
                }
            }
        });
        let after = match deduct {
            Ok(after) => after,
            Err((cur, reason)) => {
                if reason == "insufficient" {
                    return record(
                        self,
                        BuyOutcome {
                            ok: false,
                            new_balance: cur,
                            message: format!("Not enough coins (need {}, have {})", item.price, cur),
                        },
                    );
                }
                eprintln!("[SHOP] WARN balance persist failed for {player_key}: {reason}");
                return record(
                    self,
                    BuyOutcome {
                        ok: false,
                        new_balance: cur,
                        message: "Shop temporarily unavailable. No coins were taken.".to_string(),
                    },
                );
            }
        };

        match deliver(exact_player_name, &item.item_key, item.qty) {
            Ok(()) => {
                self.append_log(exact_player_name, &item, after, req_id);
                record(
                    self,
                    BuyOutcome {
                        ok: true,
                        new_balance: after,
                        message: format!("Bought {}x {}!", item.qty, item.name),
                    },
                )
            }
            Err(DeliveryError::Pending(reason)) => {
                // Ambiguous outcome: keep the coins deducted and quarantine for review.
                self.append_pending_log(exact_player_name, &item, after, req_id, &reason);
                eprintln!("[SHOP] delivery PENDING for {player_key} item={} err={reason} — coins held", item.item_key);
                record(
                    self,
                    BuyOutcome {
                        ok: false,
                        new_balance: after,
                        message: "Delivery unconfirmed — coins held pending verification.".to_string(),
                    },
                )
            }
            Err(DeliveryError::Rejected(e)) => {
                // Definitive rejection: refund the deducted coins atomically.
                let refunded = self.locked_balances(|engine| {
                    let cur = engine.balances.get(player_key).copied().unwrap_or(0);
                    let restored = cur.saturating_add(item.price as i64);
                    engine.balances.insert(player_key.to_string(), restored);
                    match engine.persist_balances() {
                        Ok(()) => restored,
                        Err(pe) => {
                            eprintln!("[SHOP] ERROR refund persist failed for {player_key}: {pe}");
                            cur
                        }
                    }
                });
                eprintln!("[SHOP] delivery failed for {player_key} item={} err={e} — refunded", item.item_key);
                record(
                    self,
                    BuyOutcome {
                        ok: false,
                        new_balance: refunded,
                        message: "Item delivery failed — coins refunded. Try again in Minecraft.".to_string(),
                    },
                )
            }
        }
    }

    /// Quarantine log for ambiguous deliveries that must not be auto-refunded.
    fn append_pending_log(&self, player: &str, item: &ShopItem, balance_after: i64, req_id: u32, reason: &str) {
        let line = format!(
            "{{\"type\": \"buy_pending\", \"ts\": {}, \"player\": \"{}\", \"item_key\": \"{}\", \"qty\": {}, \"price\": {}, \"balance_after\": {}, \"req_id\": {}, \"error\": \"{}\"}}\n",
            unix_now(),
            json_escape(player),
            json_escape(&item.item_key),
            item.qty,
            item.price,
            balance_after,
            req_id,
            json_escape(reason)
        );
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o666);
        }
        if let Ok(mut f) = opts.open(self.dir.join("shop_pending.jsonl")) {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn temp_engine(tag: &str) -> (ShopEngine, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pv_shop_test_{}_{}_{}", tag, std::process::id(), unix_now()));
        let _ = std::fs::remove_dir_all(&dir);
        (ShopEngine::new(dir.clone()), dir)
    }

    fn ok_deliver() -> impl FnOnce(&str, &str, u16) -> Result<(), DeliveryError> {
        |_, _, _| Ok(())
    }

    #[test]
    fn seeds_starter_catalog_only_when_missing() {
        let (engine, dir) = temp_engine("seed");
        assert_eq!(engine.catalog.len(), 10);
        assert!(engine.catalog.iter().all(|i| i.enabled));
        assert_eq!(engine.catalog[0].item_key, "golden_apple");
        assert_eq!(engine.catalog[9].item_key, "totem_of_undying");
        // Second open must not reseed/duplicate.
        let engine2 = ShopEngine::new(dir.clone());
        assert_eq!(engine2.catalog.len(), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn insufficient_balance_is_rejected_without_deduction() {
        let (mut engine, dir) = temp_engine("broke");
        engine.set_balance("don_gamer", 10).unwrap();
        let now = Instant::now();
        let outcome = engine.buy_at("don_gamer", "DON_GAMER", 1, 1, true, now, ok_deliver());
        assert!(!outcome.ok);
        assert_eq!(outcome.message, "Not enough coins (need 40, have 10)");
        assert_eq!(outcome.new_balance, 10);
        assert_eq!(engine.balance("don_gamer"), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_or_unknown_item_is_rejected() {
        let (mut engine, dir) = temp_engine("disabled");
        engine.set_balance("don_gamer", 10_000).unwrap();
        engine.catalog[0].enabled = false;
        let now = Instant::now();
        let disabled = engine.buy_at("don_gamer", "DON_GAMER", 1, 1, true, now, ok_deliver());
        assert!(!disabled.ok);
        assert_eq!(disabled.message, "Item not available.");
        // Failures also start the cooldown, so the next request must wait 1.5s.
        let unknown = engine.buy_at(
            "don_gamer",
            "DON_GAMER",
            2,
            999,
            true,
            now + Duration::from_millis(1600),
            ok_deliver(),
        );
        assert!(!unknown.ok);
        assert_eq!(unknown.message, "Item not available.");
        assert_eq!(engine.balance("don_gamer"), 10_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_req_id_replays_without_double_charge() {
        let (mut engine, dir) = temp_engine("replay");
        engine.set_balance("don_gamer", 1000).unwrap();
        let deliveries = Arc::new(AtomicUsize::new(0));
        let now = Instant::now();
        let first = {
            let d = Arc::clone(&deliveries);
            engine.buy_at("don_gamer", "DON_GAMER", 42, 1, true, now, move |_, _, _| {
                d.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        };
        assert!(first.ok);
        assert_eq!(first.new_balance, 960);
        let replay = {
            let d = Arc::clone(&deliveries);
            engine.buy_at("don_gamer", "DON_GAMER", 42, 1, true, now, move |_, _, _| {
                d.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        };
        assert!(replay.ok);
        assert_eq!(replay.new_balance, 960);
        assert_eq!(replay.message, first.message);
        assert_eq!(deliveries.load(Ordering::SeqCst), 1, "replay must not deliver twice");
        assert_eq!(engine.balance("don_gamer"), 960);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_item_key_or_player_name_never_reaches_delivery() {
        let (mut engine, dir) = temp_engine("inject");
        engine.set_balance("don_gamer", 10_000).unwrap();
        engine.catalog.push(ShopItem {
            id: 99,
            item_key: "diamond;stop".into(),
            name: "Poison".into(),
            category: "Test".into(),
            qty: 1,
            price: 1,
            sell_price: 0,
            enabled: true,
        });
        let now = Instant::now();
        let bad_key = engine.buy_at("don_gamer", "DON_GAMER", 1, 99, true, now, ok_deliver());
        assert!(!bad_key.ok);
        assert_eq!(bad_key.message, "Item not available.");
        // Valid catalog item but a crafted exact player name with command syntax.
        let bad_name = engine.buy_at("don_gamer", "DON_GAMER;op hacker", 2, 5, true, now, ok_deliver());
        assert!(!bad_name.ok);
        assert_eq!(engine.balance("don_gamer"), 10_000);
        assert!(is_valid_item_key("golden_apple"));
        assert!(!is_valid_item_key("Golden Apple"));
        assert!(!is_valid_item_key("minecraft:diamond"));
        assert!(is_valid_player_name(".LonelyBug6477"));
        assert!(!is_valid_player_name("a b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_player_gets_no_charge() {
        let (mut engine, dir) = temp_engine("offline");
        engine.set_balance("don_gamer", 1000).unwrap();
        let now = Instant::now();
        let outcome = engine.buy_at("don_gamer", "DON_GAMER", 1, 1, false, now, ok_deliver());
        assert!(!outcome.ok);
        assert_eq!(outcome.message, "Join Freedom SMP in Minecraft first to receive items.");
        assert_eq!(engine.balance("don_gamer"), 1000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delivery_failure_auto_refunds() {
        let (mut engine, dir) = temp_engine("refund");
        engine.set_balance("don_gamer", 1000).unwrap();
        let now = Instant::now();
        let outcome = engine.buy_at("don_gamer", "DON_GAMER", 1, 1, true, now, |_, _, _| {
            Err(DeliveryError::Rejected("panel unreachable".to_string()))
        });
        assert!(!outcome.ok);
        assert_eq!(outcome.new_balance, 1000);
        assert_eq!(engine.balance("don_gamer"), 1000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cooldown_blocks_second_buy_for_1p5_seconds() {
        let (mut engine, dir) = temp_engine("cooldown");
        engine.set_balance("don_gamer", 100_000).unwrap();
        let now = Instant::now();
        let first = engine.buy_at("don_gamer", "DON_GAMER", 1, 5, true, now, ok_deliver());
        assert!(first.ok);
        let second = engine.buy_at("don_gamer", "DON_GAMER", 2, 5, true, now, ok_deliver());
        assert!(!second.ok);
        assert_eq!(second.message, "Please wait a moment before buying again.");
        let later = engine.buy_at(
            "don_gamer",
            "DON_GAMER",
            3,
            5,
            true,
            now + Duration::from_millis(1600),
            ok_deliver(),
        );
        assert!(later.ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn balances_persist_atomically_with_0600() {
        let (mut engine, dir) = temp_engine("persist");
        engine.set_balance("don_gamer", 777).unwrap();
        engine.set_balance(".lonelybug6477", 123).unwrap();
        assert!(dir.join("shop_balances.json.lock").exists(), "balance lock file must be created");
        let reloaded = ShopEngine::new(dir.clone());
        let mut reloaded = reloaded;
        assert_eq!(reloaded.balance("don_gamer"), 777);
        assert_eq!(reloaded.balance(".lonelybug6477"), 123);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("shop_balances.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn successful_buy_deducts_persists_and_logs() {
        let (mut engine, dir) = temp_engine("success");
        engine.set_balance("don_gamer", 100).unwrap();
        let now = Instant::now();
        let outcome = engine.buy_at("don_gamer", "DON_GAMER", 7, 5, true, now, ok_deliver());
        assert!(outcome.ok);
        assert_eq!(outcome.message, "Bought 64x Torch!");
        assert_eq!(outcome.new_balance, 80);
        let mut reloaded = ShopEngine::new(dir.clone());
        assert_eq!(reloaded.balance("don_gamer"), 80);
        let log = std::fs::read_to_string(dir.join("shop_log.jsonl")).unwrap();
        assert!(log.contains("\"player\": \"DON_GAMER\""), "log: {log}");
        assert!(log.contains("\"item_key\": \"torch\""));
        assert!(log.contains("\"balance_after\": 80"));
        assert!(log.contains("\"req_id\": 7"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_pagination_keeps_datagrams_small_and_skips_disabled() {
        let (mut engine, dir) = temp_engine("page");
        engine.set_balance("don_gamer", 55).unwrap();
        for n in 0..120u16 {
            engine.catalog.push(ShopItem {
                id: 100 + n,
                item_key: format!("item_{n}"),
                name: format!("A Rather Long Display Name Number {n}"),
                category: "Category".into(),
                qty: 1,
                price: 10,
                sell_price: 0,
                enabled: n % 2 == 0,
            });
        }
        let (balance, page0, total, first) = engine.sync_page("don_gamer", 0);
        assert_eq!(balance, 55);
        assert_eq!(page0, 0);
        assert!(total >= 2);
        let mut seen: Vec<u16> = first.iter().map(|i| i.item_id_num).collect();
        let mut page = page0;
        while page + 1 < total {
            page += 1;
            let (_, p, _, items) = engine.sync_page("don_gamer", page);
            assert_eq!(p, page);
            let wire: usize = items.iter().map(|i| i.wire_len()).sum::<usize>() + 16;
            assert!(wire <= SHOP_PAGE_MAX_BYTES, "page {page} wire {wire}");
            seen.extend(items.iter().map(|i| i.item_id_num));
        }
        // 10 seeded (all enabled) + 60 enabled extras, ids strictly ascending.
        assert_eq!(seen.len(), 70);
        assert!(seen.windows(2).all(|w| w[0] < w[1]));
        // Out-of-range page clamps to the last page instead of erroring.
        let (_, clamped, _, _) = engine.sync_page("don_gamer", 250);
        assert_eq!(clamped, total - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn take_full() -> impl FnOnce(&str, &str, u16) -> Result<(u16, u16), String> {
        |_, _, qty| Ok((qty, qty))
    }

    #[test]
    fn sell_rejected_when_sell_price_zero_or_disabled() {
        let (mut engine, dir) = temp_engine("sellzero");
        engine.set_balance("don_gamer", 100).unwrap();
        let now = Instant::now();
        let calls = Arc::new(AtomicUsize::new(0));
        // Totem (id 10) defaults to sell_price 0.
        let c = Arc::clone(&calls);
        let outcome = engine.sell_at("don_gamer", "DON_GAMER", 1, 10, true, now, move |_, _, _| {
            c.fetch_add(1, Ordering::SeqCst);
            Ok((1, 1))
        });
        assert!(!outcome.ok);
        assert_eq!(outcome.message, "Item cannot be sold.");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "take must not be called");
        // Disabled diamond (id 3) also cannot be sold (after the failure cooldown).
        engine.catalog[2].enabled = false;
        let outcome = engine.sell_at(
            "don_gamer",
            "DON_GAMER",
            2,
            3,
            true,
            now + Duration::from_millis(1600),
            take_full(),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.message, "Item cannot be sold.");
        assert_eq!(engine.balance("don_gamer"), 100);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sell_with_zero_removed_credits_nothing() {
        let (mut engine, dir) = temp_engine("sellnone");
        engine.set_balance("don_gamer", 100).unwrap();
        let now = Instant::now();
        // Diamond needs 2, player verified to have 0.
        let outcome = engine.sell_at("don_gamer", "DON_GAMER", 1, 3, true, now, |_, _, _| Ok((0, 0)));
        assert!(!outcome.ok);
        assert_eq!(outcome.message, "Not enough items in inventory (have 0, need 2)");
        assert_eq!(outcome.new_balance, 100);
        assert_eq!(engine.balance("don_gamer"), 100);
        // Take-call failure also credits nothing (after the failure cooldown).
        let outcome = engine.sell_at(
            "don_gamer",
            "DON_GAMER",
            2,
            3,
            true,
            now + Duration::from_millis(1600),
            |_, _, _| Err("panel timeout".to_string()),
        );
        assert!(!outcome.ok);
        assert_eq!(outcome.message, "Could not confirm item removal");
        assert_eq!(engine.balance("don_gamer"), 100);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sell_full_removal_credits_full_sell_price() {
        let (mut engine, dir) = temp_engine("sellfull");
        engine.set_balance("don_gamer", 100).unwrap();
        let now = Instant::now();
        let outcome = engine.sell_at("don_gamer", "DON_GAMER", 1, 3, true, now, take_full());
        assert!(outcome.ok);
        assert_eq!(outcome.message, "Sold 2x Diamond (+80 Coins)!");
        assert_eq!(outcome.new_balance, 180);
        assert_eq!(engine.balance("don_gamer"), 180);
        let log = std::fs::read_to_string(dir.join("shop_log.jsonl")).unwrap();
        assert!(log.contains("\"type\": \"sell\""), "log: {log}");
        assert!(log.contains("\"item_key\": \"diamond\""));
        assert!(log.contains("\"qty\": 2"));
        assert!(log.contains("\"price\": 80"));
        assert!(log.contains("\"balance_after\": 180"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sell_partial_removal_credits_proportionally() {
        let (mut engine, dir) = temp_engine("sellpart");
        engine.set_balance("don_gamer", 100).unwrap();
        let now = Instant::now();
        // Iron Ingot stack is 16 for 25 coins; only 8 verified removed -> floor(25*8/16)=12.
        let outcome = engine.sell_at("don_gamer", "DON_GAMER", 1, 7, true, now, |_, _, _| Ok((8, 8)));
        assert!(outcome.ok);
        assert_eq!(outcome.message, "Sold 8x Iron Ingot (+12 Coins)!");
        assert_eq!(outcome.new_balance, 112);
        assert_eq!(engine.balance("don_gamer"), 112);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sell_duplicate_req_id_replays_without_double_credit() {
        let (mut engine, dir) = temp_engine("sellreplay");
        engine.set_balance("don_gamer", 0).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let now = Instant::now();
        let first = {
            let c = Arc::clone(&calls);
            engine.sell_at("don_gamer", "DON_GAMER", 5, 2, true, now, move |_, _, qty| {
                c.fetch_add(1, Ordering::SeqCst);
                Ok((qty, qty))
            })
        };
        assert!(first.ok);
        assert_eq!(first.new_balance, 30); // Ender Pearl x8 sell 30
        let replay = {
            let c = Arc::clone(&calls);
            engine.sell_at("don_gamer", "DON_GAMER", 5, 2, true, now, move |_, _, qty| {
                c.fetch_add(1, Ordering::SeqCst);
                Ok((qty, qty))
            })
        };
        assert!(replay.ok);
        assert_eq!(replay.new_balance, 30);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "replay must not take items twice");
        assert_eq!(engine.balance("don_gamer"), 30);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sell_offline_and_cooldown_and_sell_only_buy_guards() {
        let (mut engine, dir) = temp_engine("sellguards");
        engine.set_balance("don_gamer", 1000).unwrap();
        let now = Instant::now();
        // Offline: no take call, no credit.
        let offline = engine.sell_at("don_gamer", "DON_GAMER", 1, 3, false, now, take_full());
        assert!(!offline.ok);
        assert_eq!(offline.message, "Join Freedom SMP in Minecraft first to sell items.");
        // Sell-only item (buy price 0) cannot be bought free.
        engine.catalog.push(ShopItem {
            id: 90,
            item_key: "cobblestone".into(),
            name: "Cobblestone".into(),
            category: "Blocks".into(),
            qty: 64,
            price: 0,
            sell_price: 5,
            enabled: true,
        });
        let buy = engine.buy_at("don_gamer", "DON_GAMER", 2, 90, true, now, ok_deliver());
        assert!(!buy.ok);
        assert_eq!(buy.message, "Item not available.");
        // Cooldown: failure also starts cooldown, then second sell within 1.5s is blocked.
        let sell1 = now + Duration::from_millis(1600);
        let first = engine.sell_at("don_gamer", "DON_GAMER", 3, 3, true, sell1, take_full());
        assert!(first.ok);
        let second = engine.sell_at("don_gamer", "DON_GAMER", 4, 3, true, sell1, take_full());
        assert!(!second.ok);
        assert_eq!(second.message, "Please wait a moment before selling again.");
        let later = engine.sell_at(
            "don_gamer",
            "DON_GAMER",
            5,
            3,
            true,
            sell1 + Duration::from_millis(1600),
            take_full(),
        );
        assert!(later.ok);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_catalog_migrates_default_sell_prices() {
        let dir = std::env::temp_dir().join(format!("pv_shop_migrate_{}_{}", std::process::id(), unix_now()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("shop_catalog.json"),
            "[{\"id\": 3, \"item_key\": \"diamond\", \"name\": \"Diamond\", \"category\": \"Minerals\", \"qty\": 2, \"price\": 250, \"enabled\": true},\
             {\"id\": 10, \"item_key\": \"totem_of_undying\", \"name\": \"Totem of Undying\", \"category\": \"Combat\", \"qty\": 1, \"price\": 500, \"enabled\": true}]",
        )
        .unwrap();
        let engine = ShopEngine::new(dir.clone());
        let diamond = engine.catalog.iter().find(|i| i.item_key == "diamond").unwrap();
        assert_eq!(diamond.sell_price, 80);
        let totem = engine.catalog.iter().find(|i| i.item_key == "totem_of_undying").unwrap();
        assert_eq!(totem.sell_price, 0);
        let rewritten = std::fs::read_to_string(dir.join("shop_catalog.json")).unwrap();
        assert!(rewritten.contains("\"sell_price\": 80"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_v2_carries_sell_prices_and_v1_hides_sell_only() {
        let (mut engine, dir) = temp_engine("syncv2");
        engine.set_balance("don_gamer", 55).unwrap();
        engine.catalog.push(ShopItem {
            id: 90,
            item_key: "cobblestone".into(),
            name: "Cobblestone".into(),
            category: "Blocks".into(),
            qty: 64,
            price: 0,
            sell_price: 5,
            enabled: true,
        });
        // v2 includes the sell-only entry with both prices.
        let (bal, _, total, items) = engine.sync_page_v2("don_gamer", 0);
        assert_eq!(bal, 55);
        assert_eq!(total, 1);
        let cobble = items.iter().find(|i| i.item_id_num == 90).expect("sell-only in v2");
        assert_eq!((cobble.buy_price, cobble.sell_price), (0, 5));
        let diamond = items.iter().find(|i| i.item_key == "diamond").unwrap();
        assert_eq!((diamond.buy_price, diamond.sell_price), (250, 80));
        // v1 sync keeps working for v1.7.0 clients and excludes sell-only items.
        let (_, _, _, v1items) = engine.sync_page("don_gamer", 0);
        assert!(v1items.iter().all(|i| i.price > 0));
        assert!(v1items.iter().find(|i| i.item_id_num == 90).is_none());
        assert_eq!(v1items.len(), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_and_balance_json_roundtrip() {
        let items = seed_catalog();
        let parsed = parse_catalog(&catalog_to_json(&items));
        assert_eq!(parsed, items);
        let mut balances = HashMap::new();
        balances.insert("don_gamer".to_string(), 42);
        balances.insert(".lonelybug6477".to_string(), -5);
        let reparsed = parse_balances(&balances_to_json(&balances));
        assert_eq!(reparsed.get("don_gamer"), Some(&42));
        assert_eq!(reparsed.get(".lonelybug6477"), Some(&-5));
    }

    #[test]
    fn pending_delivery_quarantines_without_refund() {
        let (mut engine, dir) = temp_engine("pending");
        engine.set_balance("don_gamer", 1000).unwrap();
        let now = Instant::now();
        let outcome = engine.buy_at("don_gamer", "DON_GAMER", 1, 1, true, now, |_, _, _| {
            Err(DeliveryError::Pending("panel read timeout".to_string()))
        });
        assert!(!outcome.ok);
        assert!(outcome.message.contains("pending"), "msg: {}", outcome.message);
        // Coins stay deducted (quarantined), never auto-refunded.
        assert_eq!(outcome.new_balance, 960);
        assert_eq!(engine.balance("don_gamer"), 960);
        let pending = std::fs::read_to_string(dir.join("shop_pending.jsonl")).unwrap();
        assert!(pending.contains("\"type\": \"buy_pending\""), "pending log: {pending}");
        assert!(pending.contains("\"item_key\": \"golden_apple\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn buy_and_sell_idempotency_keys_do_not_collide() {
        let (mut engine, dir) = temp_engine("opkeys");
        engine.set_balance("don_gamer", 100).unwrap();
        let now = Instant::now();
        // Buy torch (id 5, 20 coins) with req_id 5.
        let buy = engine.buy_at("don_gamer", "DON_GAMER", 5, 5, true, now, ok_deliver());
        assert!(buy.ok);
        assert_eq!(buy.new_balance, 80);
        // Sell diamonds (id 3, 80 coins) with the SAME req_id 5 — must not replay the buy.
        let sell = engine.sell_at(
            "don_gamer",
            "DON_GAMER",
            5,
            3,
            true,
            now + Duration::from_millis(1600),
            take_full(),
        );
        assert!(sell.ok, "sell with same req_id must not replay buy: {}", sell.message);
        assert_eq!(sell.new_balance, 160);
        assert_eq!(engine.balance("don_gamer"), 160);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_buy_records_cooldown() {
        let (mut engine, dir) = temp_engine("failcool");
        engine.set_balance("don_gamer", 10).unwrap();
        let now = Instant::now();
        let broke = engine.buy_at("don_gamer", "DON_GAMER", 1, 1, true, now, ok_deliver());
        assert!(!broke.ok);
        assert!(broke.message.starts_with("Not enough coins"), "msg: {}", broke.message);
        // Even after topping up, the immediate retry is blocked by the failure cooldown.
        engine.set_balance("don_gamer", 1000).unwrap();
        let blocked = engine.buy_at("don_gamer", "DON_GAMER", 2, 1, true, now, ok_deliver());
        assert!(!blocked.ok);
        assert_eq!(blocked.message, "Please wait a moment before buying again.");
        let allowed = engine.buy_at(
            "don_gamer",
            "DON_GAMER",
            3,
            1,
            true,
            now + Duration::from_millis(1600),
            ok_deliver(),
        );
        assert!(allowed.ok);
        assert_eq!(allowed.new_balance, 960);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sell_persist_failure_is_an_error() {
        let (mut engine, dir) = temp_engine("sellpersist");
        engine.set_balance("don_gamer", 100).unwrap();
        // Replace the balances file with a directory so atomic rename cannot persist.
        let balances_path = dir.join("shop_balances.json");
        let _ = std::fs::remove_file(&balances_path);
        std::fs::create_dir(&balances_path).unwrap();
        let outcome = engine.sell_at(
            "don_gamer",
            "DON_GAMER",
            1,
            3,
            true,
            Instant::now(),
            take_full(),
        );
        assert!(!outcome.ok);
        assert!(outcome.message.contains("not credited"), "msg: {}", outcome.message);
        assert_eq!(outcome.new_balance, 100);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_writers_preserve_other_balance_entries() {
        let (mut engine, dir) = temp_engine("lockmerge");
        engine.set_balance("don_gamer", 100).unwrap();
        // Simulate the panel app writing a new balance directly before the relay buy.
        std::fs::write(dir.join("shop_balances.json"), "{\n  \"don_gamer\": 100,\n  \"panel_user\": 555\n}\n").unwrap();
        let now = Instant::now();
        let outcome = engine.buy_at("don_gamer", "DON_GAMER", 1, 5, true, now, ok_deliver());
        assert!(outcome.ok);
        assert_eq!(outcome.new_balance, 80);
        let reloaded = ShopEngine::new(dir.clone());
        let mut reloaded = reloaded;
        assert_eq!(reloaded.balance("don_gamer"), 80);
        assert_eq!(reloaded.balance("panel_user"), 555, "cross-process entry must survive");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

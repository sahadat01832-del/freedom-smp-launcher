//! Per-server sandboxing (`server_id` isolation) and 3-mode auto-detection, matching
//! `FreedomServerSession.java` & `FreedomBridgeClient.java` (v2.5.0) 1-to-1.
//!
//! Modes:
//! - `FreedomSmp`: native Freedom SMP backend (`freedom_smp`).
//! - `BridgePlugin`: external server with official `FreedomBridge.jar` (`freedom:bridge`).
//! - `ExternalNoPlugin`: external server without plugin (shaders, mods, XYZ HUD, personal
//!   2D/2.5D minimap & waypoints, skins, and isolated 3D/Team voice stay unlocked; server-only
//!   tabs show a Lock modal with 1-tap plugin download link).

use crate::freedom_bridge;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const ALL_FEATURES: [&str; 11] = [
    "shop",
    "fair_trade",
    "pay",
    "voice_3d",
    "voice_team",
    "world_map",
    "map_3d",
    "map_privacy",
    "teams",
    "badges_levels",
    "custom_skins",
];

pub const ALL_COMMANDS: [&str; 5] = ["tpa", "home", "spawn", "back", "warp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SessionMode {
    #[default]
    FreedomSmp,
    BridgePlugin,
    ExternalNoPlugin,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BridgeShopItem {
    pub id: String,
    pub key: String,
    pub name: String,
    pub category: String,
    pub buy: f64,
    pub sell: f64,
    pub max_stack: u32,
}

#[derive(Clone, Debug, Default)]
pub struct CommandCfg {
    pub enabled: bool,
    pub template: String,
}

#[derive(Clone, Debug, Default)]
pub struct BridgePlayer {
    pub username: String,
    pub team: String,
    pub ping_ms: i32,
    pub level: u32,
    pub balance: f64,
    pub dimension: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub online: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TradeItem {
    pub key: String,
    pub name: String,
    pub qty: u32,
}

#[derive(Clone, Debug, Default)]
pub struct TradeOffer {
    pub id: String,
    pub seller: String,
    pub buyer: String,
    pub price: f64,
    pub round: u32,
    pub turn_user: String,
    pub status: String,
    pub expires_in_secs: i64,
    pub items: Vec<TradeItem>,
}

#[derive(Clone, Debug)]
pub enum BridgeEvent {
    Handshake,
    Result {
        action: String,
        ok: bool,
        message: String,
        balance: Option<f64>,
    },
    MapPrivacy {
        show_location: bool,
        message: String,
    },
    PlayersUpdated,
    MapPlayersUpdated,
    TradesUpdated,
}

#[derive(Clone, Debug)]
pub struct ServerSession {
    pub mode: SessionMode,
    pub server_id: String,
    pub server_address: String,
    pub server_name: String,
    pub bridge_version: String,
    pub economy_symbol: String,
    pub economy_provider: String,
    pub is_admin: bool,
    pub balance: f64,
    pub team_name: String,
    pub show_location: bool,
    pub joined: bool,
    pub features: BTreeMap<String, bool>,
    pub commands: BTreeMap<String, CommandCfg>,
    pub categories: Vec<String>,
    pub shop_items: Vec<BridgeShopItem>,
    pub players: Vec<BridgePlayer>,
    pub map_players: Vec<BridgePlayer>,
    pub incoming_trades: Vec<TradeOffer>,
    pub outgoing_trades: Vec<TradeOffer>,
}

impl Default for ServerSession {
    fn default() -> Self {
        let mut s = Self {
            mode: SessionMode::FreedomSmp,
            server_id: "freedom_smp".to_owned(),
            server_address: String::new(),
            server_name: "Freedom SMP".to_owned(),
            bridge_version: String::new(),
            economy_symbol: "c".to_owned(),
            economy_provider: "Freedom SMP".to_owned(),
            is_admin: false,
            balance: 0.0,
            team_name: String::new(),
            show_location: true,
            joined: false,
            features: BTreeMap::new(),
            commands: BTreeMap::new(),
            categories: Vec::new(),
            shop_items: Vec::new(),
            players: Vec::new(),
            map_players: Vec::new(),
            incoming_trades: Vec::new(),
            outgoing_trades: Vec::new(),
        };
        s.reset_to_freedom_defaults();
        s
    }
}

impl ServerSession {
    pub fn enter_server(&mut self, raw_address: &str, raw_name: &str) {
        let addr = raw_address.trim();
        let name = if raw_name.trim().is_empty() {
            addr
        } else {
            raw_name.trim()
        };
        self.clear_transient();
        self.server_address = addr.to_owned();
        self.server_name = if name.is_empty() {
            "Server".to_owned()
        } else {
            name.to_owned()
        };
        self.joined = true;

        if is_freedom_smp_address(addr) {
            self.reset_to_freedom_defaults();
            self.server_address = addr.to_owned();
            self.server_name = "Freedom SMP".to_owned();
            self.joined = true;
        } else {
            self.mode = SessionMode::ExternalNoPlugin;
            self.server_id = compute_external_server_id(addr);
            self.bridge_version.clear();
            self.economy_symbol = "$".to_owned();
            self.economy_provider = "None".to_owned();
            self.is_admin = false;
            self.features.clear();
            for f in ALL_FEATURES {
                let local = matches!(f, "voice_3d" | "voice_team" | "custom_skins");
                self.features.insert(f.to_owned(), local);
            }
            self.commands.clear();
            for c in ALL_COMMANDS {
                self.commands.insert(
                    c.to_owned(),
                    CommandCfg {
                        enabled: false,
                        template: c.to_owned(),
                    },
                );
            }
            // Probe for FreedomBridge.jar immediately over `freedom:bridge`.
            send_hello();
        }
    }

    pub fn leave_server(&mut self) {
        self.clear_transient();
        self.joined = false;
        self.server_address.clear();
        self.server_name.clear();
        self.mode = SessionMode::ExternalNoPlugin;
        self.server_id = "none".to_owned();
        self.is_admin = false;
        self.bridge_version.clear();
        self.features.clear();
        self.commands.clear();
        freedom_bridge::clear_active_server();
    }

    pub fn is_feature_unlocked(&self, feature: &str) -> bool {
        if self.mode == SessionMode::FreedomSmp {
            return true;
        }
        self.features.get(feature).copied().unwrap_or(false)
    }

    pub fn is_command_unlocked(&self, cmd: &str) -> bool {
        if self.mode == SessionMode::FreedomSmp {
            return true;
        }
        self.commands.get(cmd).is_some_and(|c| c.enabled)
    }

    pub fn has_admin_access(&self) -> bool {
        self.mode == SessionMode::BridgePlugin && self.is_admin
    }

    pub fn owner_disabled_feature(&self, feature: &str) -> bool {
        self.mode == SessionMode::BridgePlugin && !self.is_feature_unlocked(feature)
    }

    pub fn mode_label(&self) -> &'static str {
        match self.mode {
            SessionMode::FreedomSmp => "Freedom SMP Native",
            SessionMode::BridgePlugin => "FreedomBridge Connected",
            SessionMode::ExternalNoPlugin => "External (No Plugin)",
        }
    }

    pub fn apply_bridge_handshake(&mut self, msg: &Value) {
        if !self.joined {
            return;
        }
        self.mode = SessionMode::BridgePlugin;
        self.bridge_version = msg
            .get("bridge_version")
            .and_then(Value::as_str)
            .unwrap_or("1.0.0")
            .to_owned();
        let plugin_slug = msg
            .get("server_id")
            .and_then(Value::as_str)
            .map(sanitize_id)
            .unwrap_or_default();
        let host_hash = short_host_hash(&self.server_address);
        if is_freedom_smp_address(&self.server_address) {
            self.server_id = "freedom_smp".to_owned();
        } else {
            let mut base = if plugin_slug.is_empty() {
                "bridge".to_owned()
            } else {
                plugin_slug
            };
            base.truncate(28);
            self.server_id = format!("{base}_{host_hash}");
        }
        if let Some(nm) = msg
            .get("server_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.server_name = nm.to_owned();
        }
        if let Some(sym) = msg.get("economy_symbol").and_then(Value::as_str) {
            self.economy_symbol = sym.to_owned();
        }
        if let Some(prov) = msg.get("economy_provider").and_then(Value::as_str) {
            self.economy_provider = prov.to_owned();
        }
        self.is_admin = msg
            .get("is_admin")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(bal) = msg.get("balance").and_then(Value::as_f64) {
            self.balance = bal;
        }
        if let Some(team) = msg.get("team").and_then(Value::as_str) {
            self.team_name = team.to_owned();
        }
        if let Some(show) = msg.get("show_location").and_then(Value::as_bool) {
            self.show_location = show;
        }
        if let Some(f_obj) = msg.get("features").and_then(Value::as_object) {
            self.features.clear();
            for f in ALL_FEATURES {
                // Fail-closed: only features explicitly enabled by the plugin are unlocked.
                let on = f_obj.get(f).and_then(Value::as_bool).unwrap_or(false);
                self.features.insert(f.to_owned(), on);
            }
        }
        if let Some(c_obj) = msg.get("commands").and_then(Value::as_object) {
            self.commands.clear();
            for c in ALL_COMMANDS {
                if let Some(ce) = c_obj.get(c).and_then(Value::as_object) {
                    let enabled = ce.get("enabled").and_then(Value::as_bool).unwrap_or(false);
                    let template = ce
                        .get("template")
                        .and_then(Value::as_str)
                        .unwrap_or(c)
                        .to_owned();
                    self.commands
                        .insert(c.to_owned(), CommandCfg { enabled, template });
                } else {
                    self.commands.insert(
                        c.to_owned(),
                        CommandCfg {
                            enabled: false,
                            template: c.to_owned(),
                        },
                    );
                }
            }
        }
        self.categories.clear();
        if let Some(cats) = msg.get("categories").and_then(Value::as_array) {
            for v in cats {
                if let Some(c) = v.as_str().map(str::trim).filter(|s| !s.is_empty())
                    && !self.categories.iter().any(|x| x == c)
                {
                    self.categories.push(c.to_owned());
                }
            }
        }
        self.shop_items.clear();
        if let Some(arr) = msg.get("shop").and_then(Value::as_array) {
            for s in arr {
                let Some(id) = s.get("id").and_then(Value::as_str).map(str::trim) else {
                    continue;
                };
                if id.is_empty() {
                    continue;
                }
                let key = s
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .trim()
                    .to_ascii_lowercase();
                self.shop_items.push(BridgeShopItem {
                    id: id.to_owned(),
                    name: s
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&key)
                        .to_owned(),
                    category: s
                        .get("cat")
                        .and_then(Value::as_str)
                        .unwrap_or("Blocks")
                        .to_owned(),
                    key,
                    buy: s.get("buy").and_then(Value::as_f64).unwrap_or(0.0).max(0.0),
                    sell: s.get("sell").and_then(Value::as_f64).unwrap_or(0.0).max(0.0),
                    max_stack: s.get("max").and_then(Value::as_u64).unwrap_or(64).max(1) as u32,
                });
            }
        }
    }

    pub fn poll_incoming(&mut self) -> Vec<BridgeEvent> {
        let raw = freedom_bridge::take_bridge_messages_json();
        if raw.len() < 3 {
            return Vec::new();
        }
        let arr: Vec<Value> = match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Array(items)) => items,
            _ => {
                // Recover valid sibling entries even if one plugin message is malformed JSON.
                let inner = raw.trim().trim_start_matches('[').trim_end_matches(']');
                inner
                    .split("},{")
                    .enumerate()
                    .filter_map(|(i, part)| {
                        let s = if i == 0 && inner.contains("},{") {
                            format!("{part}}}")
                        } else if inner.contains("},{") && !part.starts_with('{') {
                            format!("{{{part}")
                        } else {
                            part.to_owned()
                        };
                        serde_json::from_str::<Value>(&s).ok()
                    })
                    .collect()
            }
        };
        let mut events = Vec::new();
        for msg in arr {
            let t = msg.get("t").and_then(Value::as_str).unwrap_or("");
            match t {
                "handshake" => {
                    self.apply_bridge_handshake(&msg);
                    events.push(BridgeEvent::Handshake);
                }
                "result" => {
                    let balance = msg.get("balance").and_then(Value::as_f64);
                    if let Some(b) = balance {
                        self.balance = b;
                    }
                    events.push(BridgeEvent::Result {
                        action: msg
                            .get("action")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        ok: msg.get("ok").and_then(Value::as_bool).unwrap_or(false),
                        message: msg
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        balance,
                    });
                }
                "map_privacy" => {
                    let show = msg
                        .get("show_location")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    self.show_location = show;
                    events.push(BridgeEvent::MapPrivacy {
                        show_location: show,
                        message: msg
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    });
                }
                "map_players" => {
                    self.map_players = parse_players(msg.get("players"));
                    events.push(BridgeEvent::MapPlayersUpdated);
                }
                "badges_players" => {
                    self.players = parse_players(msg.get("players"));
                    events.push(BridgeEvent::PlayersUpdated);
                }
                "trade_inbox" => {
                    self.incoming_trades = parse_trades(msg.get("incoming"));
                    self.outgoing_trades = parse_trades(msg.get("outgoing"));
                    events.push(BridgeEvent::TradesUpdated);
                }
                _ => {}
            }
        }
        events
    }

    fn reset_to_freedom_defaults(&mut self) {
        self.mode = SessionMode::FreedomSmp;
        self.server_id = "freedom_smp".to_owned();
        self.economy_symbol = "c".to_owned();
        self.economy_provider = "Freedom SMP".to_owned();
        self.is_admin = false;
        self.bridge_version.clear();
        self.features.clear();
        for f in ALL_FEATURES {
            self.features.insert(f.to_owned(), true);
        }
        self.commands.clear();
        for c in ALL_COMMANDS {
            self.commands.insert(
                c.to_owned(),
                CommandCfg {
                    enabled: true,
                    template: c.to_owned(),
                },
            );
        }
    }

    fn clear_transient(&mut self) {
        self.balance = 0.0;
        self.team_name.clear();
        self.show_location = true;
        self.categories.clear();
        self.shop_items.clear();
        self.players.clear();
        self.map_players.clear();
        self.incoming_trades.clear();
        self.outgoing_trades.clear();
    }
}

fn parse_players(val: Option<&Value>) -> Vec<BridgePlayer> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| {
            let username = o.get("username")?.as_str()?.trim();
            if username.is_empty() {
                return None;
            }
            Some(BridgePlayer {
                username: username.to_owned(),
                team: o.get("team").and_then(Value::as_str).unwrap_or("").to_owned(),
                ping_ms: o.get("ping_ms").and_then(Value::as_i64).unwrap_or(-1) as i32,
                level: o.get("level").and_then(Value::as_u64).unwrap_or(1) as u32,
                balance: o.get("balance").and_then(Value::as_f64).unwrap_or(0.0),
                dimension: o
                    .get("dimension")
                    .and_then(Value::as_str)
                    .unwrap_or("Overworld")
                    .to_owned(),
                x: o.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                y: o.get("y").and_then(Value::as_f64).unwrap_or(64.0),
                z: o.get("z").and_then(Value::as_f64).unwrap_or(0.0),
                online: o.get("online").and_then(Value::as_bool).unwrap_or(true),
            })
        })
        .collect()
}

fn parse_trades(val: Option<&Value>) -> Vec<TradeOffer> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| {
            let id = o
                .get("id")
                .or_else(|| o.get("trade_id"))
                .and_then(Value::as_str)?
                .to_owned();
            let items = o
                .get("items")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|it| {
                            let key = it
                                .get("key")
                                .or_else(|| it.get("item_key"))
                                .and_then(Value::as_str)?
                                .to_owned();
                            Some(TradeItem {
                                name: it
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&key)
                                    .to_owned(),
                                qty: it.get("qty").and_then(Value::as_u64).unwrap_or(1) as u32,
                                key,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(TradeOffer {
                id,
                seller: o.get("seller").and_then(Value::as_str).unwrap_or("").to_owned(),
                buyer: o.get("buyer").and_then(Value::as_str).unwrap_or("").to_owned(),
                price: o.get("price").and_then(Value::as_f64).unwrap_or(0.0),
                round: o.get("round").and_then(Value::as_u64).unwrap_or(1) as u32,
                turn_user: o
                    .get("turn_user")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                status: o
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending")
                    .to_owned(),
                expires_in_secs: o.get("expires_in_secs").and_then(Value::as_i64).unwrap_or(90),
                items,
            })
        })
        .collect()
}

pub fn is_freedom_smp_address(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    if low == "freedom_smp" {
        return true;
    }
    // Extract exact hostname (handles host:port and [ipv6]:port) to block spoofed domains.
    let host = if let Some(rest) = low.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        low.split(':').next().unwrap_or("")
    };
    host == "stalling-indication.tun.ply.gg" || host == "192.168.110.90"
}

pub fn compute_external_server_id(raw: &str) -> String {
    format!("ext_{}", short_host_hash(raw))
}

fn short_host_hash(raw: &str) -> String {
    let mut norm = raw.trim().to_ascii_lowercase();
    if norm.is_empty() {
        norm = "unknown".to_owned();
    }
    if !norm.contains(':') {
        norm.push_str(":25565");
    }
    let digest = Sha256::digest(norm.as_bytes());
    let mut out = String::with_capacity(12);
    for b in &digest[..6] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn sanitize_id(raw: &str) -> String {
    let mut s = String::new();
    let mut prev_underscore = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
            s.push(ch);
            prev_underscore = ch == '_';
        } else if !prev_underscore && !s.is_empty() {
            s.push('_');
            prev_underscore = true;
        }
    }
    while s.starts_with('_') {
        s.remove(0);
    }
    while s.ends_with('_') {
        s.pop();
    }
    s.truncate(40);
    s
}

// --- Typed `freedom:bridge` plugin-channel senders ---

fn send_json(v: Value) {
    freedom_bridge::queue_bridge_send_json(&v.to_string());
}

pub fn send_hello() {
    send_json(json!({ "t": "hello" }));
}

pub fn send_shop_buy(item_id: &str, qty: u32) {
    send_json(json!({ "t": "shop_buy", "item_id": item_id, "qty": qty }));
}

pub fn send_shop_sell(item_id: &str, qty: u32) {
    send_json(json!({ "t": "shop_sell", "item_id": item_id, "qty": qty }));
}

pub fn send_sell_hand() {
    send_json(json!({ "t": "shop_sell_hand" }));
}

pub fn send_pay(to_user: &str, amount: f64) {
    send_json(json!({ "t": "pay", "to": to_user, "amount": amount }));
}

pub fn send_trade_send(buyer: &str, item_key: &str, qty: u32, price: f64) {
    send_json(json!({
        "t": "trade_send",
        "buyer": buyer,
        "item_key": item_key,
        "qty": qty,
        "price": price,
    }));
}

pub fn send_trade_inbox() {
    send_json(json!({ "t": "trade_inbox" }));
}

pub fn send_trade_respond(trade_id: &str, action: &str) {
    send_json(json!({ "t": "trade_respond", "trade_id": trade_id, "action": action }));
}

pub fn send_quick_cmd(name: &str, arg: Option<&str>) {
    let mut o = json!({ "t": "cmd", "name": name });
    if let Some(a) = arg.map(str::trim).filter(|s| !s.is_empty()) {
        o["arg"] = json!(a);
    }
    send_json(o);
}

pub fn send_map_privacy(show_location: bool) {
    send_json(json!({ "t": "map_privacy", "show_location": show_location }));
}

pub fn request_map_players() {
    send_json(json!({ "t": "map_players" }));
}

pub fn send_team_join(team: &str) {
    send_json(json!({ "t": "team_action", "action": "join", "team": team }));
}

pub fn send_team_leave() {
    send_json(json!({ "t": "team_action", "action": "leave" }));
}

pub fn request_badges_players() {
    send_json(json!({ "t": "badges_players" }));
}

pub fn send_admin_toggle(kind: &str, key: &str, value: bool) {
    send_json(json!({ "t": "admin_toggle", "kind": kind, "key": key, "value": value }));
}

pub fn send_admin_shop_add_hand(name: &str, category: &str, buy: f64, sell: f64) {
    send_json(json!({
        "t": "admin_shop_add_hand",
        "name": name,
        "cat": category,
        "buy": buy,
        "sell": sell,
    }));
}

pub fn send_admin_shop_remove(id: &str) {
    send_json(json!({ "t": "admin_shop_remove", "id": id }));
}

pub fn send_admin_reload() {
    send_json(json!({ "t": "admin_reload" }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolation_modes_and_handshake_work_without_leaks() {
        let mut s = ServerSession::default();
        assert_eq!(s.mode, SessionMode::FreedomSmp);
        assert!(s.is_feature_unlocked("shop"));
        assert!(!s.has_admin_access());

        s.enter_server("play.hypixel.net", "Hypixel");
        assert_eq!(s.mode, SessionMode::ExternalNoPlugin);
        assert!(s.server_id.starts_with("ext_"));
        assert!(!s.is_feature_unlocked("shop"));
        assert!(s.is_feature_unlocked("voice_3d"));
        assert!(s.is_feature_unlocked("voice_team"));
        assert!(s.is_feature_unlocked("custom_skins"));

        let hs = json!({
            "t": "handshake",
            "bridge_version": "1.0.0",
            "server_id": "My Cool SMP!",
            "server_name": "Cool SMP",
            "economy_symbol": "$",
            "economy_provider": "Vault",
            "is_admin": true,
            "balance": 250.5,
            "features": { "shop": true, "fair_trade": false },
            "commands": { "home": { "enabled": true, "template": "home" } },
            "shop": [{ "id": "d1", "key": "diamond", "name": "Diamond", "cat": "Ores", "buy": 100.0, "sell": 40.0, "max": 64 }]
        });
        s.apply_bridge_handshake(&hs);
        assert_eq!(s.mode, SessionMode::BridgePlugin);
        assert!(s.server_id.starts_with("my_cool_smp_"));
        assert!(s.has_admin_access());
        assert!(s.is_feature_unlocked("shop"));
        assert!(s.owner_disabled_feature("fair_trade"));
        assert!(s.is_command_unlocked("home"));
        assert_eq!(s.shop_items.len(), 1);

        s.leave_server();
        assert_eq!(s.server_id, "none");
        assert!(!s.is_admin);
        assert!(s.shop_items.is_empty());
        assert_eq!(s.balance, 0.0);
    }
}

//! Freedom SMP Native Rust In-Game Overlays for PC Edition (`#[cfg(not(target_os = "android"))]`).
//!
//! Full parity with Android v2.5.0:
//! - `Freedom Hub` (`Right Shift` or `F8`, mouse cursor auto-unlocked while open):
//!   Smart Shop (categories, live search, Balance, `Sell Hand`, qty popup `1x/16x/32x/64x/Max`),
//!   Fair Trade, Pay, Teams, Skins Wardrobe, Voice controls, Quick Commands, & Admin Panel.
//! - Per-server auto-isolation & Obsidian Lock Modal (`🔒`) with 1-tap plugin link copy.
//! - Cross-server isolated 3D/Team Voice (`V` PTT/Open-Mic, `M` Mute).
//! - Fullscreen 2D/2.5D World Map (`N`) + Waypoints + Privacy toggle + `XYZ` HUD & Minimap.

#[path = "freedom_pc_hub.rs"]
mod hub;

use super::{Dim, Game, Screen};
use horizon_client::freedom_bridge;
use horizon_client::freedom_pc::{
    self, FREEDOM_BRIDGE_URL, PcConfig, SHADER_STYLES, SHADER_TIERS,
    net_api::{self, EconomyApiResult, OnlinePlayer, ShopCatalogItem},
    session::{self, BridgeEvent, ServerSession, SessionMode},
    skins::{self, FaceCache},
    voice::{self, VoiceEngine},
    world_map::WorldMapState,
};
use horizon_client::hud::HudBatch;
use horizon_client::shader_pack_list::{self, Entry as ShaderEntry, Kind as ShaderKind};
use horizon_client::ui_theme::{Face, Ui, color};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use winit::keyboard::{Key, KeyCode};

const BG_BACKDROP: u32 = color::hex(0x05080F, 185);
const BG_SHEET: u32 = color::hex(0x0E131D, 246);
const BG_CARD: u32 = color::hex(0x161D2B, 255);
const BG_CARD_SEL: u32 = color::hex(0x1F293D, 255);
const BG_INPUT: u32 = color::hex(0x090D14, 255);
const BG_BTN: u32 = color::hex(0x222C40, 255);
const BORDER: u32 = color::hex(0x2A364F, 255);
const ACCENT: u32 = color::hex(0xF59E0B, 255);
const ON_ACCENT: u32 = color::hex(0x0B1120, 255);
const EMERALD: u32 = color::hex(0x10B981, 255);
const SKY: u32 = color::hex(0x38BDF8, 255);
const CORAL: u32 = color::hex(0xEF4444, 255);
const TEXT: u32 = color::hex(0xF8FAFC, 255);
const TEXT_SEC: u32 = color::hex(0x94A3B8, 255);

const SHOP_CATEGORIES: [&str; 8] = [
    "All",
    "Blocks",
    "Ores",
    "PvP & Gear",
    "Food",
    "Farming",
    "Redstone",
    "Nether & End",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HubTab {
    Shop,
    Trade,
    Pay,
    Teams,
    Players,
    Graphics,
    Shaders,
    Skins,
    Voice,
    Commands,
    Admin,
}

impl HubTab {
    fn label(self) -> &'static str {
        match self {
            HubTab::Shop => "Shop",
            HubTab::Trade => "Trade",
            HubTab::Pay => "Pay",
            HubTab::Teams => "Teams",
            HubTab::Players => "Players",
            HubTab::Graphics => "Graphics",
            HubTab::Shaders => "Shaders",
            HubTab::Skins => "Skins",
            HubTab::Voice => "Voice",
            HubTab::Commands => "Commands",
            HubTab::Admin => "Admin",
        }
    }
    fn feature_key(self) -> Option<&'static str> {
        match self {
            HubTab::Shop => Some("shop"),
            HubTab::Trade => Some("fair_trade"),
            HubTab::Pay => Some("pay"),
            HubTab::Teams => Some("teams"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputBox {
    None,
    ShopSearch,
    PayTarget,
    PayAmount,
    TradeBuyer,
    TradePrice,
    TeamInput,
    WpName,
    CmdArg,
    AdminShopName,
    AdminShopCat,
    AdminShopBuy,
    AdminShopSell,
    FeedbackComment,
}

#[derive(Clone, Debug)]
struct ShopCard {
    is_bridge: bool,
    native_id: u16,
    bridge_id: String,
    key: String,
    name: String,
    category: String,
    unit_buy: f64,
    unit_sell: f64,
    max_stack: u32,
}

#[derive(Clone, Debug)]
struct LockModal {
    feature: String,
    owner_disabled: bool,
}

enum BgUpdate {
    Catalog(Vec<ShopCatalogItem>),
    Balance(i64),
    Online(Vec<OnlinePlayer>),
    Profile(net_api::ProfileStats),
    TpaInbox(Vec<net_api::TpaEntry>),
    ApiAction(EconomyApiResult),
    SkinStatus(String),
    ModelsList(String),
    MicDevices(Vec<String>),
}

#[derive(Clone, Debug)]
enum HitAct {
    CloseOverlay,
    OpenHub,
    Tab(HubTab),
    Focus(InputBox),
    ShopCat(usize),
    SellHand,
    OpenQty(ShopCard),
    CloseQty,
    SetQty(u32),
    StepQty(i32),
    QtyBuy,
    QtySell,
    SendPay,
    SelectTradeItem(String),
    SendTrade,
    TradeResp(String, String),
    TeamJoin,
    TeamLeave,
    SelectSkin(String),
    ToggleSkinModel,
    SelectModel3d(String),
    ClearModel3d,
    SetModelsQuality(u8),
    RefreshModels3d,
    ToggleMute,
    ToggleOpenMic,
    ToggleMegaphone,
    CycleMic,
    SetVoiceMode(u8),
    StepMicGain(i8),
    StepNoiseGate(i8),
    ToggleNoiseCancel,
    StepSpeakerVol(i8),
    QuickCmd(String),
    AdminReload,
    AdminAddHand,
    AdminToggle(&'static str, String, bool),
    CloseLock,
    CopyPluginLink,
    ToggleMap3d,
    MapZoom(f32),
    ToggleMapPrivacy,
    AddWaypoint,
    DeleteWaypoint(u64),
    TpWaypoint(i32, i32, i32),
    SetShaderPack(String),
    SetShaderTier(u8),
    SetShaderStyle(u8),
    ToggleWaving,
    ToggleBloom,
    ToggleViewBobbing,
    SetPresentMode(String),
    RefreshShaders,
    ToggleShopSort,
    ToggleCaveCulling,
    ToggleEntityCullingCfg,
    ToggleShadowCacheCfg,
    ToggleVisualPolish,
    ToggleNameplateHud,
    StepRenderDist(i32),
    StepSimDist(i32),
    StepRenderScale(i32),
    CycleMaxFps,
    TpaSend(String, bool),
    TpaRespond(String, String),
    PayTo(String),
    ToggleCornerMap,
    ToggleXyzHud,
    ToggleFpsPill,
    TogglePerfProfiler,
    SendLogsAndFps,
    SetFeedbackCat(u8),
    SendFeedback,
}

pub(super) struct FreedomPcState {
    pub home: PathBuf,
    pub cfg: PcConfig,
    pub session: ServerSession,
    pub voice: VoiceEngine,
    pub map: WorldMapState,
    pub hub_open: bool,
    pub map_open: bool,
    tab: HubTab,
    focus: InputBox,
    lock: Option<LockModal>,
    qty_card: Option<(ShopCard, u32)>,
    shop_cat_idx: usize,
    shop_search: String,
    pay_target: String,
    pay_amount: String,
    trade_buyer: String,
    trade_price: String,
    trade_selected_key: String,
    team_input: String,
    wp_name: String,
    cmd_arg: String,
    admin_shop_name: String,
    admin_shop_cat: String,
    admin_shop_buy: String,
    admin_shop_sell: String,
    native_catalog: Vec<ShopCatalogItem>,
    native_balance: i64,
    native_online: Vec<OnlinePlayer>,
    mic_devices: Vec<String>,
    cached_skins: Vec<skins::SkinEntry>,
    faces: FaceCache,
    hits: Vec<([f32; 4], HitAct)>,
    last_hit_transform: (f32, f32),
    bg_rx: Receiver<BgUpdate>,
    bg_tx: Sender<BgUpdate>,
    last_refresh: Instant,
    toast: Option<(String, u32, Instant)>,
    active_addr: String,
    active_gpu_name: String,
    active_backend_name: String,
    sent_checkin: bool,
    last_auto_log_at: Instant,
    last_freeze_report_at: Option<Instant>,
    last_tick_at: Instant,
    mic_scan_inflight: bool,
    shader_packs: Vec<ShaderEntry>,
    view_bobbing_mirror: bool,
    last_draw_at: Option<Instant>,
    frame_ms_peak: f32,
    frame_ms_shown: f32,
    frame_ms_reset_at: Instant,
    scroll: f32,
    hit_clip: Option<[f32; 4]>,
    shop_sort_asc: bool,
    icon_cache: HashMap<String, Option<(u32, u32, Vec<u8>)>>,
    profile: Option<net_api::ProfileStats>,
    tpa_inbox: Vec<net_api::TpaEntry>,
    synced_local_name: String,
    synced_model_3d: String,
    synced_models_quality: u8,
    synced_perf_profiler: bool,
    in_singleplayer_session: bool,
    hud_pill_key: (i32, i32, i32, &'static str, i32, i32, bool),
    hud_pill_text: String,
    hud_pill_width: f32,
    hud_pill_rim: u32,
    hud_pill_scale_bits: u32,
    hud_pill_updated_at: Option<Instant>,
    hud_voice_lbl: &'static str,
    hud_voice_width: f32,
    hud_voice_scale_bits: u32,
    hud_perf_text: String,
    hud_perf_width: f32,
    hud_perf_updated_at: Option<Instant>,
    feedback_cat: u8,
    feedback_comment: String,
    voice_join_at: Option<Instant>,
    voice_auth_received_this_session: bool,
    voice_fallback_count: u8,
    voice_repair_cooldown_until: Option<Instant>,
}

impl Default for FreedomPcState {
    fn default() -> Self {
        let home = Game::game_dir();
        let cfg = PcConfig::load(&home);
        let mut map = WorldMapState::new();
        map.iso_3d = cfg.map_3d_mode;
        map.load_waypoints(&home);
        let mut voice = VoiceEngine::new();
        voice.apply_settings(
            cfg.voice_muted,
            cfg.voice_open_mic,
            cfg.voice_mic_gain,
            cfg.voice_noise_gate,
            cfg.voice_noise_cancel,
            cfg.voice_speaker_vol,
            cfg.voice_range_mode,
        );
        voice.set_nr_mode(voice::VoiceNrMode::from_u8(cfg.voice_nr_mode));
        let (bg_tx, bg_rx) = mpsc::channel();
        let shader_packs = shader_pack_list::scan(&home.join("shaderpacks"));
        horizon_client::glb_avatars::init_runtime(
            &home,
            "",
            horizon_client::freedom_pc::system_total_ram_mb(),
            cfg.models_quality,
        );
        Self {
            home,
            cfg,
            session: ServerSession::default(),
            voice,
            map,
            hub_open: false,
            map_open: false,
            tab: HubTab::Shop,
            focus: InputBox::None,
            lock: None,
            qty_card: None,
            shop_cat_idx: 0,
            shop_search: String::new(),
            pay_target: String::new(),
            pay_amount: String::new(),
            trade_buyer: String::new(),
            trade_price: String::new(),
            trade_selected_key: String::new(),
            team_input: String::new(),
            wp_name: String::new(),
            cmd_arg: String::new(),
            admin_shop_name: String::new(),
            admin_shop_cat: "Blocks".to_owned(),
            admin_shop_buy: "10".to_owned(),
            admin_shop_sell: "4".to_owned(),
            native_catalog: Vec::new(),
            native_balance: 0,
            native_online: Vec::new(),
            mic_devices: Vec::new(),
            cached_skins: Vec::new(),
            faces: FaceCache::default(),
            hits: Vec::new(),
            last_hit_transform: (1.0, 1.0),
            bg_rx,
            bg_tx,
            last_refresh: Instant::now() - Duration::from_secs(60),
            toast: None,
            active_addr: String::new(),
            active_gpu_name: String::new(),
            active_backend_name: String::new(),
            sent_checkin: false,
            last_auto_log_at: Instant::now(),
            last_freeze_report_at: None,
            last_tick_at: Instant::now(),
            mic_scan_inflight: false,
            shader_packs,
            view_bobbing_mirror: false,
            last_draw_at: None,
            frame_ms_peak: 0.0,
            frame_ms_shown: 0.0,
            frame_ms_reset_at: Instant::now(),
            scroll: 0.0,
            hit_clip: None,
            shop_sort_asc: true,
            icon_cache: HashMap::new(),
            profile: None,
            tpa_inbox: Vec::new(),
            synced_local_name: String::new(),
            synced_model_3d: String::new(),
            synced_models_quality: u8::MAX,
            synced_perf_profiler: false,
            in_singleplayer_session: false,
            hud_pill_key: (i32::MIN, i32::MIN, i32::MIN, "", -1, -1, false),
            hud_pill_text: String::new(),
            hud_pill_width: 0.0,
            hud_pill_rim: BORDER,
            hud_pill_scale_bits: 0,
            hud_pill_updated_at: None,
            hud_voice_lbl: "",
            hud_voice_width: 0.0,
            hud_voice_scale_bits: 0,
            hud_perf_text: String::new(),
            hud_perf_width: 0.0,
            hud_perf_updated_at: None,
            feedback_cat: 0,
            feedback_comment: String::new(),
            voice_join_at: None,
            voice_auth_received_this_session: false,
            voice_fallback_count: 0,
            voice_repair_cooldown_until: None,
        }
    }
}

impl FreedomPcState {
    pub fn overlay_open(&self) -> bool {
        self.hub_open || self.map_open
    }

    /// Mouse-wheel scrolling inside the open Hub / panel.
    pub fn scroll_by(&mut self, dy: f32) {
        if self.hub_open && self.lock.is_none() && self.qty_card.is_none() {
            self.scroll = (self.scroll - dy * 44.0).clamp(0.0, 4000.0);
        }
    }

    /// Records a clickable region; regions scrolled outside the content clip are ignored.
    fn push_hit(&mut self, r: [f32; 4], act: HitAct) {
        if self.hit_clip.is_some() || !self.overlay_open() {
            if let Some([x, y, w, h]) = self.hit_clip {
                let cx = r[0] + r[2] * 0.5;
                let cy = r[1] + r[3] * 0.5;
                if cx < x || cx > x + w || cy < y || cy > y + h {
                    return;
                }
            }
        }
        self.hits.push((r, act));
    }

    fn show_toast(&mut self, msg: impl Into<String>, col: u32) {
        self.toast = Some((msg.into(), col, Instant::now() + Duration::from_secs(3)));
    }

    fn on_server_enter(&mut self, addr: &str, username: &str) {
        if self.active_addr == addr && self.session.joined {
            return;
        }
        self.voice.disconnect();
        self.native_catalog.clear();
        self.native_balance = 0;
        self.native_online.clear();
        self.profile = None;
        self.tpa_inbox.clear();
        self.lock = None;
        self.qty_card = None;
        self.scroll = 0.0;
        self.active_addr = addr.to_owned();
        self.session.enter_server(addr, addr);
        self.map.switch_server(&self.home, &self.session.server_id);
        self.voice_join_at = Some(Instant::now());
        self.voice_auth_received_this_session = false;
        self.voice_fallback_count = 0;
        self.voice_repair_cooldown_until = None;
        let (voice_host, voice_port) = voice::resolve_relay_endpoint(
            "",
            0,
            &self.cfg.voice_host,
            self.cfg.voice_port,
        );
        if self.session.mode != SessionMode::FreedomSmp {
            self.voice.connect_external(
                &voice_host,
                voice_port,
                &self.session.server_id,
                username,
                &self.cfg.mic_device,
            );
        } else {
            // Try fast in-memory saved-token auth first (single-flight; never races with pair).
            if self
                .voice
                .has_saved_token_for(&voice_host, voice_port, username)
            {
                let _ = self.voice.connect_saved_token(
                    &voice_host,
                    voice_port,
                    username,
                    &self.cfg.mic_device,
                );
            }
            self.spawn_native_refresh(username);
        }
        // Report live server activity & start playtime session telemetry (matches Android).
        freedom_bridge::push_playtime_join(username, false, addr);
        let udp_host = self.cfg.security_udp_host.clone();
        let udp_port = self.cfg.security_udp_port;
        let user = username.to_owned();
        let gpu = self.active_gpu_name.clone();
        let srv_name = self.session.server_name.clone();
        let srv_addr = addr.to_owned();
        let _ = std::thread::Builder::new()
            .name("freedom-pc-activity".into())
            .spawn(move || {
                let _ = net_api::send_security_activity(
                    &udp_host,
                    udp_port,
                    &user,
                    &gpu,
                    &srv_name,
                    &srv_addr,
                );
            });
        freedom_bridge::set_freedom_minimap_active(self.cfg.show_corner_minimap || self.map_open);
    }

    pub fn on_server_leave(&mut self) {
        freedom_bridge::push_playtime_leave();
        // Flush final latest.log tail asynchronously before clearing session metadata.
        {
            let home = self.home.clone();
            let host = self.cfg.security_udp_host.clone();
            let port = self.cfg.security_udp_port;
            let user = if self.cfg.username.trim().is_empty() {
                "Unknown".to_owned()
            } else {
                self.cfg.username.clone()
            };
            let gpu = self.active_gpu_name.clone();
            let backend = self.active_backend_name.clone();
            let shader = self.cfg.shader_pack.clone();
            let rd = self.cfg.render_distance;
            let scale = self.cfg.render_scale;
            let pm = self.cfg.present_mode.clone();
            let leave_addr = self.active_addr.clone();
            let _ = std::thread::Builder::new()
                .name("freedom-pc-leave-log".into())
                .spawn(move || {
                    let perf = horizon_client::perf_telemetry::latest_snapshot_json();
                    let _ = net_api::auto_upload_session_log(
                        &home,
                        &host,
                        port,
                        &user,
                        &gpu,
                        &backend,
                        &shader,
                        "PC_SESSION_LEAVE",
                        &format!("PC left server ({leave_addr})"),
                        rd,
                        scale,
                        &pm,
                        &perf,
                    );
                });
        }
        self.voice.disconnect();
        self.voice_join_at = None;
        self.voice_auth_received_this_session = false;
        self.voice_fallback_count = 0;
        self.voice_repair_cooldown_until = None;
        self.session.leave_server();
        self.active_addr.clear();
        self.native_catalog.clear();
        self.native_balance = 0;
        self.native_online.clear();
        self.lock = None;
        self.qty_card = None;
        self.hub_open = false;
        self.map_open = false;
        freedom_bridge::set_freedom_minimap_active(false);
    }

    fn spawn_native_refresh(&mut self, username: &str) {
        let host = self.cfg.security_udp_host.clone();
        let port = self.cfg.security_udp_port;
        let user = username.to_owned();
        let tx = self.bg_tx.clone();
        let home = self.home.clone();
        self.last_refresh = Instant::now();
        let _ = std::thread::Builder::new()
            .name("freedom-pc-eco-sync".into())
            .spawn(move || {
                let cat = net_api::fetch_shop_catalog(&host, port);
                if !cat.is_empty() {
                    let _ = tx.send(BgUpdate::Catalog(cat));
                }
                if let Some(bal) = net_api::fetch_balance(&host, port, &user) {
                    let _ = tx.send(BgUpdate::Balance(bal));
                }
                let online = net_api::fetch_online_players(&host, port);
                if !online.is_empty() {
                    let _ = tx.send(BgUpdate::Online(online));
                }
                if let Some(profile) = net_api::fetch_profile(&host, port, &user) {
                    let _ = tx.send(BgUpdate::Profile(profile));
                }
                let tpa = net_api::fetch_tpa_inbox(&host, port, &user);
                let _ = tx.send(BgUpdate::TpaInbox(tpa));
                if let Some(models_json) = net_api::fetch_models_list(&host, port) {
                    let _ = tx.send(BgUpdate::ModelsList(models_json));
                }
                net_api::sync_active_event(&home, &host, port);
            });
    }

    fn spawn_api_post(&self, path: &'static str, body: Value, username: &str) {
        let host = self.cfg.security_udp_host.clone();
        let port = self.cfg.security_udp_port;
        let user = username.to_owned();
        let tx = self.bg_tx.clone();
        let _ = std::thread::Builder::new()
            .name("freedom-pc-eco-tx".into())
            .spawn(move || {
                let res = net_api::economy_post(&host, port, path, body, &user);
                let _ = tx.send(BgUpdate::ApiAction(res));
            });
    }

    fn current_shop_cards(&self) -> Vec<ShopCard> {
        let cat_filter = SHOP_CATEGORIES[self.shop_cat_idx];
        let q = self.shop_search.trim().to_ascii_lowercase();
        let raw: Vec<ShopCard> = if self.session.mode == SessionMode::BridgePlugin {
            self.session
                .shop_items
                .iter()
                .map(|it| ShopCard {
                    is_bridge: true,
                    native_id: 0,
                    bridge_id: it.id.clone(),
                    key: it.key.clone(),
                    name: it.name.clone(),
                    category: it.category.clone(),
                    unit_buy: it.buy,
                    unit_sell: it.sell,
                    max_stack: it.max_stack,
                })
                .collect()
        } else {
            self.native_catalog
                .iter()
                .map(|it| ShopCard {
                    is_bridge: false,
                    native_id: it.id,
                    bridge_id: String::new(),
                    key: it.item_key.clone(),
                    name: it.name.clone(),
                    category: it.category.clone(),
                    unit_buy: it.unit_buy as f64,
                    unit_sell: it.unit_sell as f64,
                    max_stack: 64,
                })
                .collect()
        };
        let cat_low = cat_filter.to_ascii_lowercase();
        let mut list: Vec<ShopCard> = raw
            .into_iter()
            .filter(|c| {
                let c_cat = c.category.to_ascii_lowercase();
                let cat_ok = if cat_filter == "All" {
                    true
                } else if cat_filter == "Nether & End" {
                    c_cat.contains("nether") || c_cat.contains("end")
                } else if let Some(first) = cat_low.replace(" & ", " ").split_whitespace().next() {
                    c_cat.contains(first)
                } else {
                    true
                };
                let q_ok = q.is_empty()
                    || c.name.to_ascii_lowercase().contains(&q)
                    || c.key.to_ascii_lowercase().contains(&q);
                cat_ok && q_ok
            })
            .collect();
        list.sort_by(|a, b| {
            let ord = a.unit_buy.partial_cmp(&b.unit_buy).unwrap_or(std::cmp::Ordering::Equal);
            if self.shop_sort_asc { ord } else { ord.reverse() }
        });
        list
    }

    pub(super) fn hub_pill_hit(&self, cursor: (f32, f32)) -> bool {
        if self.overlay_open() || !self.cfg.show_floating_hub_btn {
            return false;
        }
        let (scale, density) = self.last_hit_transform;
        let density = density.max(1.0);
        let p = (cursor.0 * scale / density, cursor.1 * scale / density);
        self.hits
            .iter()
            .rev()
            .any(|(r, a)| matches!(a, HitAct::OpenHub) && hit_rect(p, *r))
    }
}

impl Game<'_> {
    pub(super) fn freedom_pc_tick(&mut self) {
        // Auto-LOD 3D `.glb` avatars & profiler: only push on actual value changes (zero per-frame RwLock::write).
        let local_name = self.options.player_name();
        if self.freedom_pc.synced_local_name != local_name {
            horizon_client::glb_avatars::set_local_username(&local_name);
            self.freedom_pc.synced_local_name = local_name;
        }
        if self.freedom_pc.synced_model_3d != self.freedom_pc.cfg.model_3d {
            horizon_client::glb_avatars::set_local_model(&self.freedom_pc.cfg.model_3d);
            self.freedom_pc.synced_model_3d = self.freedom_pc.cfg.model_3d.clone();
        }
        if self.freedom_pc.synced_models_quality != self.freedom_pc.cfg.models_quality {
            horizon_client::glb_avatars::set_quality(self.freedom_pc.cfg.models_quality);
            self.freedom_pc.synced_models_quality = self.freedom_pc.cfg.models_quality;
        }
        if self.freedom_pc.synced_perf_profiler != self.freedom_pc.cfg.show_perf_profiler {
            horizon_client::perf_telemetry::set_overlay_enabled(self.freedom_pc.cfg.show_perf_profiler);
            self.freedom_pc.synced_perf_profiler = self.freedom_pc.cfg.show_perf_profiler;
        }
        if let Some(perf_json) = horizon_client::perf_telemetry::take_pending_upload() {
            let host = self.freedom_pc.cfg.security_udp_host.clone();
            let port = self.freedom_pc.cfg.security_udp_port;
            if !host.trim().is_empty() && port > 0 {
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-perf".into())
                    .spawn(move || {
                        let _ = net_api::udp_api_proxy(
                            &host,
                            port,
                            "POST",
                            "/api/security/perf-live",
                            "",
                            &perf_json,
                            Duration::from_secs(3),
                        );
                    });
            }
        }
        if let Some(r) = &self.remote {
            let is_local = self.integrated.is_some() || r.session.address == "local";
            // Do NOT connect singleplayer ("local" / integrated server) to public external voice relay!
            if r.joined && !r.session.address.is_empty() && !is_local {
                self.freedom_pc.in_singleplayer_session = false;
                if self.freedom_pc.active_addr != r.session.address {
                    let addr = r.session.address.clone();
                    let user = r.profile_name.clone();
                    self.freedom_pc.on_server_enter(&addr, &user);
                }
            } else if r.joined && is_local {
                if !self.freedom_pc.active_addr.is_empty() {
                    self.freedom_pc.on_server_leave();
                }
                if !self.freedom_pc.in_singleplayer_session {
                    self.freedom_pc.in_singleplayer_session = true;
                    freedom_bridge::push_playtime_join(&r.profile_name, true, "Singleplayer");
                }
            }
        } else {
            self.freedom_pc.in_singleplayer_session = false;
            if !self.freedom_pc.active_addr.is_empty() {
                self.freedom_pc.on_server_leave();
            }
        }

        // Send device check-in + auto-upload previous crash reports & latest.log once GPU info is ready.
        if !self.freedom_pc.sent_checkin
            && let Some(rend) = &self.renderer
        {
            self.freedom_pc.sent_checkin = true;
            let gpu_name = rend.info.name.clone();
            let backend = format!("{:?}", rend.info.backend);
            self.freedom_pc.active_gpu_name = gpu_name.clone();
            self.freedom_pc.active_backend_name = backend.clone();
            let host = self.freedom_pc.cfg.security_udp_host.clone();
            let port = self.freedom_pc.cfg.security_udp_port;
            let user = self.options.player_name();
            let srv = if self.freedom_pc.active_addr.is_empty() {
                "In-Game".to_owned()
            } else {
                self.freedom_pc.active_addr.clone()
            };
            let home = self.freedom_pc.home.clone();
            let shader = self.freedom_pc.cfg.shader_pack.clone();
            let rd = self.freedom_pc.cfg.render_distance;
            let scale = self.freedom_pc.cfg.render_scale;
            let pm = self.freedom_pc.cfg.present_mode.clone();
            self.freedom_pc.last_auto_log_at = Instant::now();
            let _ = std::thread::Builder::new()
                .name("freedom-pc-checkin".into())
                .spawn(move || {
                    let _ = net_api::send_security_checkin(&host, port, &user, &gpu_name, &backend, &srv);
                    let _ = net_api::scan_and_flush_crash_reports(
                        &home, &host, port, &user, &gpu_name, &shader, &backend,
                    );
                    let perf = horizon_client::perf_telemetry::latest_snapshot_json();
                    let _ = net_api::auto_upload_session_log(
                        &home,
                        &host,
                        port,
                        &user,
                        &gpu_name,
                        &backend,
                        &shader,
                        "PC_AUTO_LOG",
                        &format!("PC startup auto-log ({srv})"),
                        rd,
                        scale,
                        &pm,
                        &perf,
                    );
                });
        }

        // Freeze/stall watchdog + periodic 90s auto-upload of logs/latest.log (never blocks main thread).
        {
            static PC_STALL_COUNT: AtomicU32 = AtomicU32::new(0);
            let now = Instant::now();
            let gap = now.saturating_duration_since(self.freedom_pc.last_tick_at);
            self.freedom_pc.last_tick_at = now;
            let stall_trigger = gap >= Duration::from_secs(4)
                && self.freedom_pc.sent_checkin
                && self
                    .freedom_pc
                    .last_freeze_report_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(60));
            let periodic_trigger = self.freedom_pc.sent_checkin
                && now.saturating_duration_since(self.freedom_pc.last_auto_log_at)
                    >= Duration::from_secs(90);
            if stall_trigger || periodic_trigger {
                if stall_trigger {
                    self.freedom_pc.last_freeze_report_at = Some(now);
                }
                self.freedom_pc.last_auto_log_at = now;
                let kind = if stall_trigger {
                    "PC_FREEZE_WATCHDOG"
                } else {
                    "PC_AUTO_LOG"
                };
                let summary = if stall_trigger {
                    format!(
                        "PC frame stall {:.1}s (server={})",
                        gap.as_secs_f32(),
                        self.freedom_pc.active_addr
                    )
                } else {
                    format!(
                        "PC periodic auto-log (server={}, voice={})",
                        self.freedom_pc.active_addr,
                        self.freedom_pc.voice.snapshot().status_text
                    )
                };
                let home = self.freedom_pc.home.clone();
                let mut gpu_profile_patch: Option<serde_json::Value> = None;
                if stall_trigger && gap >= Duration::from_secs(3) {
                    let count = PC_STALL_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
                    if count >= 2 {
                        let cur = self.freedom_pc.active_backend_name.clone();
                        let lower = cur.to_ascii_lowercase();
                        let prefer = if lower.contains("vulkan") && cfg!(windows) {
                            "dx12"
                        } else if lower.contains("dx12") && cfg!(windows) {
                            "opengl"
                        } else {
                            ""
                        };
                        let mut patch = serde_json::json!({
                            "present_mode": "fifo",
                            "self_healed": true,
                            "stalls_over_3s": count,
                            "demoted_backend": cur,
                            "gpu": self.freedom_pc.active_gpu_name.clone(),
                        });
                        if !prefer.is_empty() {
                            patch["prefer_backend"] = serde_json::Value::String(prefer.to_owned());
                        }
                        gpu_profile_patch = Some(patch);
                    }
                }
                let host = self.freedom_pc.cfg.security_udp_host.clone();
                let port = self.freedom_pc.cfg.security_udp_port;
                let user = self.options.player_name();
                let gpu = self.freedom_pc.active_gpu_name.clone();
                let backend = self.freedom_pc.active_backend_name.clone();
                let shader = self.freedom_pc.cfg.shader_pack.clone();
                let rd = self.freedom_pc.cfg.render_distance;
                let scale = self.freedom_pc.cfg.render_scale;
                let pm = self.freedom_pc.cfg.present_mode.clone();
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-autolog".into())
                    .spawn(move || {
                        if let Some(patch) = gpu_profile_patch {
                            freedom_pc::update_gpu_profile(&home, patch);
                        }
                        let perf = horizon_client::perf_telemetry::latest_snapshot_json();
                        let _ = net_api::auto_upload_session_log(
                            &home, &host, port, &user, &gpu, &backend, &shader, kind, &summary, rd,
                            scale, &pm, &perf,
                        );
                    });
            }
        }

        // Drain playtime heartbeats (join / 60s heartbeat / leave) -> /api/security/playtime.
        freedom_bridge::tick_playtime_heartbeat();
        if let Some(ev) = freedom_bridge::take_playtime_event() {
            let host = self.freedom_pc.cfg.security_udp_host.clone();
            let port = self.freedom_pc.cfg.security_udp_port;
            let gpu = self.freedom_pc.active_gpu_name.clone();
            let _ = std::thread::Builder::new()
                .name("freedom-pc-playtime".into())
                .spawn(move || {
                    let _ = net_api::send_playtime_event(&host, port, &ev, &gpu);
                });
        }

        // Poll `freedom:bridge` plugin messages.
        for ev in self.freedom_pc.session.poll_incoming() {
            match ev {
                BridgeEvent::Handshake => {
                    let sid = self.freedom_pc.session.server_id.clone();
                    let name = self.freedom_pc.session.server_name.clone();
                    self.freedom_pc.map.switch_server(&self.freedom_pc.home, &sid);
                    self.freedom_pc.show_toast(
                        format!("FreedomBridge unlocked: {name}"),
                        EMERALD,
                    );
                    if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                        let user = self.options.player_name();
                        let (voice_host, voice_port) = voice::resolve_relay_endpoint(
                            "",
                            0,
                            &self.freedom_pc.cfg.voice_host,
                            self.freedom_pc.cfg.voice_port,
                        );
                        self.freedom_pc.voice.connect_external(
                            &voice_host,
                            voice_port,
                            &sid,
                            &user,
                            &self.freedom_pc.cfg.mic_device,
                        );
                    }
                }
                BridgeEvent::Result { ok, message, .. } => {
                    self.freedom_pc.show_toast(message, if ok { EMERALD } else { CORAL });
                }
                BridgeEvent::MapPrivacy { show_location, message } => {
                    self.freedom_pc.cfg.map_show_location = show_location;
                    self.freedom_pc.show_toast(message, SKY);
                }
                _ => {}
            }
        }

        // Drain async background updates.
        while let Ok(up) = self.freedom_pc.bg_rx.try_recv() {
            match up {
                BgUpdate::Catalog(cat) => self.freedom_pc.native_catalog = cat,
                BgUpdate::Balance(bal) => self.freedom_pc.native_balance = bal,
                BgUpdate::Online(list) => self.freedom_pc.native_online = list,
                BgUpdate::Profile(p) => self.freedom_pc.profile = Some(p),
                BgUpdate::TpaInbox(list) => self.freedom_pc.tpa_inbox = list,
                BgUpdate::ApiAction(res) => {
                    if let Some(bal) = res.balance {
                        self.freedom_pc.native_balance = bal;
                    }
                    self.freedom_pc.show_toast(
                        if res.message.is_empty() {
                            if res.ok { "Done!".to_owned() } else { "Request failed".to_owned() }
                        } else {
                            res.message
                        },
                        if res.ok { EMERALD } else { CORAL },
                    );
                }
                BgUpdate::SkinStatus(msg) => self.freedom_pc.show_toast(msg, EMERALD),
                BgUpdate::ModelsList(json) => {
                    horizon_client::glb_models::set_remote_models_json(&json);
                }
                BgUpdate::MicDevices(list) => {
                    self.freedom_pc.mic_scan_inflight = false;
                    self.freedom_pc.mic_devices = list;
                    self.freedom_pc.show_toast(
                        if self.freedom_pc.mic_devices.is_empty() {
                            "No microphone detected".to_owned()
                        } else {
                            format!("Found {} mic(s) — click again to switch", self.freedom_pc.mic_devices.len())
                        },
                        SKY,
                    );
                }
            }
        }

        // Handle auto-pairing from `freedomsmp:voice_auth` plugin channel or chat.
        if let Some(auth) = freedom_bridge::take_voice_auth() {
            self.freedom_pc.voice_auth_received_this_session = true;
            let user = if auth.username.is_empty() {
                self.options.player_name()
            } else {
                auth.username
            };
            let (host, port) = voice::resolve_relay_endpoint(
                &auth.host,
                auth.port,
                &self.freedom_pc.cfg.voice_host,
                self.freedom_pc.cfg.voice_port,
            );
            // Persist last known valid voice relay host/port so cold launches never lose it.
            if self.freedom_pc.cfg.voice_host != host || self.freedom_pc.cfg.voice_port != port {
                self.freedom_pc.cfg.voice_host = host.clone();
                self.freedom_pc.cfg.voice_port = port;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            if !self.freedom_pc.voice.is_connected()
                && self.freedom_pc.voice.connect_freedom_paired(
                    &host,
                    port,
                    &auth.code,
                    &user,
                    &self.freedom_pc.cfg.mic_device,
                )
            {
                self.freedom_pc.show_toast("Pairing Freedom Voice...", SKY);
            }
        }

        // Notify only when the relay actually confirms authentication (`PKT_AUTH_OK` / `PKT_EXT_OK`).
        if self.freedom_pc.voice.take_just_connected() {
            let msg = if self.freedom_pc.voice.has_mic() {
                "Freedom Voice connected!"
            } else {
                "Freedom Voice connected (receive-only)"
            };
            self.freedom_pc.show_toast(msg, EMERALD);
        }

        // Seamless re-pair after `AUTH REJECT (bad token)` or expired code (cooldown-guarded).
        if self.freedom_pc.voice.take_needs_repair()
            && self.freedom_pc.session.joined
            && self.freedom_pc.session.mode == SessionMode::FreedomSmp
            && !self.freedom_pc.voice.is_rate_limited()
        {
            let now = Instant::now();
            let ready = self
                .freedom_pc
                .voice_repair_cooldown_until
                .is_none_or(|t| now >= t);
            if ready {
                self.freedom_pc.voice_repair_cooldown_until = Some(now + Duration::from_secs(15));
                self.freedom_pc.voice_auth_received_this_session = false;
                self.freedom_pc.voice_fallback_count = 1;
                freedom_bridge::queue_voice_command();
                self.freedom_pc
                    .show_toast("Voice token expired — re-pairing...", ACCENT);
            }
        }

        // Zero-fail auto-`/voice` fallback at t=2.5s and t=7.0s (matches Android
        // FreedomFloatingMenu.java) if `freedomsmp:voice_auth` did not arrive yet.
        if self.freedom_pc.session.joined
            && self.freedom_pc.session.mode == SessionMode::FreedomSmp
            && !self.freedom_pc.voice.is_connected()
            && !self.freedom_pc.voice.is_rate_limited()
            && !self.freedom_pc.voice_auth_received_this_session
            && let Some(joined) = self.freedom_pc.voice_join_at
        {
            let elapsed = joined.elapsed();
            if self.freedom_pc.voice_fallback_count == 0
                && elapsed >= Duration::from_millis(2500)
            {
                self.freedom_pc.voice_fallback_count = 1;
                freedom_bridge::queue_voice_command();
            } else if self.freedom_pc.voice_fallback_count == 1
                && elapsed >= Duration::from_millis(7000)
            {
                self.freedom_pc.voice_fallback_count = 2;
                freedom_bridge::queue_voice_command();
            }
        }

        // Periodic position update for 3D voice & live map snapshot.
        let want_map = (self.freedom_pc.cfg.show_corner_minimap || self.freedom_pc.map_open)
            && self.title.is_none()
            && self.player.is_some();
        freedom_bridge::set_freedom_minimap_active(want_map);
        if want_map {
            self.freedom_pc.map.poll_snapshot();
        }
        if let Some(p) = &self.player {
            let dim_code = match self.dim {
                Dim::Overworld => 0,
                Dim::Nether => 1,
                Dim::End => 2,
            };
            self.freedom_pc
                .voice
                .tick_position(dim_code, p.position.x, p.position.y, p.position.z);
        }
        // Refresh native economy periodically while Hub is open.
        if self.freedom_pc.hub_open
            && self.freedom_pc.session.mode == SessionMode::FreedomSmp
            && self.freedom_pc.last_refresh.elapsed() >= Duration::from_secs(15)
        {
            let user = self.options.player_name();
            self.freedom_pc.spawn_native_refresh(&user);
        }
    }

    /// Handles PC Freedom hotkeys (`Right Shift`, `F8`, `N`, `V`, `M`, `Esc`) and text entry.
    /// Returns `true` if the event was consumed by an overlay or hotkey.
    pub(super) fn freedom_pc_key(&mut self, key: KeyCode, pressed: bool, repeat: bool, logical: &Key) -> bool {
        if self.title.is_some() {
            return false;
        }
        // Always release Push-to-Talk on `V` key-up even if Hub/Map/Inventory opened meanwhile.
        if key == KeyCode::KeyV && !pressed {
            self.freedom_pc.voice.set_ptt_held(false);
            return false;
        }
        if key == KeyCode::KeyV && !self.freedom_pc.cfg.voice_open_mic && self.screen == Screen::Playing && !self.freedom_pc.overlay_open() {
            self.freedom_pc.voice.set_ptt_held(true);
            return true;
        }
        if !pressed {
            return false;
        }
        // Typing inside an overlay text box captures keys.
        if self.freedom_pc.overlay_open() && self.freedom_pc.focus != InputBox::None {
            if key == KeyCode::Escape {
                self.freedom_pc.focus = InputBox::None;
                return true;
            }
            let max_len = if self.freedom_pc.focus == InputBox::FeedbackComment {
                500
            } else {
                48
            };
            if let Some(target) = active_input_mut(&mut self.freedom_pc) {
                if key == KeyCode::Backspace {
                    target.pop();
                } else if key == KeyCode::Enter {
                    self.freedom_pc.focus = InputBox::None;
                } else if let Key::Character(ch) = logical {
                    for c in ch.chars().filter(|c| !c.is_control()) {
                        if target.len() < max_len {
                            target.push(c);
                        }
                    }
                }
            }
            return true;
        }

        if repeat {
            return self.freedom_pc.overlay_open();
        }
        match key {
            KeyCode::ShiftRight | KeyCode::F8 if self.screen == Screen::Playing => {
                self.freedom_pc.hub_open = !self.freedom_pc.hub_open;
                self.freedom_pc.map_open = false;
                self.freedom_pc.focus = InputBox::None;
                self.freedom_pc.lock = None;
                self.freedom_pc.qty_card = None;
                self.freedom_pc.scroll = 0.0;
                self.capture(!self.freedom_pc.overlay_open());
                if self.freedom_pc.hub_open {
                    if self.freedom_pc.session.mode == SessionMode::FreedomSmp {
                        let user = self.options.player_name();
                        self.freedom_pc.spawn_native_refresh(&user);
                    } else if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                        session::request_badges_players();
                        session::send_trade_inbox();
                    }
                }
                return true;
            }
            KeyCode::KeyN if self.screen == Screen::Playing && !self.freedom_pc.hub_open => {
                self.freedom_pc.map_open = !self.freedom_pc.map_open;
                self.freedom_pc.focus = InputBox::None;
                self.capture(!self.freedom_pc.overlay_open());
                if self.freedom_pc.map_open && self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    session::request_map_players();
                }
                return true;
            }
            KeyCode::KeyM if self.screen == Screen::Playing && !self.freedom_pc.overlay_open() => {
                self.freedom_pc.cfg.voice_muted = !self.freedom_pc.cfg.voice_muted;
                self.freedom_pc.voice.apply_settings(
                    self.freedom_pc.cfg.voice_muted,
                    self.freedom_pc.cfg.voice_open_mic,
                    self.freedom_pc.cfg.voice_mic_gain,
                    self.freedom_pc.cfg.voice_noise_gate,
                    self.freedom_pc.cfg.voice_noise_cancel,
                    self.freedom_pc.cfg.voice_speaker_vol,
                    self.freedom_pc.cfg.voice_range_mode,
                );
                let msg = if self.freedom_pc.cfg.voice_muted { "Voice Muted" } else { "Voice Unmuted" };
                self.freedom_pc.show_toast(msg, if self.freedom_pc.cfg.voice_muted { CORAL } else { EMERALD });
                return true;
            }
            KeyCode::Escape if self.freedom_pc.overlay_open() => {
                if self.freedom_pc.lock.take().is_some() || self.freedom_pc.qty_card.take().is_some() {
                    return true;
                }
                self.freedom_pc.hub_open = false;
                self.freedom_pc.map_open = false;
                self.freedom_pc.focus = InputBox::None;
                self.capture(true);
                return true;
            }
            _ => self.freedom_pc.overlay_open(),
        }
    }

    pub(super) fn freedom_pc_click(&mut self) -> bool {
        if !self.freedom_pc.overlay_open() && !self.freedom_pc.hub_pill_hit(self.cursor) {
            return false;
        }
        // Transform Minecraft GUI pixels to Ui dp coordinates identically to `Ui::new`.
        let (scale, density) = self.freedom_pc.last_hit_transform;
        let density = density.max(1.0);
        let cursor = (self.cursor.0 * scale / density, self.cursor.1 * scale / density);
        let hit = self
            .freedom_pc
            .hits
            .iter()
            .rev()
            .find(|(r, _)| hit_rect(cursor, *r))
            .map(|(_, a)| a.clone());
        if let Some(act) = hit {
            self.freedom_pc_action(act);
        } else {
            self.freedom_pc.focus = InputBox::None;
        }
        true
    }

    fn freedom_pc_action(&mut self, act: HitAct) {
        let username = self.options.player_name();
        match act {
            HitAct::OpenHub => {
                self.freedom_pc.hub_open = true;
                self.freedom_pc.map_open = false;
                self.freedom_pc.focus = InputBox::None;
                self.freedom_pc.lock = None;
                self.freedom_pc.qty_card = None;
                self.capture(false);
                if self.freedom_pc.session.mode == SessionMode::FreedomSmp {
                    let user = self.options.player_name();
                    self.freedom_pc.spawn_native_refresh(&user);
                }
            }
            HitAct::CloseOverlay => {
                self.freedom_pc.hub_open = false;
                self.freedom_pc.map_open = false;
                self.freedom_pc.focus = InputBox::None;
                self.freedom_pc.lock = None;
                self.freedom_pc.qty_card = None;
                self.capture(true);
            }
            HitAct::Tab(t) => {
                if t == HubTab::Admin && !self.freedom_pc.session.has_admin_access() {
                    self.freedom_pc.lock = Some(LockModal {
                        feature: "In-Game Admin Panel".to_owned(),
                        owner_disabled: false,
                    });
                    return;
                }
                if let Some(fk) = t.feature_key()
                    && !self.freedom_pc.session.is_feature_unlocked(fk)
                {
                    self.freedom_pc.lock = Some(LockModal {
                        feature: t.label().to_owned(),
                        owner_disabled: self.freedom_pc.session.owner_disabled_feature(fk),
                    });
                    return;
                }
                self.freedom_pc.tab = t;
                self.freedom_pc.focus = InputBox::None;
                self.freedom_pc.qty_card = None;
                self.freedom_pc.scroll = 0.0;
                if t == HubTab::Shaders {
                    self.freedom_pc.shader_packs =
                        shader_pack_list::scan(&self.freedom_pc.home.join("shaderpacks"));
                }
            }
            HitAct::Focus(b) => self.freedom_pc.focus = b,
            HitAct::ShopCat(i) => self.freedom_pc.shop_cat_idx = i.min(SHOP_CATEGORIES.len() - 1),
            HitAct::SellHand => {
                if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    session::send_sell_hand();
                } else {
                    let sel_slot = u64::from(freedom_bridge::selected_hotbar_slot());
                    let inv_raw = freedom_bridge::inventory_json();
                    let held = serde_json::from_str::<Value>(&inv_raw)
                        .ok()
                        .and_then(|v| {
                            v.as_array().and_then(|arr| {
                                arr.iter().find_map(|it| {
                                    let slot = it.get("slot").and_then(Value::as_u64)?;
                                    if slot != sel_slot {
                                        return None;
                                    }
                                    let key = it
                                        .get("key")
                                        .and_then(Value::as_str)
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())?;
                                    let qty = it.get("count").and_then(Value::as_u64).unwrap_or(0);
                                    if qty == 0 {
                                        return None;
                                    }
                                    Some((key.to_owned(), qty.clamp(1, 64)))
                                })
                            })
                        });
                    if let Some((item_key, qty)) = held {
                        self.freedom_pc.spawn_api_post(
                            "/api/economy/sell-hand",
                            json!({ "item_key": item_key, "qty": qty }),
                            &username,
                        );
                    } else {
                        self.freedom_pc
                            .show_toast("Hold a sellable item in your hand first", CORAL);
                    }
                }
            }
            HitAct::OpenQty(card) => self.freedom_pc.qty_card = Some((card, 1)),
            HitAct::CloseQty => self.freedom_pc.qty_card = None,
            HitAct::SetQty(q) => {
                if let Some((card, qty)) = &mut self.freedom_pc.qty_card {
                    *qty = q.clamp(1, card.max_stack.max(64));
                }
            }
            HitAct::StepQty(d) => {
                if let Some((card, qty)) = &mut self.freedom_pc.qty_card {
                    let next = (*qty as i32 + d).clamp(1, card.max_stack.max(64) as i32);
                    *qty = next as u32;
                }
            }
            HitAct::QtyBuy => {
                if let Some((card, qty)) = self.freedom_pc.qty_card.clone() {
                    if card.is_bridge {
                        session::send_shop_buy(&card.bridge_id, qty);
                    } else {
                        self.freedom_pc.spawn_api_post(
                            "/api/economy/buy",
                            json!({ "item_id": card.native_id, "qty": qty }),
                            &username,
                        );
                    }
                    self.freedom_pc.qty_card = None;
                }
            }
            HitAct::QtySell => {
                if let Some((card, qty)) = self.freedom_pc.qty_card.clone() {
                    if card.is_bridge {
                        session::send_shop_sell(&card.bridge_id, qty);
                    } else {
                        self.freedom_pc.spawn_api_post(
                            "/api/economy/sell",
                            json!({ "item_id": card.native_id, "qty": qty }),
                            &username,
                        );
                    }
                    self.freedom_pc.qty_card = None;
                }
            }
            HitAct::SendPay => {
                let amt = self.freedom_pc.pay_amount.trim().parse::<f64>().unwrap_or(0.0);
                let to = self.freedom_pc.pay_target.trim().to_owned();
                if !to.is_empty() && amt > 0.0 {
                    if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                        session::send_pay(&to, amt);
                    } else {
                        self.freedom_pc.spawn_api_post(
                            "/api/economy/pay",
                            json!({ "to": to, "amount": amt.round() as i64 }),
                            &username,
                        );
                    }
                }
            }
            HitAct::SelectTradeItem(k) => self.freedom_pc.trade_selected_key = k,
            HitAct::SendTrade => {
                let buyer = self.freedom_pc.trade_buyer.trim().to_owned();
                let key = self.freedom_pc.trade_selected_key.clone();
                let price = self.freedom_pc.trade_price.trim().parse::<f64>().unwrap_or(0.0);
                if !buyer.is_empty() && !key.is_empty() && price >= 0.0 {
                    if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                        session::send_trade_send(&buyer, &key, 1, price);
                    } else {
                        self.freedom_pc.spawn_api_post(
                            "/api/economy/trade/send",
                            json!({ "buyer": buyer, "item_key": key, "qty": 1, "price": price.round() as i64 }),
                            &username,
                        );
                    }
                }
            }
            HitAct::TradeResp(id, action) => {
                if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    session::send_trade_respond(&id, &action);
                } else {
                    self.freedom_pc.spawn_api_post(
                        "/api/economy/trade/respond",
                        json!({ "trade_id": id, "action": action }),
                        &username,
                    );
                }
            }
            HitAct::TeamJoin => {
                let t = self.freedom_pc.team_input.trim().to_owned();
                if !t.is_empty() {
                    if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                        session::send_team_join(&t);
                    }
                    self.freedom_pc.cfg.voice_team_name = t.clone();
                    self.freedom_pc.voice.set_team(self.freedom_pc.cfg.voice_team_mode, &t);
                }
            }
            HitAct::TeamLeave => {
                if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    session::send_team_leave();
                }
                self.freedom_pc.cfg.voice_team_name.clear();
                self.freedom_pc.voice.set_team(0, "");
            }
            HitAct::SelectSkin(id) => {
                self.freedom_pc.cfg.skin_id = id.clone();
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                let model = self.freedom_pc.cfg.skin_model.clone();
                match skins::apply_active_skin(&self.freedom_pc.home, &username, &id, &model) {
                    Ok(bytes) => {
                        let host = self.freedom_pc.cfg.security_udp_host.clone();
                        let port = self.freedom_pc.cfg.security_udp_port;
                        let tx = self.freedom_pc.bg_tx.clone();
                        let _ = std::thread::Builder::new()
                            .name("freedom-pc-skin".into())
                            .spawn(move || {
                                let ok = net_api::upload_skin_sync(&host, port, &username, &bytes, &model);
                                let _ = tx.send(BgUpdate::SkinStatus(if ok {
                                    "Skin synced (Android + PC)!".to_owned()
                                } else {
                                    "Skin applied locally!".to_owned()
                                }));
                            });
                    }
                    Err(e) => self.freedom_pc.show_toast(e, CORAL),
                }
            }
            HitAct::ToggleSkinModel => {
                self.freedom_pc.cfg.skin_model = if self.freedom_pc.cfg.skin_model == "slim" {
                    "classic".to_owned()
                } else {
                    "slim".to_owned()
                };
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                let id = self.freedom_pc.cfg.skin_id.clone();
                let model = self.freedom_pc.cfg.skin_model.clone();
                match skins::apply_active_skin(&self.freedom_pc.home, &username, &id, &model) {
                    Ok(bytes) => {
                        let host = self.freedom_pc.cfg.security_udp_host.clone();
                        let port = self.freedom_pc.cfg.security_udp_port;
                        let tx = self.freedom_pc.bg_tx.clone();
                        let _ = std::thread::Builder::new()
                            .name("freedom-pc-skin".into())
                            .spawn(move || {
                                let ok = net_api::upload_skin_sync(&host, port, &username, &bytes, &model);
                                let _ = tx.send(BgUpdate::SkinStatus(if ok {
                                    "Skin model synced!".to_owned()
                                } else {
                                    "Skin model saved locally!".to_owned()
                                }));
                            });
                    }
                    Err(e) => self.freedom_pc.show_toast(e, CORAL),
                }
            }
            HitAct::SetModelsQuality(q) => {
                let q = q.min(4);
                self.freedom_pc.cfg.models_quality = q;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                horizon_client::glb_avatars::set_quality(q);
                self.freedom_pc.show_toast(
                    format!(
                        "3D Models Quality: {} ({})",
                        horizon_client::glb_models::quality_label(q),
                        horizon_client::glb_models::active_quality_label()
                    ),
                    SKY,
                );
            }
            HitAct::RefreshModels3d => {
                horizon_client::glb_models::refresh_manifest();
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.freedom_pc.show_toast("3D model catalog refresh requested", SKY);
            }
            HitAct::SelectModel3d(id) => {
                self.freedom_pc.cfg.model_3d = id.clone();
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                horizon_client::glb_avatars::set_local_model(&id);
                let host = self.freedom_pc.cfg.security_udp_host.clone();
                let port = self.freedom_pc.cfg.security_udp_port;
                let tx = self.freedom_pc.bg_tx.clone();
                let user = username.clone();
                let model = id.clone();
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-model3d".into())
                    .spawn(move || {
                        let ok = net_api::set_model_3d(&host, port, &user, &model);
                        let _ = tx.send(BgUpdate::SkinStatus(if ok {
                            format!("3D skin set: {model} (2D fallback synced!)")
                        } else {
                            format!("3D skin saved locally: {model} (server sync failed)")
                        }));
                    });
            }
            HitAct::ClearModel3d => {
                self.freedom_pc.cfg.model_3d.clear();
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                horizon_client::glb_avatars::set_local_model("");
                let host = self.freedom_pc.cfg.security_udp_host.clone();
                let port = self.freedom_pc.cfg.security_udp_port;
                let tx = self.freedom_pc.bg_tx.clone();
                let user = username.clone();
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-model3d".into())
                    .spawn(move || {
                        let ok = net_api::set_model_3d(&host, port, &user, "");
                        let _ = tx.send(BgUpdate::SkinStatus(if ok {
                            "3D skin cleared (2D fallback restored!)".to_owned()
                        } else {
                            "3D skin cleared locally".to_owned()
                        }));
                    });
            }
            HitAct::ToggleMute => {
                self.freedom_pc.cfg.voice_muted = !self.freedom_pc.cfg.voice_muted;
                self.sync_voice_settings();
            }
            HitAct::ToggleOpenMic => {
                self.freedom_pc.cfg.voice_open_mic = !self.freedom_pc.cfg.voice_open_mic;
                self.sync_voice_settings();
            }
            HitAct::CycleMic => {
                if self.freedom_pc.mic_devices.is_empty() {
                    if !self.freedom_pc.mic_scan_inflight {
                        self.freedom_pc.mic_scan_inflight = true;
                        let tx = self.freedom_pc.bg_tx.clone();
                        let _ = std::thread::Builder::new()
                            .name("freedom-pc-mic-scan".into())
                            .spawn(move || {
                                let _ = tx.send(BgUpdate::MicDevices(voice::list_input_devices()));
                            });
                        self.freedom_pc.show_toast("Scanning microphones...", SKY);
                    }
                } else {
                    let cur = self
                        .freedom_pc
                        .mic_devices
                        .iter()
                        .position(|d| d == &self.freedom_pc.cfg.mic_device);
                    let next = match cur {
                        None => Some(self.freedom_pc.mic_devices[0].clone()),
                        Some(i) if i + 1 < self.freedom_pc.mic_devices.len() => {
                            Some(self.freedom_pc.mic_devices[i + 1].clone())
                        }
                        Some(_) => None,
                    };
                    self.freedom_pc.cfg.mic_device = next.unwrap_or_default();
                    self.freedom_pc.cfg.save(&self.freedom_pc.home);
                    if self.freedom_pc.session.joined && self.freedom_pc.session.mode != SessionMode::FreedomSmp {
                        let (voice_host, voice_port) = voice::resolve_relay_endpoint(
                            "",
                            0,
                            &self.freedom_pc.cfg.voice_host,
                            self.freedom_pc.cfg.voice_port,
                        );
                        self.freedom_pc.voice.connect_external(
                            &voice_host,
                            voice_port,
                            &self.freedom_pc.session.server_id,
                            &username,
                            &self.freedom_pc.cfg.mic_device,
                        );
                    }
                    let label = if self.freedom_pc.cfg.mic_device.is_empty() {
                        "System Default"
                    } else {
                        self.freedom_pc.cfg.mic_device.as_str()
                    };
                    self.freedom_pc.show_toast(format!("Mic: {label}"), SKY);
                }
            }
            HitAct::SetVoiceMode(m) => {
                self.freedom_pc.cfg.voice_team_mode = m;
                self.freedom_pc.voice.set_team(m, &self.freedom_pc.cfg.voice_team_name);
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::StepMicGain(d) => {
                self.freedom_pc.cfg.voice_mic_gain =
                    (self.freedom_pc.cfg.voice_mic_gain + d as f32 * 0.1).clamp(0.0, 2.0);
                self.sync_voice_settings();
            }
            HitAct::StepNoiseGate(d) => {
                self.freedom_pc.cfg.voice_noise_gate =
                    (self.freedom_pc.cfg.voice_noise_gate + d as f32 * 0.005).clamp(0.0, 0.25);
                self.sync_voice_settings();
            }
            HitAct::ToggleNoiseCancel => {
                self.freedom_pc.cfg.voice_noise_cancel = !self.freedom_pc.cfg.voice_noise_cancel;
                self.sync_voice_settings();
                let msg = if self.freedom_pc.cfg.voice_noise_cancel {
                    "Noise Cancellation: ON"
                } else {
                    "Noise Cancellation: OFF"
                };
                self.freedom_pc.show_toast(msg, if self.freedom_pc.cfg.voice_noise_cancel { EMERALD } else { TEXT_SEC });
            }
            HitAct::ToggleMegaphone => {
                let on = self.freedom_pc.voice.toggle_megaphone();
                let msg = if on {
                    "Megaphone: ON (server-wide voice)"
                } else {
                    "Megaphone: OFF (normal range)"
                };
                self.freedom_pc.show_toast(msg, if on { ACCENT } else { TEXT_SEC });
            }
            HitAct::StepSpeakerVol(d) => {
                self.freedom_pc.cfg.voice_speaker_vol =
                    (self.freedom_pc.cfg.voice_speaker_vol + d as f32 * 0.1).clamp(0.0, 2.0);
                self.sync_voice_settings();
            }
            HitAct::QuickCmd(cmd) => {
                if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    let arg = self.freedom_pc.cmd_arg.trim();
                    session::send_quick_cmd(&cmd, (!arg.is_empty()).then_some(arg));
                } else if self.freedom_pc.session.mode == SessionMode::FreedomSmp {
                    let arg = self.freedom_pc.cmd_arg.trim();
                    let full = if arg.is_empty() { cmd } else { format!("{cmd} {arg}") };
                    self.send_unattended_command(&full);
                } else {
                    self.freedom_pc.lock = Some(LockModal {
                        feature: format!("Quick Command /{cmd}"),
                        owner_disabled: false,
                    });
                }
            }
            HitAct::AdminReload => session::send_admin_reload(),
            HitAct::AdminAddHand => {
                let buy = self.freedom_pc.admin_shop_buy.parse::<f64>().unwrap_or(10.0);
                let sell = self.freedom_pc.admin_shop_sell.parse::<f64>().unwrap_or(4.0);
                session::send_admin_shop_add_hand(
                    self.freedom_pc.admin_shop_name.trim(),
                    self.freedom_pc.admin_shop_cat.trim(),
                    buy,
                    sell,
                );
            }
            HitAct::AdminToggle(kind, key, val) => session::send_admin_toggle(kind, &key, val),
            HitAct::CloseLock => self.freedom_pc.lock = None,
            HitAct::CopyPluginLink => {
                if freedom_pc::copy_to_clipboard(FREEDOM_BRIDGE_URL) {
                    self.freedom_pc.show_toast("FreedomBridge download link copied!", EMERALD);
                } else {
                    self.freedom_pc.show_toast("Clipboard unavailable", CORAL);
                }
                self.freedom_pc.lock = None;
            }
            HitAct::ToggleMap3d => {
                self.freedom_pc.map.iso_3d = !self.freedom_pc.map.iso_3d;
                self.freedom_pc.cfg.map_3d_mode = self.freedom_pc.map.iso_3d;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::MapZoom(delta) => {
                self.freedom_pc.map.zoom = (self.freedom_pc.map.zoom + delta).clamp(0.75, 4.0);
            }
            HitAct::ToggleMapPrivacy => {
                let next = !self.freedom_pc.cfg.map_show_location;
                self.freedom_pc.cfg.map_show_location = next;
                if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    session::send_map_privacy(next);
                }
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.freedom_pc.show_toast(
                    if next { "My Location: ON" } else { "My Location: HIDDEN" },
                    SKY,
                );
            }
            HitAct::AddWaypoint => {
                if let Some(p) = &self.player {
                    let dim_code = match self.dim {
                        Dim::Overworld => 0,
                        Dim::Nether => 1,
                        Dim::End => 2,
                    };
                    let nm = if self.freedom_pc.wp_name.trim().is_empty() {
                        format!("WP {}", self.freedom_pc.map.waypoints.len() + 1)
                    } else {
                        self.freedom_pc.wp_name.trim().to_owned()
                    };
                    self.freedom_pc.map.add_waypoint(
                        &self.freedom_pc.home,
                        &nm,
                        p.position.x.floor() as i32,
                        p.position.y.floor() as i32,
                        p.position.z.floor() as i32,
                        dim_code,
                    );
                    self.freedom_pc.wp_name.clear();
                    self.freedom_pc.show_toast(format!("Saved waypoint: {nm}"), EMERALD);
                }
            }
            HitAct::DeleteWaypoint(id) => {
                self.freedom_pc.map.delete_waypoint(&self.freedom_pc.home, id);
            }
            HitAct::TpWaypoint(x, y, z) => {
                if self.remote.is_some() {
                    self.send_unattended_command(&format!("tp @s {x} {y} {z}"));
                }
                self.freedom_pc.map_open = false;
                self.capture(true);
            }
            HitAct::SetShaderPack(name) => {
                self.freedom_pc.cfg.shader_pack = name.clone();
                self.freedom_pc
                    .cfg
                    .write_native_shader_options(&self.freedom_pc.home.join("shaderpacks"));
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.horizon.shader_pack = name.clone();
                self.settings.save(&Self::options_path());
                freedom_bridge::queue_shader_pack(if name.is_empty() {
                    "off".to_owned()
                } else {
                    name.clone()
                });
                self.apply_settings();
                self.freedom_pc.show_toast(
                    if name.is_empty() {
                        "Shaders OFF (Vanilla)".to_owned()
                    } else {
                        format!("Shader: {name}")
                    },
                    EMERALD,
                );
            }
            HitAct::SetShaderTier(_) | HitAct::SetShaderStyle(_) => {
                let name = if self.freedom_pc.home.join("shaderpacks/golden_hour.hshader").is_file() {
                    "golden_hour.hshader".to_owned()
                } else {
                    String::new()
                };
                self.freedom_pc.cfg.shader_pack = name.clone();
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.horizon.shader_pack = name.clone();
                self.settings.save(&Self::options_path());
                freedom_bridge::queue_shader_pack(if name.is_empty() { "off".to_owned() } else { name });
                self.apply_settings();
                self.freedom_pc.show_toast("Legacy fake shader presets removed; using Golden Hour / OFF.", SKY);
            }
            HitAct::ToggleWaving => {
                self.freedom_pc.cfg.waving_world = !self.freedom_pc.cfg.waving_world;
                self.freedom_pc
                    .cfg
                    .write_native_shader_options(&self.freedom_pc.home.join("shaderpacks"));
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::ToggleBloom => {
                self.freedom_pc.cfg.bloom = !self.freedom_pc.cfg.bloom;
                self.freedom_pc
                    .cfg
                    .write_native_shader_options(&self.freedom_pc.home.join("shaderpacks"));
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::ToggleViewBobbing => {
                self.settings.view_bobbing = !self.settings.view_bobbing;
                self.freedom_pc.view_bobbing_mirror = self.settings.view_bobbing;
                self.settings.save(&Self::options_path());
                self.freedom_pc.show_toast(
                    if self.settings.view_bobbing {
                        "Walk Shake (View Bobbing): ON"
                    } else {
                        "Walk Shake (View Bobbing): OFF"
                    },
                    SKY,
                );
            }
            HitAct::SetPresentMode(mode) => {
                self.freedom_pc.cfg.present_mode = mode.clone();
                if mode == "fifo" {
                    self.freedom_pc.cfg.max_fps = 0;
                    self.settings.max_fps = 260;
                }
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.horizon.present_mode = self.freedom_pc.cfg.present_mode_enum();
                self.settings.vsync = mode == "fifo";
                self.settings.save(&Self::options_path());
                self.apply_settings();
                let lbl = match mode.as_str() {
                    "fifo" => "Smooth VSync (Fifo) active",
                    "mailbox" => "Low-Latency (Mailbox) active",
                    _ => "Max FPS (Immediate) active",
                };
                self.freedom_pc.show_toast(lbl, EMERALD);
            }
            HitAct::RefreshShaders => {
                self.freedom_pc.shader_packs =
                    shader_pack_list::scan(&self.freedom_pc.home.join("shaderpacks"));
                self.freedom_pc.show_toast(
                    format!("Found {} shader pack(s)", self.freedom_pc.shader_packs.len()),
                    SKY,
                );
            }
            HitAct::ToggleShopSort => {
                self.freedom_pc.shop_sort_asc = !self.freedom_pc.shop_sort_asc;
                self.freedom_pc.scroll = 0.0;
            }
            HitAct::ToggleCaveCulling => {
                self.freedom_pc.cfg.cave_culling = !self.freedom_pc.cfg.cave_culling;
                self.settings.horizon.cave_culling = self.freedom_pc.cfg.cave_culling;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.save(&Self::options_path());
                self.apply_settings();
                self.freedom_pc.show_toast(
                    format!("Cave Culling: {}", if self.freedom_pc.cfg.cave_culling { "ON" } else { "OFF" }),
                    SKY,
                );
            }
            HitAct::ToggleEntityCullingCfg => {
                self.freedom_pc.cfg.entity_culling = !self.freedom_pc.cfg.entity_culling;
                self.settings.horizon.entity_culling = self.freedom_pc.cfg.entity_culling;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.save(&Self::options_path());
                self.apply_settings();
            }
            HitAct::ToggleShadowCacheCfg => {
                self.freedom_pc.cfg.shadow_cache = !self.freedom_pc.cfg.shadow_cache;
                self.settings.horizon.shadow_cache = self.freedom_pc.cfg.shadow_cache;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.save(&Self::options_path());
                self.apply_settings();
            }
            HitAct::ToggleVisualPolish => {
                self.freedom_pc.cfg.visual_polish = !self.freedom_pc.cfg.visual_polish;
                let flags = if self.freedom_pc.cfg.visual_polish
                    && !self.freedom_pc.cfg.shader_pack.trim().is_empty()
                {
                    7
                } else {
                    0
                };
                freedom_bridge::set_visual_polish_flags(flags);
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::ToggleNameplateHud => {
                self.freedom_pc.cfg.nameplate_hud = !self.freedom_pc.cfg.nameplate_hud;
                freedom_bridge::set_nameplate_hud_enabled(self.freedom_pc.cfg.nameplate_hud);
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::StepRenderDist(d) => {
                let mut v = self.settings.render_distance + d;
                v = v.clamp(4, 16);
                self.settings.render_distance = v;
                self.freedom_pc.cfg.render_distance = v;
                if self.settings.simulation_distance > v {
                    self.settings.simulation_distance = v;
                    self.freedom_pc.cfg.simulation_distance = v;
                }
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.save(&Self::options_path());
                self.apply_settings();
            }
            HitAct::StepSimDist(d) => {
                let max = self.settings.render_distance.clamp(4, 16);
                let v = (self.settings.simulation_distance + d).clamp(4, max);
                self.settings.simulation_distance = v;
                self.freedom_pc.cfg.simulation_distance = v;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.save(&Self::options_path());
                self.apply_settings();
            }
            HitAct::StepRenderScale(d) => {
                let v = (self.settings.horizon.resolution_scale as i32 + d * 5).clamp(75, 100) as u32;
                self.settings.horizon.resolution_scale = v;
                self.freedom_pc.cfg.render_scale = v;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.save(&Self::options_path());
                self.apply_settings();
            }
            HitAct::CycleMaxFps => {
                const STEPS: [u32; 5] = [0, 60, 120, 144, 240];
                let cur = self.freedom_pc.cfg.max_fps;
                let idx = STEPS.iter().position(|&v| v == cur).unwrap_or(0);
                let next = STEPS[(idx + 1) % STEPS.len()];
                self.freedom_pc.cfg.max_fps = next;
                self.settings.max_fps = if next == 0 { 260 } else { next };
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
                self.settings.save(&Self::options_path());
                self.apply_settings();
                self.freedom_pc.show_toast(
                    if next == 0 { "Max FPS: Unlimited".to_owned() } else { format!("Max FPS: {next}") },
                    SKY,
                );
            }
            HitAct::TpaSend(target, here) => {
                if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    session::send_quick_cmd(if here { "tpahere" } else { "tpa" }, Some(&target));
                } else if self.freedom_pc.session.mode == SessionMode::FreedomSmp {
                    let host = self.freedom_pc.cfg.security_udp_host.clone();
                    let port = self.freedom_pc.cfg.security_udp_port;
                    let tx = self.freedom_pc.bg_tx.clone();
                    let user = username.clone();
                    let mode = if here { "tpahere" } else { "tpa" };
                    self.freedom_pc.show_toast(format!("TPA request -> {target}"), SKY);
                    let _ = std::thread::Builder::new()
                        .name("freedom-pc-tpa".into())
                        .spawn(move || {
                            let res = net_api::tpa_send(&host, port, &user, &target, mode);
                            let _ = tx.send(BgUpdate::ApiAction(res));
                        });
                } else if self.remote.is_some() {
                    self.send_unattended_command(&format!("{} {target}", if here { "tpahere" } else { "tpa" }));
                }
            }
            HitAct::TpaRespond(id, action) => {
                if self.freedom_pc.session.mode == SessionMode::BridgePlugin {
                    session::send_quick_cmd("tpaccept", Some(&id));
                } else {
                    let host = self.freedom_pc.cfg.security_udp_host.clone();
                    let port = self.freedom_pc.cfg.security_udp_port;
                    let tx = self.freedom_pc.bg_tx.clone();
                    let user = username.clone();
                    let id_req = id.clone();
                    let _ = std::thread::Builder::new()
                        .name("freedom-pc-tpa-resp".into())
                        .spawn(move || {
                            let res = net_api::tpa_respond(&host, port, &user, &id_req, &action);
                            let _ = tx.send(BgUpdate::ApiAction(res));
                        });
                }
                self.freedom_pc.tpa_inbox.retain(|t| t.id != id);
            }
            HitAct::PayTo(target) => {
                self.freedom_pc.pay_target = target;
                self.freedom_pc.tab = HubTab::Pay;
                self.freedom_pc.scroll = 0.0;
            }
            HitAct::ToggleCornerMap => {
                self.freedom_pc.cfg.show_corner_minimap = !self.freedom_pc.cfg.show_corner_minimap;
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::ToggleXyzHud => {
                self.freedom_pc.cfg.show_xyz_hud = !self.freedom_pc.cfg.show_xyz_hud;
                freedom_bridge::set_show_coordinates(self.freedom_pc.cfg.show_xyz_hud);
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::ToggleFpsPill => {
                self.freedom_pc.cfg.show_fps_pill = !self.freedom_pc.cfg.show_fps_pill;
                freedom_bridge::queue_fps_overlay(self.freedom_pc.cfg.show_fps_pill);
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::TogglePerfProfiler => {
                self.freedom_pc.cfg.show_perf_profiler = !self.freedom_pc.cfg.show_perf_profiler;
                horizon_client::perf_telemetry::set_overlay_enabled(self.freedom_pc.cfg.show_perf_profiler);
                self.freedom_pc.cfg.save(&self.freedom_pc.home);
            }
            HitAct::SendLogsAndFps => {
                let home = self.freedom_pc.home.clone();
                let host = self.freedom_pc.cfg.security_udp_host.clone();
                let port = self.freedom_pc.cfg.security_udp_port;
                let user = self.options.player_name();
                let gpu = self.freedom_pc.active_gpu_name.clone();
                let shader = self.freedom_pc.cfg.shader_pack.clone();
                let perf_json = horizon_client::perf_telemetry::latest_snapshot_json();
                self.freedom_pc.show_toast("Sending FPS & logs...", SKY);
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-diag".into())
                    .spawn(move || {
                        let _ = net_api::send_manual_diagnostics(&home, &host, port, &user, &gpu, &shader, &perf_json);
                    });
            }
            HitAct::SetFeedbackCat(i) => {
                self.freedom_pc.feedback_cat = i.min(4);
            }
            HitAct::SendFeedback => {
                let comment = self.freedom_pc.feedback_comment.trim().to_owned();
                if comment.is_empty() {
                    self.freedom_pc.show_toast("Please enter a short comment first.", CORAL);
                    return;
                }
                let cats = ["FPS / Lag", "Crash", "Voice", "Graphics", "Other"];
                let cat = cats.get(self.freedom_pc.feedback_cat as usize).copied().unwrap_or("Other").to_owned();
                let home = self.freedom_pc.home.clone();
                let host = self.freedom_pc.cfg.security_udp_host.clone();
                let port = self.freedom_pc.cfg.security_udp_port;
                let user = self.options.player_name();
                let gpu = self.freedom_pc.active_gpu_name.clone();
                let backend = self
                    .renderer
                    .as_ref()
                    .map_or_else(|| "auto".to_owned(), |r| format!("{:?}", r.info.backend));
                let shader = self.freedom_pc.cfg.shader_pack.clone();
                let rd = self.settings.render_distance;
                let scale = self.settings.horizon.resolution_scale;
                let pm = self.freedom_pc.cfg.present_mode.clone();
                let perf_json = horizon_client::perf_telemetry::latest_snapshot_json();
                self.freedom_pc.feedback_comment.clear();
                self.freedom_pc.focus = InputBox::None;
                self.freedom_pc.show_toast("Sending problem report...", EMERALD);
                let _ = std::thread::Builder::new()
                    .name("freedom-pc-feedback".into())
                    .spawn(move || {
                        let _ = net_api::send_user_feedback(
                            &home, &host, port, &user, &gpu, &backend, &shader,
                            rd, scale, &pm, &cat, &comment, &perf_json,
                        );
                    });
            }
        }
    }

    fn sync_voice_settings(&mut self) {
        self.freedom_pc.voice.apply_settings(
            self.freedom_pc.cfg.voice_muted,
            self.freedom_pc.cfg.voice_open_mic,
            self.freedom_pc.cfg.voice_mic_gain,
            self.freedom_pc.cfg.voice_noise_gate,
            self.freedom_pc.cfg.voice_noise_cancel,
            self.freedom_pc.cfg.voice_speaker_vol,
            self.freedom_pc.cfg.voice_range_mode,
        );
        self.freedom_pc
            .voice
            .set_nr_mode(voice::VoiceNrMode::from_u8(self.freedom_pc.cfg.voice_nr_mode));
        self.freedom_pc.cfg.save(&self.freedom_pc.home);
    }

    /// Draws the sleek always-on HUD pills (`XYZ`, facing, FPS, voice status, corner minimap)
    /// plus `Freedom Hub` / Fullscreen Map / Lock modal when open.
    pub(super) fn draw_freedom_pc_overlay(&mut self, batch: &mut HudBatch) {
        if self.title.is_some() || self.player.is_none() {
            return;
        }
        let has_active_toast = if let Some((_, _, until)) = &self.freedom_pc.toast {
            if Instant::now() < *until {
                true
            } else {
                self.freedom_pc.toast = None;
                false
            }
        } else {
            false
        };
        let draw_top_left = !self.ui.hide_gui && self.freedom_pc.cfg.show_xyz_hud && !self.debug;
        let draw_corner_map = !self.ui.hide_gui
            && self.freedom_pc.cfg.show_corner_minimap
            && !self.freedom_pc.map_open
            && !self.freedom_pc.hub_open;
        let draw_hub_btn = !self.ui.hide_gui
            && self.freedom_pc.cfg.show_floating_hub_btn
            && !self.freedom_pc.map_open
            && !self.freedom_pc.hub_open
            && !self.debug;
        let draw_any = draw_top_left
            || draw_corner_map
            || draw_hub_btn
            || self.freedom_pc.map_open
            || self.freedom_pc.hub_open
            || self.freedom_pc.lock.is_some()
            || self.freedom_pc.qty_card.is_some()
            || has_active_toast;
        if !draw_any {
            self.freedom_pc.hits.clear();
            return;
        }

        let cursor = self.cursor;
        let atlas = &self.gui.atlas;
        let fps = self.fps;
        let yaw = self.yaw;
        let pos = self.player.as_ref().map(|p| [p.position.x, p.position.y, p.position.z]).unwrap_or([0.0; 3]);
        let scale = batch.scale;
        let scale_bits = scale.to_bits();
        let density = (batch.width * scale / 1040.0)
            .min(batch.height * scale / 700.0)
            .clamp(1.0, 4.0);
        self.freedom_pc.last_hit_transform = (scale, density);
        let mut ui = Ui::new(atlas, batch, cursor);
        self.freedom_pc.hits.clear();

        // Top-left sleek XYZ + Facing + FPS/frame-time pill + Voice indicator (when F1 HUD visible)
        let now = Instant::now();
        if draw_top_left && self.freedom_pc.cfg.show_fps_pill {
            if let Some(prev) = self.freedom_pc.last_draw_at {
                let dt_ms = (now - prev).as_secs_f32() * 1000.0;
                if dt_ms < 500.0 {
                    self.freedom_pc.frame_ms_peak = self.freedom_pc.frame_ms_peak.max(dt_ms);
                }
            }
            self.freedom_pc.last_draw_at = Some(now);
            if now.duration_since(self.freedom_pc.frame_ms_reset_at) >= Duration::from_secs(1) {
                self.freedom_pc.frame_ms_shown = self.freedom_pc.frame_ms_peak;
                self.freedom_pc.frame_ms_peak = 0.0;
                self.freedom_pc.frame_ms_reset_at = now;
            }
        }
        if self.freedom_pc.hub_open {
            self.freedom_pc.view_bobbing_mirror = self.settings.view_bobbing;
        }

        if draw_top_left {
            let facing = WorldMapState::facing_cardinal(yaw);
            let peak_ms = self.freedom_pc.frame_ms_shown;
            let show_fps = self.freedom_pc.cfg.show_fps_pill;
            let key = (
                pos[0].floor() as i32,
                pos[1].floor() as i32,
                pos[2].floor() as i32,
                facing,
                fps.round() as i32,
                peak_ms.round() as i32,
                show_fps,
            );
            let force_rebuild = scale_bits != self.freedom_pc.hud_pill_scale_bits
                || show_fps != self.freedom_pc.hud_pill_key.6
                || self.freedom_pc.hud_pill_updated_at.is_none();
            let throttled_ok = self
                .freedom_pc
                .hud_pill_updated_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(250));
            if force_rebuild || (key != self.freedom_pc.hud_pill_key && throttled_ok) {
                self.freedom_pc.hud_pill_text = if show_fps {
                    if peak_ms > 0.5 {
                        format!(
                            "XYZ {} {} {} ({facing}) • {} FPS • {}ms",
                            key.0, key.1, key.2, key.4, key.5
                        )
                    } else {
                        format!("XYZ {} {} {} ({facing}) • {} FPS", key.0, key.1, key.2, key.4)
                    }
                } else {
                    format!("XYZ {} {} {} ({facing})", key.0, key.1, key.2)
                };
                self.freedom_pc.hud_pill_rim = if !show_fps || peak_ms <= 0.5 {
                    BORDER
                } else if peak_ms <= 18.0 {
                    EMERALD
                } else if peak_ms <= 33.0 {
                    ACCENT
                } else {
                    CORAL
                };
                self.freedom_pc.hud_pill_width =
                    ui.measure(Face::Mono, 10.5, &self.freedom_pc.hud_pill_text) + 18.0;
                self.freedom_pc.hud_pill_key = key;
                self.freedom_pc.hud_pill_scale_bits = scale_bits;
                self.freedom_pc.hud_pill_updated_at = Some(now);
            }
            let pw = self.freedom_pc.hud_pill_width;
            ui.rounded(8.0, 8.0, pw, 22.0, 6.0, color::hex(0x0E131D, 210));
            ui.border(8.0, 8.0, pw, 22.0, 6.0, self.freedom_pc.hud_pill_rim);
            ui.text(Face::Mono, 10.5, 17.0, 12.0, TEXT, &self.freedom_pc.hud_pill_text);

            let (connected, speaking, muted, open_mic) = self.freedom_pc.voice.hud_flags();
            let v_col = if muted { CORAL } else if speaking { EMERALD } else if connected { SKY } else { TEXT_SEC };
            let v_lbl = if muted { "MUTED (M)" } else if speaking { "SPEAKING" } else if open_mic { "OPEN MIC" } else { "PTT (V)" };
            if v_lbl != self.freedom_pc.hud_voice_lbl
                || scale_bits != self.freedom_pc.hud_voice_scale_bits
            {
                self.freedom_pc.hud_voice_lbl = v_lbl;
                self.freedom_pc.hud_voice_scale_bits = scale_bits;
                self.freedom_pc.hud_voice_width = ui.measure(Face::Mono, 9.5, v_lbl) + 22.0;
            }
            let vw = self.freedom_pc.hud_voice_width;
            ui.rounded(8.0, 34.0, vw, 19.0, 5.0, color::hex(0x0E131D, 200));
            ui.rounded(14.0, 40.5, 6.0, 6.0, 3.0, v_col);
            ui.text(Face::Mono, 9.5, 24.0, 37.5, TEXT_SEC, v_lbl);

            if self.freedom_pc.cfg.show_perf_profiler {
                if self
                    .freedom_pc
                    .hud_perf_updated_at
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(250))
                {
                    let p_line = horizon_client::perf_telemetry::overlay_summary();
                    if p_line.is_empty() {
                        self.freedom_pc.hud_perf_text.clear();
                        self.freedom_pc.hud_perf_width = 0.0;
                    } else {
                        let mw = (ui.measure(Face::Mono, 9.0, &p_line) + 16.0).min(ui.w - 16.0);
                        self.freedom_pc.hud_perf_text =
                            ui.fit_text(Face::Mono, 9.0, &p_line, mw - 12.0);
                        self.freedom_pc.hud_perf_width = mw;
                    }
                    self.freedom_pc.hud_perf_updated_at = Some(now);
                }
                if !self.freedom_pc.hud_perf_text.is_empty() {
                    let mw = self.freedom_pc.hud_perf_width.min(ui.w - 16.0);
                    ui.rounded(8.0, 57.0, mw, 18.0, 5.0, color::hex(0x05080F, 215));
                    ui.border(8.0, 57.0, mw, 18.0, 5.0, color::hex(0x38BDF8, 120));
                    ui.text(Face::Mono, 9.0, 14.0, 61.0, SKY, &self.freedom_pc.hud_perf_text);
                }
            }
        }

        // Crisp corner minimap + floating `F · Hub` button (Android floating orb counterpart)
        let mut right_y = 10.0f32;
        if draw_corner_map {
            let ms = 96.0f32;
            let mx = ui.w - ms - 10.0;
            let my = right_y;
            self.freedom_pc.map.draw_map_surface(&mut ui, [mx, my, ms, ms], 4, false);
            ui.border(mx, my, ms, ms, 8.0, BORDER);
            ui.rounded(mx + ms * 0.5 - 2.5, my + ms * 0.5 - 2.5, 5.0, 5.0, 2.5, ACCENT);
            right_y += ms + 8.0;
        }
        if draw_hub_btn {
            let bw = 96.0f32;
            let bh = 28.0f32;
            let bx = ui.w - bw - 10.0;
            let by = right_y;
            let hovered = hit_rect(ui.cursor, [bx, by, bw, bh]);
            ui.rounded(bx, by, bw, bh, 14.0, if hovered { color::hex(0x162033, 240) } else { color::hex(0x0B1120, 200) });
            ui.border(bx, by, bw, bh, 14.0, if hovered { ACCENT } else { color::hex(0xF59E0B, 115) });
            ui.rounded(bx + 4.0, by + 4.0, 20.0, 20.0, 10.0, ACCENT);
            ui.text_centered(Face::SemiBold, 11.5, bx + 14.0, by + 6.5, ON_ACCENT, "F");
            ui.text(Face::SemiBold, 10.5, bx + 29.0, by + 7.0, TEXT, "Hub");
            ui.text(Face::Mono, 8.5, bx + 54.0, by + 8.5, TEXT_SEC, "R-Shf");
            self.freedom_pc.hits.push(([bx, by, bw, bh], HitAct::OpenHub));
        }

        // Fullscreen 2D/2.5D Map (`N`)
        if self.freedom_pc.map_open {
            draw_fullscreen_map(&mut ui, &mut self.freedom_pc, pos);
        }

        // Freedom Hub (`Right Shift` / `F8`)
        if self.freedom_pc.hub_open {
            let res_root = self.options.resources.clone();
            hub::draw_freedom_hub(&mut ui, &mut self.freedom_pc, &res_root);
            // Always-visible close pill so the Hub can be closed with the same F·Hub click.
            let bw = 96.0f32;
            let bh = 28.0f32;
            let bx = ui.w - bw - 10.0;
            let by = 10.0;
            let hovered = hit_rect(ui.cursor, [bx, by, bw, bh]);
            ui.rounded(bx, by, bw, bh, 14.0, if hovered { color::hex(0x162033, 240) } else { color::hex(0x0B1120, 220) });
            ui.border(bx, by, bw, bh, 14.0, if hovered { ACCENT } else { color::hex(0xF59E0B, 140) });
            ui.text_centered(Face::SemiBold, 10.5, bx + bw * 0.5, by + 7.0, TEXT, "Close Hub");
            self.freedom_pc.hits.push(([bx, by, bw, bh], HitAct::CloseOverlay));
        }

        // Lock Modal (`🔒`)
        if let Some(lock) = self.freedom_pc.lock.clone() {
            draw_lock_modal(&mut ui, &mut self.freedom_pc, &lock);
        }

        // Quantity Sheet Popup
        if let Some((card, qty)) = self.freedom_pc.qty_card.clone() {
            draw_qty_popup(&mut ui, &mut self.freedom_pc, &card, qty);
        }

        // Toast
        if let Some((msg, col, until)) = &self.freedom_pc.toast {
            if Instant::now() < *until {
                let tw = (ui.measure(Face::Medium, 11.0, msg) + 28.0).min(ui.w - 32.0);
                let tx = (ui.w - tw) * 0.5;
                ui.rounded(tx, ui.h - 48.0, tw, 28.0, 14.0, color::hex(0x0B1120, 240));
                ui.border(tx, ui.h - 48.0, tw, 28.0, 14.0, *col);
                let fit = ui.fit_text(Face::Medium, 11.0, msg, tw - 16.0);
                ui.text_centered(Face::Medium, 11.0, ui.w * 0.5, ui.h - 40.5, TEXT, &fit);
            } else {
                self.freedom_pc.toast = None;
            }
        }
        ui.finish();
    }
}

fn active_input_mut(st: &mut FreedomPcState) -> Option<&mut String> {
    match st.focus {
        InputBox::None => None,
        InputBox::ShopSearch => Some(&mut st.shop_search),
        InputBox::PayTarget => Some(&mut st.pay_target),
        InputBox::PayAmount => Some(&mut st.pay_amount),
        InputBox::TradeBuyer => Some(&mut st.trade_buyer),
        InputBox::TradePrice => Some(&mut st.trade_price),
        InputBox::TeamInput => Some(&mut st.team_input),
        InputBox::WpName => Some(&mut st.wp_name),
        InputBox::CmdArg => Some(&mut st.cmd_arg),
        InputBox::AdminShopName => Some(&mut st.admin_shop_name),
        InputBox::AdminShopCat => Some(&mut st.admin_shop_cat),
        InputBox::AdminShopBuy => Some(&mut st.admin_shop_buy),
        InputBox::AdminShopSell => Some(&mut st.admin_shop_sell),
        InputBox::FeedbackComment => Some(&mut st.feedback_comment),
    }
}

fn hit_rect((cx, cy): (f32, f32), [x, y, w, h]: [f32; 4]) -> bool {
    cx >= x && cx < x + w && cy >= y && cy < y + h
}

fn draw_btn(ui: &mut Ui, st: &mut FreedomPcState, r: [f32; 4], label: &str, fill: u32, ink: u32, act: HitAct) {
    ui.rounded(r[0], r[1], r[2], r[3], 6.0, fill);
    let fit = ui.fit_text(Face::Medium, 10.5, label, r[2] - 8.0);
    let tw = ui.measure(Face::Medium, 10.5, &fit);
    ui.text(Face::Medium, 10.5, r[0] + (r[2] - tw) * 0.5, r[1] + (r[3] - 14.0) * 0.5, ink, &fit);
    st.push_hit(r, act);
}

fn draw_input(ui: &mut Ui, st: &mut FreedomPcState, r: [f32; 4], val: &str, placeholder: &str, box_id: InputBox) {
    let active = st.focus == box_id;
    ui.rounded(r[0], r[1], r[2], r[3], 6.0, BG_INPUT);
    ui.border(r[0], r[1], r[2], r[3], 6.0, if active { ACCENT } else { BORDER });
    let shown = if val.is_empty() && !active {
        placeholder.to_owned()
    } else if active {
        format!("{val}|")
    } else {
        val.to_owned()
    };
    let fit = ui.fit_text(Face::Regular, 10.5, &shown, r[2] - 12.0);
    ui.text(
        Face::Regular,
        10.5,
        r[0] + 7.0,
        r[1] + (r[3] - 14.0) * 0.5,
        if val.is_empty() && !active { TEXT_SEC } else { TEXT },
        &fit,
    );
    st.push_hit(r, HitAct::Focus(box_id));
}

#[cfg(any())]
mod legacy_hub {
use super::*;
fn draw_freedom_hub(ui: &mut Ui, st: &mut FreedomPcState) {
    ui.fill(0.0, 0.0, ui.w, ui.h, BG_BACKDROP);
    let sw = (ui.w - 48.0).clamp(520.0, 860.0);
    let sh = (ui.h - 48.0).clamp(340.0, 540.0);
    let sx = (ui.w - sw) * 0.5;
    let sy = (ui.h - sh) * 0.5;
    ui.rounded(sx, sy, sw, sh, 14.0, BG_SHEET);
    ui.border(sx, sy, sw, sh, 14.0, BORDER);

    // Header
    ui.text(Face::SemiBold, 14.5, sx + 18.0, sy + 12.0, TEXT, "FREEDOM HUB");
    ui.text(Face::Mono, 10.0, sx + 132.0, sy + 15.0, EMERALD, st.session.mode_label());
    let bal_str = if st.session.mode == SessionMode::BridgePlugin {
        format!("{}{:.0}", st.session.economy_symbol, st.session.balance)
    } else {
        format!("{}c", st.native_balance)
    };
    ui.rounded(sx + sw - 180.0, sy + 10.0, 96.0, 24.0, 12.0, BG_CARD);
    ui.text_centered(Face::Mono, 10.5, sx + sw - 132.0, sy + 15.0, ACCENT, &bal_str);
    draw_btn(ui, st, [sx + sw - 74.0, sy + 10.0, 60.0, 24.0], "Close", BG_BTN, TEXT, HitAct::CloseOverlay);

    // Tab bar
    let mut tabs = vec![
        HubTab::Shop, HubTab::Trade, HubTab::Pay, HubTab::Teams,
        HubTab::Shaders, HubTab::Skins, HubTab::Voice, HubTab::Commands,
    ];
    if st.session.has_admin_access() {
        tabs.push(HubTab::Admin);
    }
    let mut tx = sx + 14.0;
    let ty = sy + 42.0;
    for t in tabs {
        let locked = t.feature_key().is_some_and(|fk| !st.session.is_feature_unlocked(fk));
        let lbl = if locked { format!("🔒 {}", t.label()) } else { t.label().to_owned() };
        let tw = (ui.measure(Face::Medium, 9.5, &lbl) + 16.0).max(46.0);
        let active = st.tab == t;
        draw_btn(
            ui,
            st,
            [tx, ty, tw, 26.0],
            &lbl,
            if active { ACCENT } else { BG_CARD },
            if active { ON_ACCENT } else if locked { TEXT_SEC } else { TEXT },
            HitAct::Tab(t),
        );
        tx += tw + 4.0;
    }

    let cx = sx + 16.0;
    let cy = ty + 38.0;
    let cw = sw - 32.0;
    let ch = sh - 92.0;

    match st.tab {
        HubTab::Shop => {
            let search = st.shop_search.clone();
            draw_input(ui, st, [cx, cy, cw - 122.0, 26.0], &search, "Search items...", InputBox::ShopSearch);
            draw_btn(ui, st, [cx + cw - 112.0, cy, 112.0, 26.0], "Sell Hand", EMERALD, ON_ACCENT, HitAct::SellHand);

            let mut catx = cx;
            for (i, cat) in SHOP_CATEGORIES.iter().enumerate() {
                let w = (ui.measure(Face::Medium, 9.5, cat) + 16.0).max(46.0);
                if catx + w > cx + cw {
                    break;
                }
                let sel = st.shop_cat_idx == i;
                draw_btn(ui, st, [catx, cy + 32.0, w, 22.0], cat, if sel { SKY } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT_SEC }, HitAct::ShopCat(i));
                catx += w + 5.0;
            }

            let cards = st.current_shop_cards();
            if cards.is_empty() {
                ui.text_centered(Face::Regular, 11.5, cx + cw * 0.5, cy + 120.0, TEXT_SEC, "No shop items loaded yet (connecting to server economy...)");
            } else {
                let cols = 4usize;
                let card_w = (cw - 30.0) / cols as f32;
                let mut gy = cy + 62.0;
                for row in cards.chunks(cols) {
                    if gy + 58.0 > cy + ch {
                        break;
                    }
                    for (i, card) in row.iter().enumerate() {
                        let rx = cx + i as f32 * (card_w + 10.0);
                        ui.rounded(rx, gy, card_w, 54.0, 8.0, BG_CARD);
                        ui.border(rx, gy, card_w, 54.0, 8.0, BORDER);
                        let nm = ui.fit_text(Face::Medium, 10.5, &card.name, card_w - 14.0);
                        ui.text(Face::Medium, 10.5, rx + 8.0, gy + 8.0, TEXT, &nm);
                        let pr = format!("Buy {:.0} | Sell {:.0}", card.unit_buy, card.unit_sell);
                        ui.text(Face::Mono, 9.0, rx + 8.0, gy + 28.0, ACCENT, &pr);
                        st.push_hit([rx, gy, card_w, 54.0], HitAct::OpenQty(card.clone()));
                    }
                    gy += 62.0;
                }
            }
        }
        HubTab::Trade => {
            let buyer = st.trade_buyer.clone();
            let price = st.trade_price.clone();
            draw_input(ui, st, [cx, cy, 180.0, 26.0], &buyer, "Buyer username", InputBox::TradeBuyer);
            draw_input(ui, st, [cx + 190.0, cy, 120.0, 26.0], &price, "Price", InputBox::TradePrice);
            draw_btn(ui, st, [cx + 320.0, cy, 110.0, 26.0], "Send Trade", ACCENT, ON_ACCENT, HitAct::SendTrade);
            let inv_raw = freedom_bridge::inventory_json();
            let inv_arr = serde_json::from_str::<Value>(&inv_raw).ok();
            let mut iy = cy + 38.0;
            if let Some(Value::Array(items)) = inv_arr {
                let mut col = 0usize;
                for it in items.iter().take(16) {
                    let key = it.get("key").and_then(Value::as_str).unwrap_or("");
                    let name = it.get("name").and_then(Value::as_str).unwrap_or(key);
                    let cnt = it.get("count").and_then(Value::as_u64).unwrap_or(0);
                    if key.is_empty() || cnt == 0 {
                        continue;
                    }
                    let bw = (cw - 30.0) / 4.0;
                    let bx = cx + col as f32 * (bw + 10.0);
                    let sel = st.trade_selected_key == key;
                    draw_btn(ui, st, [bx, iy, bw, 28.0], &format!("{name} x{cnt}"), if sel { BG_CARD_SEL } else { BG_CARD }, if sel { ACCENT } else { TEXT }, HitAct::SelectTradeItem(key.to_owned()));
                    col += 1;
                    if col >= 4 {
                        col = 0;
                        iy += 34.0;
                    }
                }
            }
            for tr in st.session.incoming_trades.clone().iter().take(4) {
                iy += 36.0;
                if iy + 30.0 > cy + ch {
                    break;
                }
                ui.rounded(cx, iy, cw, 28.0, 6.0, BG_CARD);
                ui.text(Face::Regular, 10.0, cx + 10.0, iy + 7.0, TEXT, &format!("From {} • {:.0}", tr.seller, tr.price));
                draw_btn(ui, st, [cx + cw - 134.0, iy + 3.0, 60.0, 22.0], "Accept", EMERALD, ON_ACCENT, HitAct::TradeResp(tr.id.clone(), "accept".to_owned()));
                draw_btn(ui, st, [cx + cw - 68.0, iy + 3.0, 60.0, 22.0], "Deny", CORAL, TEXT, HitAct::TradeResp(tr.id.clone(), "deny".to_owned()));
            }
        }
        HubTab::Pay => {
            let to = st.pay_target.clone();
            let amt = st.pay_amount.clone();
            draw_input(ui, st, [cx, cy, 220.0, 28.0], &to, "Recipient username", InputBox::PayTarget);
            draw_input(ui, st, [cx + 230.0, cy, 140.0, 28.0], &amt, "Amount", InputBox::PayAmount);
            draw_btn(ui, st, [cx + 380.0, cy, 110.0, 28.0], "Send Pay", EMERALD, ON_ACCENT, HitAct::SendPay);
        }
        HubTab::Teams => {
            let t = st.team_input.clone();
            draw_input(ui, st, [cx, cy, 220.0, 28.0], &t, "Team name", InputBox::TeamInput);
            draw_btn(ui, st, [cx + 230.0, cy, 100.0, 28.0], "Create / Join", ACCENT, ON_ACCENT, HitAct::TeamJoin);
            draw_btn(ui, st, [cx + 340.0, cy, 90.0, 28.0], "Leave Team", CORAL, TEXT, HitAct::TeamLeave);
            ui.text(Face::Medium, 11.0, cx, cy + 44.0, TEXT_SEC, &format!("Current Team: {}", if st.cfg.voice_team_name.is_empty() { "None" } else { &st.cfg.voice_team_name }));
        }
        HubTab::Shaders => {
            let active_pack = st.cfg.shader_pack.clone();
            let is_off = active_pack.is_empty();
            let is_golden = active_pack == "golden_hour.hshader";
            let bw2 = ((cw - 116.0) / 2.0).min(190.0);
            draw_btn(
                ui, st, [cx, cy, bw2, 28.0], "OFF (Vanilla)",
                if is_off { EMERALD } else { BG_CARD },
                if is_off { ON_ACCENT } else { TEXT },
                HitAct::SetShaderPack(String::new()),
            );
            draw_btn(
                ui, st, [cx + bw2 + 8.0, cy, bw2, 28.0], "Golden Hour (Horizon)",
                if is_golden { ACCENT } else { BG_CARD },
                if is_golden { ON_ACCENT } else { TEXT },
                HitAct::SetShaderPack("golden_hour.hshader".to_owned()),
            );
            draw_btn(ui, st, [cx + (bw2 + 8.0) * 2.0, cy, 92.0, 28.0], "Refresh", BG_BTN, TEXT, HitAct::RefreshShaders);
            ui.text(Face::Mono, 9.0, cx, cy + 38.0, TEXT_SEC, "OFF is the default for low-end GPUs/iGPUs. Real Horizon packs + Modrinth/Iris .zip packs are listed below.");
            ui.text(Face::Medium, 9.5, cx, cy + 66.0, TEXT_SEC, "Frame Pacing:");
            for (i, (id, lbl)) in [("fifo", "Smooth (VSync)"), ("mailbox", "Low-Latency"), ("immediate", "Max FPS")].into_iter().enumerate() {
                let sel = st.cfg.present_mode == id;
                draw_btn(ui, st, [cx + 82.0 + i as f32 * 136.0, cy + 62.0, 128.0, 24.0], lbl, if sel { EMERALD } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT_SEC }, HitAct::SetPresentMode(id.to_owned()));
            }
            let tw = ((cw - 16.0) / 3.0).min(184.0);
            draw_btn(ui, st, [cx + (tw + 8.0) * 2.0, cy + 94.0, tw, 26.0],
                if st.view_bobbing_mirror { "Walk Shake: ON" } else { "Walk Shake: OFF" },
                if st.view_bobbing_mirror { ACCENT } else { EMERALD }, ON_ACCENT, HitAct::ToggleViewBobbing);
            ui.text(Face::SemiBold, 10.5, cx, cy + 132.0, TEXT, &format!("Installed Packs ({})", st.shader_packs.len()));
            let packs = st.shader_packs.clone();
            let mut py = cy + 152.0;
            let card_w = (cw - 10.0) * 0.5;
            if packs.is_empty() {
                ui.text(Face::Regular, 10.0, cx, py, TEXT_SEC, "Import .hshader or Java .zip packs in the PC launcher's Shaders page.");
            } else {
                for row in packs.chunks(2) {
                    if py + 34.0 > cy + ch {
                        break;
                    }
                    for (c, entry) in row.iter().enumerate() {
                        let px = cx + c as f32 * (card_w + 10.0);
                        let sel = active_pack == entry.file;
                        let tag = if entry.kind == ShaderKind::Classic { "[JAVA]" } else { "[WGSL]" };
                        let lbl = ui.fit_text(Face::Medium, 10.0, &format!("{tag} {}", entry.title), card_w - 16.0);
                        draw_btn(ui, st, [px, py, card_w, 30.0], &lbl, if sel { ACCENT } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT }, HitAct::SetShaderPack(entry.file.clone()));
                    }
                    py += 36.0;
                }
            }
        }
        HubTab::Skins => {
            let model_lbl = if st.cfg.skin_model == "slim" { "Model: Slim" } else { "Model: Classic" };
            draw_btn(ui, st, [cx, cy, 130.0, 26.0], model_lbl, BG_BTN, TEXT, HitAct::ToggleSkinModel);
            if st.cached_skins.is_empty() {
                st.cached_skins = skins::list_skins(&st.home, "All");
            }
            let list = st.cached_skins.clone();
            let cols = 6usize;
            let bw = (cw - (cols - 1) as f32 * 8.0) / cols as f32;
            let mut ky = cy + 36.0;
            for row in list.chunks(cols) {
                if ky + 66.0 > cy + ch {
                    break;
                }
                for (i, sk) in row.iter().enumerate() {
                    let rx = cx + i as f32 * (bw + 8.0);
                    let sel = st.cfg.skin_id == sk.id;
                    ui.rounded(rx, ky, bw, 62.0, 7.0, if sel { BG_CARD_SEL } else { BG_CARD });
                    ui.border(rx, ky, bw, 62.0, 7.0, if sel { ACCENT } else { BORDER });
                    if let Some(head) = st.faces.get(&st.home, &sk.id) {
                        skins::draw_head(ui, rx + (bw - 28.0) * 0.5, ky + 8.0, 28.0, &head);
                    }
                    let nm = ui.fit_text(Face::Medium, 9.0, &sk.label, bw - 8.0);
                    ui.text_centered(Face::Medium, 9.0, rx + bw * 0.5, ky + 41.0, TEXT, &nm);
                    st.hits.push(([rx, ky, bw, 62.0], HitAct::SelectSkin(sk.id.clone())));
                }
                ky += 70.0;
            }
        }
        HubTab::Voice => {
            let vs = st.voice.snapshot();
            ui.text(Face::Mono, 11.0, cx, cy, if vs.connected { EMERALD } else { TEXT_SEC }, &vs.status_text);
            draw_btn(ui, st, [cx, cy + 26.0, 120.0, 28.0], if vs.muted { "Unmute (M)" } else { "Mute (M)" }, if vs.muted { CORAL } else { BG_BTN }, TEXT, HitAct::ToggleMute);
            draw_btn(ui, st, [cx + 130.0, cy + 26.0, 150.0, 28.0], if vs.open_mic { "Open-Mic ON" } else { "Push-to-Talk (V)" }, if vs.open_mic { EMERALD } else { BG_BTN }, if vs.open_mic { ON_ACCENT } else { TEXT }, HitAct::ToggleOpenMic);
            draw_btn(ui, st, [cx + 290.0, cy + 26.0, 140.0, 28.0], "Switch Mic Device", BG_BTN, TEXT, HitAct::CycleMic);
            if vs.is_admin {
                draw_btn(
                    ui,
                    st,
                    [cx + 440.0, cy + 26.0, 126.0, 28.0],
                    if vs.megaphone { "Megaphone: ON" } else { "Megaphone: OFF" },
                    if vs.megaphone { ACCENT } else { BG_BTN },
                    if vs.megaphone { ON_ACCENT } else { TEXT },
                    HitAct::ToggleMegaphone,
                );
            }
            for (i, lbl) in [(0, "Proximity 3D"), (1, "Team Only"), (2, "Hybrid")] {
                let sel = st.cfg.voice_team_mode == i;
                draw_btn(ui, st, [cx + i as f32 * 124.0, cy + 64.0, 116.0, 26.0], lbl, if sel { SKY } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT }, HitAct::SetVoiceMode(i));
            }
            draw_btn(ui, st, [cx + 390.0, cy + 64.0, 176.0, 26.0], if st.cfg.voice_noise_cancel { "Noise Cancel: ON" } else { "Noise Cancel: OFF" }, if st.cfg.voice_noise_cancel { EMERALD } else { BG_CARD }, if st.cfg.voice_noise_cancel { ON_ACCENT } else { TEXT }, HitAct::ToggleNoiseCancel);
            for (row, (lbl, act_m, act_p)) in [
                (format!("Mic Gain: {:.0}%", st.cfg.voice_mic_gain * 100.0), HitAct::StepMicGain(-1), HitAct::StepMicGain(1)),
                (format!("Noise Gate: {:.1}%", st.cfg.voice_noise_gate * 100.0), HitAct::StepNoiseGate(-1), HitAct::StepNoiseGate(1)),
                (format!("Speaker Vol: {:.0}%", st.cfg.voice_speaker_vol * 100.0), HitAct::StepSpeakerVol(-1), HitAct::StepSpeakerVol(1)),
            ].into_iter().enumerate() {
                let ry = cy + 104.0 + row as f32 * 34.0;
                ui.text(Face::Medium, 11.0, cx, ry + 6.0, TEXT, &lbl);
                draw_btn(ui, st, [cx + 180.0, ry, 40.0, 24.0], "-", BG_BTN, TEXT, act_m);
                draw_btn(ui, st, [cx + 228.0, ry, 40.0, 24.0], "+", BG_BTN, TEXT, act_p);
            }
        }
        HubTab::Commands => {
            let arg = st.cmd_arg.clone();
            draw_input(ui, st, [cx, cy, 240.0, 28.0], &arg, "Optional player / warp name", InputBox::CmdArg);
            let cmds = ["tpa", "home", "sethome", "spawn", "back", "warp"];
            for (i, cmd) in cmds.iter().enumerate() {
                let bx = cx + (i % 3) as f32 * 150.0;
                let by = cy + 44.0 + (i / 3) as f32 * 40.0;
                draw_btn(ui, st, [bx, by, 140.0, 32.0], &format!("/{cmd}"), BG_CARD, TEXT, HitAct::QuickCmd((*cmd).to_owned()));
            }
        }
        HubTab::Admin => {
            draw_btn(ui, st, [cx, cy, 140.0, 28.0], "↻ Reload Plugin", EMERALD, ON_ACCENT, HitAct::AdminReload);
            let n = st.admin_shop_name.clone();
            let c = st.admin_shop_cat.clone();
            let b = st.admin_shop_buy.clone();
            let s = st.admin_shop_sell.clone();
            draw_input(ui, st, [cx, cy + 40.0, 180.0, 26.0], &n, "Item display name", InputBox::AdminShopName);
            draw_input(ui, st, [cx + 190.0, cy + 40.0, 110.0, 26.0], &c, "Category", InputBox::AdminShopCat);
            draw_input(ui, st, [cx + 310.0, cy + 40.0, 70.0, 26.0], &b, "Buy", InputBox::AdminShopBuy);
            draw_input(ui, st, [cx + 390.0, cy + 40.0, 70.0, 26.0], &s, "Sell", InputBox::AdminShopSell);
            draw_btn(ui, st, [cx + 470.0, cy + 40.0, 120.0, 26.0], "+ Add Held", SKY, ON_ACCENT, HitAct::AdminAddHand);
            let mut ty_row = cy + 80.0;
            for (i, feat) in session::ALL_FEATURES.iter().enumerate() {
                let on = st.session.is_feature_unlocked(feat);
                let bx = cx + (i % 4) as f32 * ((cw - 24.0) / 4.0 + 8.0);
                let bw = (cw - 24.0) / 4.0;
                draw_btn(ui, st, [bx, ty_row, bw, 24.0], &format!("{feat}: {}", if on { "ON" } else { "OFF" }), if on { EMERALD } else { BG_CARD }, if on { ON_ACCENT } else { TEXT_SEC }, HitAct::AdminToggle("feature", (*feat).to_owned(), !on));
                if i % 4 == 3 {
                    ty_row += 30.0;
                }
            }
        }
    }
}

}
fn draw_fullscreen_map(ui: &mut Ui, st: &mut FreedomPcState, pos: [f64; 3]) {
    ui.fill(0.0, 0.0, ui.w, ui.h, BG_BACKDROP);
    let mx = 24.0;
    let my = 24.0;
    let mw = ui.w - 250.0;
    let mh = ui.h - 48.0;
    st.map.draw_map_surface(ui, [mx, my, mw, mh], 2, st.map.iso_3d);
    ui.border(mx, my, mw, mh, 10.0, BORDER);
    ui.rounded(mx + mw * 0.5 - 3.0, my + mh * 0.5 - 3.0, 6.0, 6.0, 3.0, ACCENT);

    // Side Waypoints & Privacy panel
    let px = mx + mw + 14.0;
    let pw = 200.0;
    ui.rounded(px, my, pw, mh, 10.0, BG_SHEET);
    ui.border(px, my, pw, mh, 10.0, BORDER);
    ui.text(Face::SemiBold, 13.0, px + 12.0, my + 12.0, TEXT, "World Map (N)");
    ui.text(Face::Mono, 10.0, px + 12.0, my + 32.0, TEXT_SEC, &format!("{:.0}, {:.0}, {:.0}", pos[0], pos[1], pos[2]));
    draw_btn(ui, st, [px + 12.0, my + 54.0, 84.0, 26.0], if st.map.iso_3d { "2.5D Iso" } else { "2D Flat" }, SKY, ON_ACCENT, HitAct::ToggleMap3d);
    draw_btn(ui, st, [px + 102.0, my + 54.0, 40.0, 26.0], "-", BG_BTN, TEXT, HitAct::MapZoom(-0.25));
    draw_btn(ui, st, [px + 148.0, my + 54.0, 40.0, 26.0], "+", BG_BTN, TEXT, HitAct::MapZoom(0.25));
    let priv_lbl = if st.cfg.map_show_location { "My Location: ON" } else { "My Location: HIDDEN" };
    draw_btn(ui, st, [px + 12.0, my + 88.0, pw - 24.0, 26.0], priv_lbl, if st.cfg.map_show_location { EMERALD } else { CORAL }, ON_ACCENT, HitAct::ToggleMapPrivacy);

    let wp_n = st.wp_name.clone();
    draw_input(ui, st, [px + 12.0, my + 124.0, pw - 68.0, 26.0], &wp_n, "Waypoint...", InputBox::WpName);
    draw_btn(ui, st, [px + pw - 50.0, my + 124.0, 38.0, 26.0], "+", ACCENT, ON_ACCENT, HitAct::AddWaypoint);

    let mut wy = my + 160.0;
    for wp in st.map.waypoints.clone() {
        if wy + 34.0 > my + mh - 42.0 {
            break;
        }
        ui.rounded(px + 10.0, wy, pw - 20.0, 30.0, 6.0, BG_CARD);
        let wp_lbl = ui.fit_text(Face::Medium, 10.0, &wp.name, 96.0);
        ui.text(Face::Medium, 10.0, px + 18.0, wy + 8.0, TEXT, &wp_lbl);
        draw_btn(ui, st, [px + pw - 74.0, wy + 4.0, 34.0, 22.0], "TP", BG_BTN, SKY, HitAct::TpWaypoint(wp.x, wp.y, wp.z));
        draw_btn(ui, st, [px + pw - 36.0, wy + 4.0, 22.0, 22.0], "x", BG_BTN, CORAL, HitAct::DeleteWaypoint(wp.id));
        wy += 35.0;
    }
    draw_btn(ui, st, [px + 12.0, my + mh - 36.0, pw - 24.0, 26.0], "Close Map (Esc)", BG_BTN, TEXT, HitAct::CloseOverlay);
}

fn draw_lock_modal(ui: &mut Ui, st: &mut FreedomPcState, lock: &LockModal) {
    // Block clicks from falling through to Hub tabs/cards beneath this modal.
    st.hits.clear();
    ui.fill(0.0, 0.0, ui.w, ui.h, BG_BACKDROP);
    let mw = 420.0;
    let mh = 180.0;
    let mx = (ui.w - mw) * 0.5;
    let my = (ui.h - mh) * 0.5;
    ui.rounded(mx, my, mw, mh, 14.0, BG_SHEET);
    ui.border(mx, my, mw, mh, 14.0, BORDER);
    ui.text(Face::SemiBold, 15.0, mx + 20.0, my + 16.0, TEXT, &format!("🔒 {}", lock.feature));
    let body = if lock.owner_disabled {
        "The server owner turned off this feature in FreedomBridge config.yml."
    } else {
        "Install FreedomBridge-v1.0.0.jar on this Paper/Spigot/Purpur server (zero extra ports) to unlock Shop, Trade, Pay, Live Map & Admin."
    };
    let line = ui.fit_text(Face::Regular, 11.0, body, mw - 40.0);
    ui.text(Face::Regular, 11.0, mx + 20.0, my + 48.0, TEXT_SEC, &line);
    ui.text(Face::Regular, 10.0, mx + 20.0, my + 78.0, EMERALD, "Active now: Shaders, Mods, XYZ HUD, Personal Map, Skins & Voice");
    draw_btn(ui, st, [mx + mw - 100.0, my + mh - 42.0, 80.0, 28.0], "Close", BG_BTN, TEXT, HitAct::CloseLock);
    if !lock.owner_disabled {
        draw_btn(ui, st, [mx + mw - 252.0, my + mh - 42.0, 142.0, 28.0], "Copy Plugin Link", EMERALD, ON_ACCENT, HitAct::CopyPluginLink);
    }
}

fn draw_qty_popup(ui: &mut Ui, st: &mut FreedomPcState, card: &ShopCard, qty: u32) {
    // Block clicks from falling through to shop cards beneath this popup.
    st.hits.clear();
    ui.fill(0.0, 0.0, ui.w, ui.h, BG_BACKDROP);
    let mw = 360.0;
    let mh = 186.0;
    let mx = (ui.w - mw) * 0.5;
    let my = (ui.h - mh) * 0.5;
    ui.rounded(mx, my, mw, mh, 14.0, BG_SHEET);
    ui.border(mx, my, mw, mh, 14.0, ACCENT);
    ui.text(Face::SemiBold, 14.5, mx + 18.0, my + 14.0, TEXT, &card.name);
    ui.text(Face::Mono, 11.0, mx + 18.0, my + 38.0, ACCENT, &format!("Qty: {qty}x  •  Buy {:.0} | Sell {:.0}", card.unit_buy * f64::from(qty), card.unit_sell * f64::from(qty)));
    let mut qx = mx + 18.0;
    for (i, q) in [1u32, 16, 32, 64, card.max_stack.max(64)].into_iter().enumerate() {
        let lbl = if i == 4 { "Max".to_owned() } else { format!("{q}x") };
        draw_btn(ui, st, [qx, my + 66.0, 56.0, 26.0], &lbl, if qty == q { ACCENT } else { BG_CARD }, if qty == q { ON_ACCENT } else { TEXT }, HitAct::SetQty(q));
        qx += 64.0;
    }
    draw_btn(ui, st, [mx + 18.0, my + 100.0, 60.0, 26.0], "-1", BG_BTN, TEXT, HitAct::StepQty(-1));
    draw_btn(ui, st, [mx + 86.0, my + 100.0, 60.0, 26.0], "+1", BG_BTN, TEXT, HitAct::StepQty(1));
    draw_btn(ui, st, [mx + mw - 78.0, my + 100.0, 60.0, 26.0], "Cancel", BG_BTN, TEXT, HitAct::CloseQty);
    draw_btn(ui, st, [mx + 18.0, my + mh - 42.0, 156.0, 30.0], "BUY", EMERALD, ON_ACCENT, HitAct::QtyBuy);
    draw_btn(ui, st, [mx + 186.0, my + mh - 42.0, 156.0, 30.0], "SELL", ACCENT, ON_ACCENT, HitAct::QtySell);
}

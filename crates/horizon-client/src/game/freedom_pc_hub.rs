//! Freedom Hub (PC) — clean, scrollable in-game Hub with real Minecraft item icons,
//! Graphics controls, Players/TPA panel, achievement card and every server feature.

use super::*;
use std::path::Path;

fn item_stem(key: &str) -> String {
    let k = key.trim().trim_start_matches("minecraft:").to_ascii_lowercase();
    let base = k
        .split(['[', '{'])
        .next()
        .unwrap_or(&k)
        .split(':')
        .next()
        .unwrap_or(&k)
        .to_owned();
    match base.as_str() {
        "grass_block" => "grass_block_side".to_owned(),
        "crafting_table" => "crafting_table_front".to_owned(),
        "furnace" | "blast_furnace" | "smoker" | "carved_pumpkin" | "jack_o_lantern" => {
            format!("{}_front", base)
        }
        "oak_log" | "spruce_log" | "birch_log" | "jungle_log" | "acacia_log" | "dark_oak_log"
        | "mangrove_log" | "cherry_log" => format!("{}_side", base),
        _ => base,
    }
}

fn draw_item_icon(
    ui: &mut Ui,
    st: &mut FreedomPcState,
    res_root: &Path,
    key: &str,
    x: f32,
    y: f32,
    size: f32,
) {
    let stem = item_stem(key);
    let cache_key = format!("freedom-item:{stem}");
    if !st.icon_cache.contains_key(&cache_key) {
        if st.icon_cache.len() > 512 {
            st.icon_cache.clear();
        }
        let mut loaded = None;
        for sub in ["item", "block"] {
            let p = res_root
                .join("assets/minecraft/textures")
                .join(sub)
                .join(format!("{stem}.png"));
            if p.is_file() {
                if let Ok(img) = horizon_client::hud::decode(&p) {
                    loaded = Some(img);
                    break;
                }
            }
        }
        st.icon_cache.insert(cache_key.clone(), loaded);
    }
    if let Some(Some((w, h, rgba))) = st.icon_cache.get(&cache_key)
        && ui.pixel_image(&cache_key, *w, *h, rgba, x, y, size, size)
    {
        return;
    }
    // Missing texture placeholder: dark tile with first-letter monogram.
    ui.rounded(x, y, size, size, 5.0, BG_INPUT);
    ui.border(x, y, size, size, 5.0, BORDER);
    let ch = key
        .trim_start_matches("minecraft:")
        .chars()
        .find(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned());
    ui.text_centered(Face::SemiBold, size * 0.42, x + size * 0.5, y + size * 0.24, TEXT_SEC, &ch);
}

fn draw_scrollbar(ui: &mut Ui, r: [f32; 4], scroll: f32, max_scroll: f32) {
    if max_scroll <= 0.5 {
        return;
    }
    let [x, y, w, h] = r;
    ui.rounded(x, y, w, h, w * 0.5, BG_CARD);
    let thumb = (h * h / (h + max_scroll)).clamp(18.0, h);
    let t = (scroll / max_scroll).clamp(0.0, 1.0);
    ui.rounded(x, y + (h - thumb) * t, w, thumb, w * 0.5, ACCENT);
}

fn toggle_btn(
    ui: &mut Ui,
    st: &mut FreedomPcState,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    on: bool,
    act: HitAct,
) {
    draw_btn(
        ui,
        st,
        [x, y, w, 28.0],
        &format!("{label}: {}", if on { "ON" } else { "OFF" }),
        if on { EMERALD } else { BG_CARD },
        if on { ON_ACCENT } else { TEXT_SEC },
        act,
    );
}

fn stepper(
    ui: &mut Ui,
    st: &mut FreedomPcState,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    minus: HitAct,
    plus: HitAct,
) {
    let bw = 28.0;
    ui.text(Face::Medium, 10.5, x, y + 7.0, TEXT, label);
    draw_btn(ui, st, [x + w - 104.0, y, bw, 26.0], "-", BG_BTN, TEXT, minus);
    draw_btn(ui, st, [x + w - 34.0, y, bw, 26.0], "+", BG_BTN, TEXT, plus);
}

pub(super) fn draw_freedom_hub(ui: &mut Ui, st: &mut FreedomPcState, res_root: &Path) {
    ui.fill(0.0, 0.0, ui.w, ui.h, BG_BACKDROP);
    let sw = (ui.w - 48.0).clamp(560.0, 900.0);
    let sh = (ui.h - 48.0).clamp(360.0, 580.0);
    let sx = (ui.w - sw) * 0.5;
    let sy = (ui.h - sh) * 0.5;
    ui.rounded(sx, sy, sw, sh, 14.0, BG_SHEET);
    ui.border(sx, sy, sw, sh, 14.0, BORDER);

    // Header: title, server mode, Achievement Level card (Lv. 1-100), balance, Close.
    ui.text(Face::SemiBold, 14.5, sx + 18.0, sy + 12.0, TEXT, "FREEDOM HUB");
    ui.text(Face::Mono, 9.5, sx + 132.0, sy + 16.0, EMERALD, st.session.mode_label());
    let bal_str = if st.session.mode == SessionMode::BridgePlugin {
        format!("{}{:.0}", st.session.economy_symbol, st.session.balance)
    } else {
        format!("{}c", st.native_balance)
    };
    let close_x = sx + sw - 76.0;
    ui.rounded(close_x - 104.0, sy + 10.0, 96.0, 24.0, 12.0, BG_CARD);
    ui.text_centered(Face::Mono, 10.5, close_x - 56.0, sy + 15.0, ACCENT, &bal_str);
    draw_btn(ui, st, [close_x, sy + 10.0, 62.0, 24.0], "Close", BG_BTN, TEXT, HitAct::CloseOverlay);

    // Achievement Level card: Lv.1-100, AP progress bar, badges and playtime.
    let ach_x = sx + 250.0;
    let ach_w = (close_x - 116.0 - ach_x).max(150.0);
    if let Some(p) = st.profile.clone() {
        let pct = ((p.ap as f32) / (p.next_level_ap.max(1) as f32)).clamp(0.03, 1.0);
        let txt = format!(
            "Lv.{}  {} / {} AP  {} badges  {:.1}h",
            p.level,
            p.ap,
            p.next_level_ap,
            p.badges,
            p.playtime_secs as f32 / 3600.0
        );
        let ach_line = ui.fit_text(Face::Mono, 9.0, &txt, ach_w);
        ui.text(Face::Mono, 9.0, ach_x, sy + 9.0, ACCENT, &ach_line);
        ui.rounded(ach_x, sy + 24.0, ach_w, 7.0, 3.5, BG_CARD);
        ui.rounded(ach_x, sy + 24.0, (ach_w * pct).max(4.0), 7.0, 3.5, EMERALD);
    } else {
        ui.text(Face::Mono, 9.0, ach_x, sy + 15.0, TEXT_SEC, "Achievement Level: syncing...");
    }

    // Tab bar
    let mut tabs = vec![
        HubTab::Shop,
        HubTab::Trade,
        HubTab::Pay,
        HubTab::Teams,
        HubTab::Players,
        HubTab::Graphics,
        HubTab::Shaders,
        HubTab::Skins,
        HubTab::Voice,
        HubTab::Commands,
    ];
    if st.session.has_admin_access() {
        tabs.push(HubTab::Admin);
    }
    let mut tx = sx + 14.0;
    let ty = sy + 40.0;
    for t in tabs {
        let locked = t.feature_key().is_some_and(|fk| !st.session.is_feature_unlocked(fk));
        let lbl = if locked { format!("[L] {}", t.label()) } else { t.label().to_owned() };
        let tw = (ui.measure(Face::Medium, 9.0, &lbl) + 13.0).max(40.0);
        let active = st.tab == t;
        draw_btn(
            ui,
            st,
            [tx, ty, tw, 24.0],
            &lbl,
            if active { ACCENT } else { BG_CARD },
            if active { ON_ACCENT } else if locked { TEXT_SEC } else { TEXT },
            HitAct::Tab(t),
        );
        tx += tw + 3.0;
    }

    let cx = sx + 16.0;
    let cy = ty + 32.0;
    let cw = sw - 32.0;
    let ch = sy + sh - cy - 14.0;

    match st.tab {
        HubTab::Shop => draw_shop_tab(ui, st, res_root, [cx, cy, cw, ch]),
        HubTab::Trade => draw_trade_tab(ui, st, res_root, [cx, cy, cw, ch]),
        HubTab::Pay => draw_pay_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Teams => draw_teams_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Players => draw_players_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Graphics => draw_graphics_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Shaders => draw_shaders_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Skins => draw_skins_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Voice => draw_voice_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Commands => draw_commands_tab(ui, st, [cx, cy, cw, ch]),
        HubTab::Admin => draw_admin_tab(ui, st, [cx, cy, cw, ch]),
    }
}

fn draw_shop_tab(ui: &mut Ui, st: &mut FreedomPcState, res_root: &Path, rect: [f32; 4]) {
    let [cx, cy, cw, ch] = rect;
    let search = st.shop_search.clone();
    draw_input(ui, st, [cx, cy, cw - 252.0, 26.0], &search, "Search items...", InputBox::ShopSearch);
    let sort_lbl = if st.shop_sort_asc { "Price: Low -> High" } else { "Price: High -> Low" };
    draw_btn(ui, st, [cx + cw - 244.0, cy, 138.0, 26.0], sort_lbl, BG_CARD, SKY, HitAct::ToggleShopSort);
    draw_btn(ui, st, [cx + cw - 98.0, cy, 98.0, 26.0], "Sell Hand", EMERALD, ON_ACCENT, HitAct::SellHand);

    let mut catx = cx;
    for (i, cat) in SHOP_CATEGORIES.iter().enumerate() {
        let w = (ui.measure(Face::Medium, 9.0, cat) + 14.0).max(44.0);
        if catx + w > cx + cw {
            break;
        }
        let sel = st.shop_cat_idx == i;
        draw_btn(
            ui,
            st,
            [catx, cy + 32.0, w, 22.0],
            cat,
            if sel { SKY } else { BG_CARD },
            if sel { ON_ACCENT } else { TEXT_SEC },
            HitAct::ShopCat(i),
        );
        catx += w + 4.0;
    }

    let grid_y = cy + 60.0;
    let grid_h = (ch - 60.0).max(60.0);
    let cards = st.current_shop_cards();
    if cards.is_empty() {
        ui.text_centered(
            Face::Regular,
            11.5,
            cx + cw * 0.5,
            grid_y + grid_h * 0.4,
            TEXT_SEC,
            "No shop items loaded yet (connecting to server economy...)",
        );
        return;
    }
    let cols = 3usize;
    let card_w = (cw - 28.0) / cols as f32;
    let card_h = 64.0f32;
    let gap = 8.0f32;
    let rows = cards.len().div_ceil(cols);
    let total = rows as f32 * (card_h + gap);
    let max_scroll = (total - grid_h).max(0.0);
    if st.scroll > max_scroll {
        st.scroll = max_scroll;
    }
    let clip = [cx, grid_y, cw, grid_h];
    st.hit_clip = Some(clip);
    ui.clipped(clip, |ui| {
        for (i, card) in cards.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let rx = cx + col as f32 * (card_w + 10.0);
            let ry = grid_y - st.scroll + row as f32 * (card_h + gap);
            if ry + card_h < grid_y || ry > grid_y + grid_h {
                continue;
            }
            let hover = hit_rect(ui.cursor, [rx, ry, card_w, card_h]);
            ui.rounded(rx, ry, card_w, card_h, 8.0, if hover { BG_CARD_SEL } else { BG_CARD });
            ui.border(rx, ry, card_w, card_h, 8.0, if hover { ACCENT } else { BORDER });
            draw_item_icon(ui, st, res_root, &card.key, rx + 8.0, ry + 14.0, 36.0);
            let nm = ui.fit_text(Face::Medium, 10.0, &card.name, card_w - 58.0);
            ui.text(Face::Medium, 10.0, rx + 50.0, ry + 9.0, TEXT, &nm);
            let buy = if card.unit_buy > 0.0 { format!("B {:.0}", card.unit_buy) } else { "Sell Only".to_owned() };
            let sell = if card.unit_sell > 0.0 { format!("S {:.0}", card.unit_sell) } else { "Buy Only".to_owned() };
            ui.text(Face::Mono, 9.0, rx + 50.0, ry + 26.0, ACCENT, &buy);
            ui.text(Face::Mono, 9.0, rx + 50.0, ry + 38.0, EMERALD, &sell);
            let tag = ui.fit_text(Face::Mono, 8.0, &format!("{} x{}", card.category, card.max_stack), card_w - 58.0);
            ui.text(Face::Mono, 8.0, rx + 50.0, ry + 50.0, TEXT_SEC, &tag);
            st.push_hit([rx, ry, card_w, card_h], HitAct::OpenQty(card.clone()));
        }
    });
    st.hit_clip = None;
    draw_scrollbar(ui, [cx + cw - 2.0, grid_y, 4.0, grid_h], st.scroll, max_scroll);
}

fn draw_trade_tab(ui: &mut Ui, st: &mut FreedomPcState, res_root: &Path, rect: [f32; 4]) {
    let [cx, cy, cw, ch] = rect;
    let buyer = st.trade_buyer.clone();
    let price = st.trade_price.clone();
    draw_input(ui, st, [cx, cy, 180.0, 26.0], &buyer, "Buyer username", InputBox::TradeBuyer);
    draw_input(ui, st, [cx + 190.0, cy, 110.0, 26.0], &price, "Price", InputBox::TradePrice);
    draw_btn(ui, st, [cx + 310.0, cy, 110.0, 26.0], "Send Trade", ACCENT, ON_ACCENT, HitAct::SendTrade);
    let sel_lbl = if st.trade_selected_key.is_empty() {
        "Select an item from your inventory:".to_owned()
    } else {
        format!("Selected: {}", st.trade_selected_key)
    };
    let sel_line = ui.fit_text(Face::Medium, 10.0, &sel_lbl, (cw - 434.0).max(80.0));
    ui.text(Face::Medium, 10.0, cx + 434.0, cy + 7.0, SKY, &sel_line);

    let list_y = cy + 36.0;
    let list_h = (ch - 36.0).max(60.0);
    let inv_raw = freedom_bridge::inventory_json();
    let inv_items: Vec<(String, String, u64)> = match serde_json::from_str::<Value>(&inv_raw) {
        Ok(Value::Array(items)) => items
            .iter()
            .filter_map(|it| {
                let key = it.get("key").and_then(Value::as_str).unwrap_or("").to_owned();
                let name = it.get("name").and_then(Value::as_str).unwrap_or(&key).to_owned();
                let cnt = it.get("count").and_then(Value::as_u64).unwrap_or(0);
                (key.is_empty() || cnt == 0).then_some(()).map_or(Some((key, name, cnt)), |_| None)
            })
            .collect(),
        _ => Vec::new(),
    };
    let cols = 3usize;
    let bw = (cw - 20.0) / cols as f32;
    let inv_rows = inv_items.len().div_ceil(cols);
    let trades = st.session.incoming_trades.clone();
    let total = inv_rows as f32 * 38.0 + trades.len() as f32 * 38.0 + 12.0;
    let max_scroll = (total - list_h).max(0.0);
    if st.scroll > max_scroll {
        st.scroll = max_scroll;
    }
    let clip = [cx, list_y, cw, list_h];
    st.hit_clip = Some(clip);
    ui.clipped(clip, |ui| {
        let mut y = list_y - st.scroll;
        for (i, (key, name, cnt)) in inv_items.iter().enumerate() {
            let col = i % cols;
            if col == 0 && i > 0 {
                y += 38.0;
            }
            if y + 34.0 < list_y || y > list_y + list_h {
                continue;
            }
            let bx = cx + col as f32 * (bw + 10.0);
            let sel = st.trade_selected_key == *key;
            ui.rounded(bx, y, bw, 32.0, 6.0, if sel { BG_CARD_SEL } else { BG_CARD });
            ui.border(bx, y, bw, 32.0, 6.0, if sel { ACCENT } else { BORDER });
            draw_item_icon(ui, st, res_root, key, bx + 5.0, y + 3.0, 26.0);
            let lbl = ui.fit_text(Face::Medium, 9.5, &format!("{name} x{cnt}"), bw - 42.0);
            ui.text(Face::Medium, 9.5, bx + 35.0, y + 9.0, if sel { ACCENT } else { TEXT }, &lbl);
            st.push_hit([bx, y, bw, 32.0], HitAct::SelectTradeItem(key.clone()));
        }
        y += 38.0;
        for tr in &trades {
            if y + 34.0 < list_y || y > list_y + list_h {
                y += 38.0;
                continue;
            }
            ui.rounded(cx, y, cw, 32.0, 6.0, BG_CARD);
            ui.text(Face::Regular, 10.0, cx + 10.0, y + 9.0, TEXT, &format!("From {}  -  {:.0}", tr.seller, tr.price));
            draw_btn(ui, st, [cx + cw - 138.0, y + 4.0, 62.0, 24.0], "Accept", EMERALD, ON_ACCENT, HitAct::TradeResp(tr.id.clone(), "accept".to_owned()));
            draw_btn(ui, st, [cx + cw - 70.0, y + 4.0, 62.0, 24.0], "Deny", CORAL, TEXT, HitAct::TradeResp(tr.id.clone(), "deny".to_owned()));
            y += 38.0;
        }
    });
    st.hit_clip = None;
    draw_scrollbar(ui, [cx + cw - 2.0, list_y, 4.0, list_h], st.scroll, max_scroll);
}

fn draw_pay_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, _ch] = rect;
    let to = st.pay_target.clone();
    let amt = st.pay_amount.clone();
    draw_input(ui, st, [cx, cy, 220.0, 28.0], &to, "Recipient username", InputBox::PayTarget);
    draw_input(ui, st, [cx + 230.0, cy, 140.0, 28.0], &amt, "Amount", InputBox::PayAmount);
    draw_btn(ui, st, [cx + 380.0, cy, 110.0, 28.0], "Send Pay", EMERALD, ON_ACCENT, HitAct::SendPay);
    ui.text(Face::Medium, 10.0, cx, cy + 40.0, TEXT_SEC, "Online players (click to fill):");
    let online = st.native_online.clone();
    let mut x = cx;
    let mut y = cy + 58.0;
    for p in online.iter().take(18) {
        let w = (ui.measure(Face::Medium, 9.5, &p.username) + 18.0).max(58.0);
        if x + w > cx + cw {
            x = cx;
            y += 30.0;
        }
        draw_btn(ui, st, [x, y, w, 24.0], &p.username, BG_CARD, TEXT, HitAct::PayTo(p.username.clone()));
        x += w + 6.0;
    }
}

fn draw_teams_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, _cw, _ch] = rect;
    let t = st.team_input.clone();
    draw_input(ui, st, [cx, cy, 220.0, 28.0], &t, "Team name", InputBox::TeamInput);
    draw_btn(ui, st, [cx + 230.0, cy, 100.0, 28.0], "Create / Join", ACCENT, ON_ACCENT, HitAct::TeamJoin);
    draw_btn(ui, st, [cx + 340.0, cy, 90.0, 28.0], "Leave Team", CORAL, TEXT, HitAct::TeamLeave);
    ui.text(
        Face::Medium,
        11.0,
        cx,
        cy + 44.0,
        TEXT_SEC,
        &format!(
            "Current Team: {}",
            if st.cfg.voice_team_name.is_empty() { "None" } else { &st.cfg.voice_team_name }
        ),
    );
}

fn draw_players_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, ch] = rect;
    let tpa = st.tpa_inbox.clone();
    let online = st.native_online.clone();
    let total = tpa.len() as f32 * 38.0 + online.len() as f32 * 38.0 + 30.0;
    let max_scroll = (total - ch).max(0.0);
    if st.scroll > max_scroll {
        st.scroll = max_scroll;
    }
    let clip = [cx, cy, cw, ch];
    st.hit_clip = Some(clip);
    ui.clipped(clip, |ui| {
        let mut y = cy - st.scroll;
        if !tpa.is_empty() {
            if y + 20.0 >= cy && y <= cy + ch {
                ui.text(Face::SemiBold, 10.0, cx, y + 4.0, ACCENT, "Incoming TPA Requests");
            }
            y += 22.0;
            for req in &tpa {
                if y + 34.0 >= cy && y <= cy + ch {
                    ui.rounded(cx, y, cw, 32.0, 7.0, BG_CARD);
                    ui.border(cx, y, cw, 32.0, 7.0, BORDER);
                    let kind = if req.mode == "tpahere" { "wants you to TP" } else { "wants to TP to you" };
                    ui.text(Face::Medium, 10.0, cx + 10.0, y + 9.0, TEXT, &format!("{} {}", req.requester, kind));
                    draw_btn(ui, st, [cx + cw - 140.0, y + 4.0, 62.0, 24.0], "Accept", EMERALD, ON_ACCENT, HitAct::TpaRespond(req.id.clone(), "accept".to_owned()));
                    draw_btn(ui, st, [cx + cw - 70.0, y + 4.0, 62.0, 24.0], "Deny", CORAL, TEXT, HitAct::TpaRespond(req.id.clone(), "deny".to_owned()));
                }
                y += 38.0;
            }
        }
        if y + 20.0 >= cy && y <= cy + ch {
            ui.text(Face::SemiBold, 10.0, cx, y + 4.0, SKY, &format!("Online Players ({})", online.len()));
        }
        y += 22.0;
        if online.is_empty() {
            ui.text(Face::Regular, 10.0, cx, y + 4.0, TEXT_SEC, "No online players reported yet.");
        }
        for p in &online {
            if y + 34.0 >= cy && y <= cy + ch {
                ui.rounded(cx, y, cw, 32.0, 7.0, BG_CARD);
                ui.border(cx, y, cw, 32.0, 7.0, BORDER);
                let ping_col = if p.ping_ms <= 60 { EMERALD } else if p.ping_ms <= 140 { ACCENT } else { CORAL };
                ui.text(Face::Medium, 10.0, cx + 10.0, y + 9.0, TEXT, &p.username);
                ui.text(Face::Mono, 9.0, cx + 170.0, y + 10.0, ping_col, &format!("{} ms", p.ping_ms));
                let sub = if p.team.is_empty() { p.dimension.clone() } else { format!("{} - {}", p.team, p.dimension) };
                let sub_line = ui.fit_text(Face::Mono, 8.5, &sub, 130.0);
                ui.text(Face::Mono, 8.5, cx + 250.0, y + 10.0, TEXT_SEC, &sub_line);
                draw_btn(ui, st, [cx + cw - 228.0, y + 4.0, 66.0, 24.0], "TPA", SKY, ON_ACCENT, HitAct::TpaSend(p.username.clone(), false));
                draw_btn(ui, st, [cx + cw - 156.0, y + 4.0, 76.0, 24.0], "TPA Here", BG_BTN, TEXT, HitAct::TpaSend(p.username.clone(), true));
                draw_btn(ui, st, [cx + cw - 74.0, y + 4.0, 66.0, 24.0], "Pay", EMERALD, ON_ACCENT, HitAct::PayTo(p.username.clone()));
            }
            y += 38.0;
        }
    });
    st.hit_clip = None;
    draw_scrollbar(ui, [cx + cw - 2.0, cy, 4.0, ch], st.scroll, max_scroll);
}

fn draw_graphics_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, ch] = rect;
    let half = (cw - 14.0) * 0.5;
    let right = cx + half + 14.0;
    let mut y = cy;
    stepper(
        ui,
        st,
        cx,
        y,
        half,
        &format!("Render Distance: {}", st.cfg.render_distance),
        HitAct::StepRenderDist(-1),
        HitAct::StepRenderDist(1),
    );
    stepper(
        ui,
        st,
        right,
        y,
        half,
        &format!("Simulation Distance: {}", st.cfg.simulation_distance),
        HitAct::StepSimDist(-1),
        HitAct::StepSimDist(1),
    );
    y += 36.0;
    stepper(
        ui,
        st,
        cx,
        y,
        half,
        &format!("Render Scale: {}%", st.cfg.render_scale),
        HitAct::StepRenderScale(-1),
        HitAct::StepRenderScale(1),
    );
    let fps_lbl = if st.cfg.max_fps == 0 { "Unlimited".to_owned() } else { format!("{} FPS", st.cfg.max_fps) };
    draw_btn(ui, st, [right, y, half, 26.0], &format!("Max FPS: {fps_lbl} (click)"), BG_CARD, SKY, HitAct::CycleMaxFps);
    y += 36.0;
    ui.text(Face::Medium, 10.0, cx, y + 6.0, TEXT, "Frame Pacing / VSync:");
    let modes = [("fifo", "Smooth VSync"), ("mailbox", "Low-Latency"), ("immediate", "Max FPS")];
    for (i, (id, lbl)) in modes.into_iter().enumerate() {
        let sel = st.cfg.present_mode == id;
        draw_btn(
            ui,
            st,
            [cx + 150.0 + i as f32 * 128.0, y, 120.0, 26.0],
            lbl,
            if sel { EMERALD } else { BG_CARD },
            if sel { ON_ACCENT } else { TEXT_SEC },
            HitAct::SetPresentMode(id.to_owned()),
        );
    }
    y += 38.0;
    let toggles: [(&str, bool, HitAct); 4] = [
        ("Cave Culling", st.cfg.cave_culling, HitAct::ToggleCaveCulling),
        ("Entity Culling", st.cfg.entity_culling, HitAct::ToggleEntityCullingCfg),
        ("Shadow Cache", st.cfg.shadow_cache, HitAct::ToggleShadowCacheCfg),
        ("Visual Polish", st.cfg.visual_polish, HitAct::ToggleVisualPolish),
    ];
    for (i, (label, on, act)) in toggles.into_iter().enumerate() {
        let x = if i % 2 == 0 { cx } else { right };
        let tyy = y + (i / 2) as f32 * 36.0;
        toggle_btn(ui, st, x, tyy, half, label, on, act);
    }
    y += 80.0;
    let hud_toggles: [(&str, bool, HitAct); 6] = [
        ("Nameplate HUD", st.cfg.nameplate_hud, HitAct::ToggleNameplateHud),
        ("Walk Shake", st.view_bobbing_mirror, HitAct::ToggleViewBobbing),
        ("Corner Minimap", st.cfg.show_corner_minimap, HitAct::ToggleCornerMap),
        ("XYZ HUD", st.cfg.show_xyz_hud, HitAct::ToggleXyzHud),
        ("FPS Pill", st.cfg.show_fps_pill, HitAct::ToggleFpsPill),
        ("Live Perf Profiler", st.cfg.show_perf_profiler, HitAct::TogglePerfProfiler),
    ];
    for (i, (label, on, act)) in hud_toggles.into_iter().enumerate() {
        let x = if i % 2 == 0 { cx } else { right };
        let tyy = y + (i / 2) as f32 * 36.0;
        toggle_btn(ui, st, x, tyy, half, label, on, act);
    }
    let diag_y = y + 108.0;
    draw_btn(ui, st, [cx, diag_y, 170.0, 26.0], "Send Logs & FPS", BG_CARD, SKY, HitAct::SendLogsAndFps);
    let fb_y = diag_y + 34.0;
    ui.text(Face::Medium, 10.0, cx, fb_y + 4.0, TEXT, "Report:");
    let fb_cats = ["FPS / Lag", "Crash", "Voice", "Graphics", "Other"];
    for (i, lbl) in fb_cats.iter().enumerate() {
        let sel = st.feedback_cat == i as u8;
        draw_btn(
            ui,
            st,
            [cx + 56.0 + i as f32 * 82.0, fb_y, 76.0, 22.0],
            lbl,
            if sel { ACCENT } else { BG_CARD },
            if sel { ON_ACCENT } else { TEXT_SEC },
            HitAct::SetFeedbackCat(i as u8),
        );
    }
    let fb_comment = st.feedback_comment.clone();
    draw_input(
        ui,
        st,
        [cx, fb_y + 28.0, (cw - 118.0).max(160.0), 26.0],
        &fb_comment,
        "Describe problem / feedback (max 500 chars)...",
        InputBox::FeedbackComment,
    );
    draw_btn(
        ui,
        st,
        [cx + (cw - 110.0).max(168.0), fb_y + 28.0, 110.0, 26.0],
        "Send Report",
        EMERALD,
        ON_ACCENT,
        HitAct::SendFeedback,
    );
    let qy = fb_y + 64.0;
    ui.text(Face::Medium, 10.0, cx, qy + 6.0, TEXT, "3D Models Quality:");
    let q_labels = ["Auto", "Low", "Med", "High", "Off"];
    for (i, lbl) in q_labels.iter().enumerate() {
        let sel = st.cfg.models_quality == i as u8;
        draw_btn(
            ui,
            st,
            [cx + 160.0 + i as f32 * 88.0, qy, 82.0, 26.0],
            lbl,
            if sel { EMERALD } else { BG_CARD },
            if sel { ON_ACCENT } else { TEXT_SEC },
            HitAct::SetModelsQuality(i as u8),
        );
    }
    let badge = horizon_client::glb_models::active_quality_label();
    ui.text(Face::Mono, 9.0, cx + 160.0, qy + 30.0, TEXT_SEC, &format!("Active LOD: {badge} (Auto/Low/Med/High/Off apply live)"));
    if ch > 300.0 {
        ui.text(Face::Mono, 9.0, cx, cy + ch - 16.0, TEXT_SEC, "All graphics changes apply live without restarting.");
    }
}

fn draw_shaders_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, ch] = rect;
    let active_pack = st.cfg.shader_pack.clone();
    let is_off = active_pack.is_empty();
    let is_native = active_pack == "freedom_native.hshader";
    let bw3 = ((cw - 16.0) / 3.0).min(180.0);
    draw_btn(
        ui,
        st,
        [cx, cy, bw3, 28.0],
        "OFF (Vanilla)",
        if is_off { EMERALD } else { BG_CARD },
        if is_off { ON_ACCENT } else { TEXT },
        HitAct::SetShaderPack(String::new()),
    );
    draw_btn(
        ui,
        st,
        [cx + bw3 + 8.0, cy, bw3, 28.0],
        "Freedom Native",
        if is_native { ACCENT } else { BG_CARD },
        if is_native { ON_ACCENT } else { TEXT },
        HitAct::SetShaderPack("freedom_native.hshader".to_owned()),
    );
    draw_btn(ui, st, [cx + (bw3 + 8.0) * 2.0, cy, 100.0, 28.0], "Refresh", BG_CARD, SKY, HitAct::RefreshShaders);
    ui.text(Face::Mono, 9.0, cx + (bw3 + 8.0) * 2.0 + 110.0, cy + 9.0, TEXT_SEC, "Import packs in the PC launcher's Shaders page.");

    let body_y = cy + 38.0;
    let body_h = (ch - 38.0).max(80.0);
    let total = 260.0 + st.shader_packs.len() as f32 * 20.0;
    let max_scroll = (total - body_h).max(0.0);
    if st.scroll > max_scroll {
        st.scroll = max_scroll;
    }
    let clip = [cx, body_y, cw, body_h];
    st.hit_clip = Some(clip);
    ui.clipped(clip, |ui| {
        let y0 = body_y - st.scroll;
        ui.text(Face::SemiBold, 10.5, cx, y0, TEXT, "Freedom Native Tier & Style");
        for (i, (tier, lbl)) in [("Fast (Shadowless)", 0u8), ("Balanced", 1), ("Ultra", 2)].into_iter().enumerate() {
            let sel = st.cfg.shader_tier == lbl;
            draw_btn(ui, st, [cx + i as f32 * 150.0, y0 + 20.0, 140.0, 26.0], tier, if sel { ACCENT } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT }, HitAct::SetShaderTier(lbl));
        }
        for (i, style) in SHADER_STYLES.iter().enumerate() {
            let sel = st.cfg.shader_style == i as u8;
            draw_btn(ui, st, [cx + i as f32 * 150.0, y0 + 52.0, 140.0, 26.0], style, if sel { SKY } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT }, HitAct::SetShaderStyle(i as u8));
        }
        let wav = st.cfg.waving_world;
        let blm = st.cfg.bloom;
        draw_btn(ui, st, [cx, y0 + 86.0, 170.0, 26.0], &format!("Waving World: {}", if wav { "ON" } else { "OFF" }), if wav { EMERALD } else { BG_CARD }, if wav { ON_ACCENT } else { TEXT }, HitAct::ToggleWaving);
        draw_btn(ui, st, [cx + 180.0, y0 + 86.0, 170.0, 26.0], &format!("Bloom: {}", if blm { "ON" } else { "OFF" }), if blm { EMERALD } else { BG_CARD }, if blm { ON_ACCENT } else { TEXT }, HitAct::ToggleBloom);

        ui.text(Face::Medium, 9.5, cx, y0 + 128.0, TEXT_SEC, "Frame Pacing:");
        for (i, (id, lbl)) in [("fifo", "Smooth (VSync)"), ("mailbox", "Low-Latency"), ("immediate", "Max FPS")].into_iter().enumerate() {
            let sel = st.cfg.present_mode == id;
            draw_btn(ui, st, [cx + 96.0 + i as f32 * 136.0, y0 + 124.0, 128.0, 24.0], lbl, if sel { EMERALD } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT_SEC }, HitAct::SetPresentMode(id.to_owned()));
        }

        ui.text(Face::SemiBold, 10.5, cx, y0 + 164.0, TEXT, &format!("Installed Packs ({})", st.shader_packs.len()));
        let packs = st.shader_packs.clone();
        if packs.is_empty() {
            ui.text(Face::Regular, 10.0, cx, y0 + 186.0, TEXT_SEC, "No packs found. Drop .hshader or Java .zip packs in shaderpacks/ and click Refresh.");
        } else {
            let mut py = y0 + 184.0;
            for entry in &packs {
                let sel = active_pack == entry.file;
                let tag = if entry.kind == ShaderKind::Classic { "[JAVA]" } else { "[WGSL]" };
                let lbl = format!("{tag} {}", entry.title);
                draw_btn(ui, st, [cx, py, cw, 28.0], &lbl, if sel { ACCENT } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT }, HitAct::SetShaderPack(entry.file.clone()));
                py += 32.0;
            }
        }
    });
    st.hit_clip = None;
    draw_scrollbar(ui, [cx + cw - 2.0, body_y, 4.0, body_h], st.scroll, max_scroll);
}

fn draw_skins_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, ch] = rect;
    let model_lbl = if st.cfg.skin_model == "slim" { "Model: Slim" } else { "Model: Classic" };
    draw_btn(ui, st, [cx, cy, 130.0, 26.0], model_lbl, BG_BTN, TEXT, HitAct::ToggleSkinModel);
    if st.cached_skins.is_empty() {
        st.cached_skins = skins::list_skins(&st.home, "All");
    }
    let badge = horizon_client::glb_models::active_quality_label();
    draw_btn(
        ui,
        st,
        [cx + 140.0, cy, 240.0, 26.0],
        &format!("3D Avatars (.glb) · LOD: {badge}"),
        BG_CARD,
        SKY,
        HitAct::RefreshModels3d,
    );
    let entries = horizon_client::glb_models::global().avatar_entries();
    let row_y = cy + 34.0;
    let mut grid_y = row_y + 34.0;
    if entries.is_empty() {
        draw_btn(ui, st, [cx, row_y, 170.0, 24.0], "Load 3D Catalog (.glb)", BG_CARD, SKY, HitAct::RefreshModels3d);
        draw_btn(ui, st, [cx + 178.0, row_y, 130.0, 24.0], "Clear 3D Skin", BG_CARD, CORAL, HitAct::ClearModel3d);
    } else {
        let bw3 = ((cw - 136.0) / entries.len().min(6) as f32 - 8.0).clamp(80.0, 150.0);
        for (i, entry) in entries.iter().take(6).enumerate() {
            let sel = st.cfg.model_3d.eq_ignore_ascii_case(&entry.id);
            draw_btn(
                ui,
                st,
                [cx + i as f32 * (bw3 + 8.0), row_y, bw3, 24.0],
                &format!("{}{}", if sel { "✓ " } else { "" }, entry.name),
                if sel { EMERALD } else { BG_CARD },
                if sel { ON_ACCENT } else { TEXT },
                HitAct::SelectModel3d(entry.id.clone()),
            );
        }
        let clear_x = cx + entries.len().min(6) as f32 * (bw3 + 8.0);
        draw_btn(ui, st, [clear_x, row_y, 130.0, 24.0], "Clear 3D Skin", BG_CARD, CORAL, HitAct::ClearModel3d);
        grid_y = row_y + 34.0;
    }
    let list = st.cached_skins.clone();
    let grid_h = (cy + ch - grid_y).max(60.0);
    let cols = 6usize;
    let bw = (cw - (cols - 1) as f32 * 8.0) / cols as f32;
    let rows = list.len().div_ceil(cols);
    let total = rows as f32 * 70.0;
    let max_scroll = (total - grid_h).max(0.0);
    if st.scroll > max_scroll {
        st.scroll = max_scroll;
    }
    let clip = [cx, grid_y, cw, grid_h];
    st.hit_clip = Some(clip);
    ui.clipped(clip, |ui| {
        for (i, sk) in list.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let rx = cx + col as f32 * (bw + 8.0);
            let ry = grid_y - st.scroll + row as f32 * 70.0;
            if ry + 62.0 < grid_y || ry > grid_y + grid_h {
                continue;
            }
            let sel = st.cfg.skin_id == sk.id;
            ui.rounded(rx, ry, bw, 62.0, 7.0, if sel { BG_CARD_SEL } else { BG_CARD });
            ui.border(rx, ry, bw, 62.0, 7.0, if sel { ACCENT } else { BORDER });
            if let Some(head) = st.faces.get(&st.home, &sk.id) {
                skins::draw_head(ui, rx + (bw - 28.0) * 0.5, ry + 8.0, 28.0, &head);
            }
            let nm = ui.fit_text(Face::Medium, 9.0, &sk.label, bw - 8.0);
            ui.text_centered(Face::Medium, 9.0, rx + bw * 0.5, ry + 41.0, TEXT, &nm);
            st.push_hit([rx, ry, bw, 62.0], HitAct::SelectSkin(sk.id.clone()));
        }
    });
    st.hit_clip = None;
    draw_scrollbar(ui, [cx + cw - 2.0, grid_y, 4.0, grid_h], st.scroll, max_scroll);
}

fn draw_voice_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, _ch] = rect;
    draw_btn(ui, st, [cx, cy, 130.0, 26.0], if st.cfg.voice_muted { "Voice: MUTED" } else { "Voice: LIVE" }, if st.cfg.voice_muted { CORAL } else { EMERALD }, ON_ACCENT, HitAct::ToggleMute);
    draw_btn(ui, st, [cx + 140.0, cy, 140.0, 26.0], if st.cfg.voice_open_mic { "Mic: OPEN" } else { "Mic: PTT (V)" }, if st.cfg.voice_open_mic { SKY } else { BG_CARD }, if st.cfg.voice_open_mic { ON_ACCENT } else { TEXT }, HitAct::ToggleOpenMic);
    let mic_lbl = if st.cfg.mic_device.is_empty() { "Mic Device: Default".to_owned() } else { format!("Mic: {}", st.cfg.mic_device) };
    draw_btn(ui, st, [cx + 290.0, cy, 200.0, 26.0], &mic_lbl, BG_CARD, TEXT, HitAct::CycleMic);
    ui.text(Face::Medium, 10.0, cx, cy + 44.0, TEXT, "Voice Channel Mode:");
    for (i, lbl) in ["Off", "Team Only", "Hybrid (Team+Proximity)"].into_iter().enumerate() {
        let sel = st.cfg.voice_team_mode == i as u8;
        draw_btn(ui, st, [cx + 150.0 + i as f32 * 150.0, cy + 40.0, 140.0, 24.0], lbl, if sel { SKY } else { BG_CARD }, if sel { ON_ACCENT } else { TEXT_SEC }, HitAct::SetVoiceMode(i as u8));
    }
    for (row, (lbl, act_m, act_p)) in [
        (format!("Mic Gain: {:.0}%", st.cfg.voice_mic_gain * 100.0), HitAct::StepMicGain(-1), HitAct::StepMicGain(1)),
        (format!("Noise Gate: {:.1}%", st.cfg.voice_noise_gate * 100.0), HitAct::StepNoiseGate(-1), HitAct::StepNoiseGate(1)),
        (format!("Speaker Vol: {:.0}%", st.cfg.voice_speaker_vol * 100.0), HitAct::StepSpeakerVol(-1), HitAct::StepSpeakerVol(1)),
    ]
    .into_iter()
    .enumerate()
    {
        let ry = cy + 82.0 + row as f32 * 34.0;
        ui.text(Face::Medium, 11.0, cx, ry + 6.0, TEXT, &lbl);
        draw_btn(ui, st, [cx + 190.0, ry, 40.0, 24.0], "-", BG_BTN, TEXT, act_m);
        draw_btn(ui, st, [cx + 238.0, ry, 40.0, 24.0], "+", BG_BTN, TEXT, act_p);
    }
    draw_btn(ui, st, [cx + 320.0, cy + 82.0, 190.0, 24.0], if st.cfg.voice_noise_cancel { "Noise Cancel: ON" } else { "Noise Cancel: OFF" }, if st.cfg.voice_noise_cancel { EMERALD } else { BG_CARD }, if st.cfg.voice_noise_cancel { ON_ACCENT } else { TEXT }, HitAct::ToggleNoiseCancel);
    let hint = format!("Range: {}  |  Team: {}", if st.cfg.voice_range_mode == 2 { "Megaphone" } else if st.cfg.voice_range_mode == 0 { "Whisper" } else { "Normal" }, if st.cfg.voice_team_name.is_empty() { "None" } else { &st.cfg.voice_team_name });
    let hint_line = ui.fit_text(Face::Mono, 9.0, &hint, cw);
    ui.text(Face::Mono, 9.0, cx, cy + 196.0, TEXT_SEC, &hint_line);
}

fn draw_commands_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, _ch] = rect;
    let arg = st.cmd_arg.clone();
    draw_input(ui, st, [cx, cy, 260.0, 28.0], &arg, "Optional player / warp name", InputBox::CmdArg);
    let cmds = ["tpa", "tpahere", "home", "sethome", "spawn", "back", "warp"];
    let bw = ((cw - 18.0) / 4.0).min(170.0);
    for (i, cmd) in cmds.iter().enumerate() {
        let bx = cx + (i % 4) as f32 * (bw + 8.0);
        let by = cy + 42.0 + (i / 4) as f32 * 38.0;
        draw_btn(ui, st, [bx, by, bw, 32.0], &format!("/{cmd}"), BG_CARD, TEXT, HitAct::QuickCmd((*cmd).to_owned()));
    }
    ui.text(Face::Mono, 9.0, cx, cy + 130.0, TEXT_SEC, "Tip: open the Players tab for 1-tap TPA, TPA Here and Pay.");
}

fn draw_admin_tab(ui: &mut Ui, st: &mut FreedomPcState, rect: [f32; 4]) {
    let [cx, cy, cw, ch] = rect;
    let total = 190.0 + session::ALL_FEATURES.len().div_ceil(4) as f32 * 30.0;
    let max_scroll = (total - ch).max(0.0);
    if st.scroll > max_scroll {
        st.scroll = max_scroll;
    }
    let clip = [cx, cy, cw, ch];
    st.hit_clip = Some(clip);
    ui.clipped(clip, |ui| {
        let y0 = cy - st.scroll;
        draw_btn(ui, st, [cx, y0, 140.0, 28.0], "Reload Plugin", EMERALD, ON_ACCENT, HitAct::AdminReload);
        let n = st.admin_shop_name.clone();
        let c = st.admin_shop_cat.clone();
        let b = st.admin_shop_buy.clone();
        let s = st.admin_shop_sell.clone();
        draw_input(ui, st, [cx, y0 + 40.0, 180.0, 26.0], &n, "Item display name", InputBox::AdminShopName);
        draw_input(ui, st, [cx + 190.0, y0 + 40.0, 110.0, 26.0], &c, "Category", InputBox::AdminShopCat);
        draw_input(ui, st, [cx + 310.0, y0 + 40.0, 70.0, 26.0], &b, "Buy", InputBox::AdminShopBuy);
        draw_input(ui, st, [cx + 390.0, y0 + 40.0, 70.0, 26.0], &s, "Sell", InputBox::AdminShopSell);
        draw_btn(ui, st, [cx + 470.0, y0 + 40.0, 120.0, 26.0], "+ Add Held", SKY, ON_ACCENT, HitAct::AdminAddHand);
        let mut ty_row = y0 + 82.0;
        let bw = (cw - 24.0) / 4.0;
        for (i, feat) in session::ALL_FEATURES.iter().enumerate() {
            let on = st.session.is_feature_unlocked(feat);
            let bx = cx + (i % 4) as f32 * (bw + 8.0);
            draw_btn(ui, st, [bx, ty_row, bw, 24.0], &format!("{feat}: {}", if on { "ON" } else { "OFF" }), if on { EMERALD } else { BG_CARD }, if on { ON_ACCENT } else { TEXT_SEC }, HitAct::AdminToggle("feature", (*feat).to_owned(), !on));
            if i % 4 == 3 {
                ty_row += 30.0;
            }
        }
    });
    st.hit_clip = None;
    draw_scrollbar(ui, [cx + cw - 2.0, cy, 4.0, ch], st.scroll, max_scroll);
}

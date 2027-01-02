//! Compact binary UDP protocol (`PV01`) shared by `pumpkin-voice-relay` and `PumpkinVoice.apk`.
//! Zero heap bloat, zero fragmentation (all packets well under 300 bytes MTU).
//!
//! Backward compatibility: packet IDs `0x01`..=`0x50` and `0xFF` are frozen forever.
//! Shop packets (`0x60`..=`0x63`, added in v1.7.0) are strictly additive and
//! request-driven only — the relay never sends them unsolicited, so v1.6.0 clients
//! (whose receive loop ignores unknown types) are unaffected.

pub const MAGIC: [u8; 4] = *b"PV01";

pub const PKT_PAIR_REQ: u8 = 0x01;      // C -> S: [4B code][u8 name_len (0=auto-detect)][name]
pub const PKT_PAIR_OK: u8 = 0x02;       // S -> C: [32B token][u8 is_admin][u8 name_len][name]
pub const PKT_AUTH: u8 = 0x03;          // C -> S: [32B token][u8 name_len][name]
pub const PKT_AUTH_OK: u8 = 0x04;       // S -> C: [u8 is_admin][u8 mute_all][u8 server_muted]
pub const PKT_AUDIO_UP: u8 = 0x10;      // C -> S: [u32 seq][u8 range][u8 flags][u16 payload_len][audio]
pub const PKT_AUDIO_DOWN: u8 = 0x11;    // S -> C: [u32 seq][u8 gain_u8][i8 pan_i8][u8 dist_u8][u8 flags][u8 name_len][name][u16 payload_len][audio]
pub const PKT_CODEC_CAPS: u8 = 0x12;    // C -> S: [u8 client_caps] | S -> C: [u8 relay_caps][u8 room_caps] (v3.0.24, additive)
pub const PKT_TEAM_SET: u8 = 0x20;      // C -> S: [u8 mode (0=off,1=team_only,2=hybrid)][u8 team_len][team]
pub const PKT_TEAM_INVITE: u8 = 0x21;   // C -> S: [u8 target_len][target][u8 team_len][team]
pub const PKT_TEAM_RESPOND: u8 = 0x22;  // C -> S: [u8 accept (0/1)][u8 from_len][from][u8 team_len][team]
pub const PKT_TEAM_EVENT: u8 = 0x23;    // S -> C: [u8 kind (1=invite,2=accepted,3=kicked,4=disbanded,5=role_update)][u8 from_len][from][u8 team_len][team]
pub const PKT_TEAM_MANAGE: u8 = 0x24;   // C -> S: [u8 action (1=leave,2=kick,3=promote,4=demote,5=transfer,6=disband)][u8 target_len][target]
pub const PKT_ADMIN_CMD: u8 = 0x30;     // C -> S: [u8 action (1=mute,2=unmute,3=mute_all_on,4=mute_all_off)][u8 target_len][target]
pub const PKT_PING: u8 = 0x40;          // C -> S -> C keepalive
pub const PKT_ROSTER: u8 = 0x41;        // S -> C: [u8 count] then each: [u8 name_len][name][u8 flags][u8 team_len][team]
pub const PKT_POS: u8 = 0x50;           // local game server -> relay: [u8 count] then each: [u8 name_len][name][f32 x][f32 y][f32 z][f32 yaw][u8 dim]
pub const PKT_ERROR: u8 = 0xFF;         // S -> C: [u8 code][u8 msg_len][msg]

// --- Shop packets (v1.7.0, additive only) ---
pub const PKT_SHOP_SYNC_REQ: u8 = 0x60; // C -> S: [u8 page]
pub const PKT_SHOP_SYNC_RES: u8 = 0x61; // S -> C: [i64 balance][u8 page][u8 total_pages][u8 count] + items (see ShopSyncItem)
pub const PKT_SHOP_BUY_REQ: u8 = 0x62;  // C -> S: [u32 req_id][u16 item_id_num] — never price/qty/name
pub const PKT_SHOP_BUY_RES: u8 = 0x63;  // S -> C: [u32 req_id][u8 ok][i64 new_balance][u8 msg_len][message]

// --- Shop v2 packets (v1.7.1, additive only; v1 sync/buy above stay frozen) ---
pub const PKT_SHOP_SYNC_V2_REQ: u8 = 0x64; // C -> S: [u8 page]
pub const PKT_SHOP_SYNC_V2_RES: u8 = 0x65; // S -> C: [i64 balance][u8 page][u8 total_pages][u8 count] + items (see ShopSyncItemV2)
pub const PKT_SHOP_SELL_REQ: u8 = 0x66;    // C -> S: [u32 req_id][u16 item_id_num] — never price/qty/item string
pub const PKT_SHOP_SELL_RES: u8 = 0x67;    // S -> C: [u32 req_id][u8 ok][i64 new_balance][u8 msg_len][message]

// --- Cross-server isolated external room packets (v2.5.0, additive only) ---
pub const PKT_EXT_JOIN: u8 = 0x70;         // C -> S: [u8 room_len][room_id][u8 name_len][name][u8 dim][f32 x][f32 y][f32 z]
pub const PKT_EXT_OK: u8 = 0x71;           // S -> C: [32B token][u8 room_len][room_id][u8 name_len][name]
pub const PKT_EXT_POS: u8 = 0x72;          // C -> S: [u8 dim][f32 x][f32 y][f32 z] (ignored for freedom_smp)

pub const FLAG_MEGAPHONE: u8 = 1 << 0;
pub const FLAG_TEAM: u8 = 1 << 1;
pub const FLAG_OPUS: u8 = 1 << 2;
pub const FLAG_OPUS_24K: u8 = 1 << 3;
pub const CODEC_FLAG_MASK: u8 = FLAG_OPUS | FLAG_OPUS_24K;

// --- Codec capability bits for PKT_CODEC_CAPS (0x12) ---
pub const CAP_ADPCM_16K: u8 = 1 << 0;
pub const CAP_OPUS_16K: u8 = 1 << 1;
pub const CAP_OPUS_24K: u8 = 1 << 2;
pub const CAP_INBAND_FEC: u8 = 1 << 3;
pub const CAP_DTX: u8 = 1 << 4;
pub const CAPS_OPUS_FULL: u8 =
    CAP_ADPCM_16K | CAP_OPUS_16K | CAP_OPUS_24K | CAP_INBAND_FEC | CAP_DTX;

pub fn encode_codec_caps_req(buf: &mut Vec<u8>, client_caps: u8) {
    write_header(buf, PKT_CODEC_CAPS);
    buf.push(client_caps | CAP_ADPCM_16K);
}

pub fn encode_codec_caps_res(buf: &mut Vec<u8>, relay_caps: u8, room_caps: u8) {
    write_header(buf, PKT_CODEC_CAPS);
    buf.push(relay_caps | CAP_ADPCM_16K);
    buf.push(room_caps | CAP_ADPCM_16K);
}

pub fn decode_codec_caps_res(payload: &[u8]) -> Option<(u8, u8)> {
    if payload.len() < 2 {
        return None;
    }
    Some((payload[0] | CAP_ADPCM_16K, payload[1] | CAP_ADPCM_16K))
}

#[inline]
pub fn write_header(buf: &mut Vec<u8>, pkt_type: u8) {
    buf.clear();
    buf.extend_from_slice(&MAGIC);
    buf.push(pkt_type);
}

#[inline]
pub fn parse_header(data: &[u8]) -> Option<(u8, &[u8])> {
    if data.len() < 5 || data[0..4] != MAGIC {
        return None;
    }
    Some((data[4], &data[5..]))
}

pub fn encode_audio_down(
    buf: &mut Vec<u8>,
    seq: u32,
    gain: f32,
    pan: f32,
    dist: f32,
    flags: u8,
    speaker_name: &str,
    adpcm: &[u8],
) {
    write_header(buf, PKT_AUDIO_DOWN);
    buf.extend_from_slice(&seq.to_le_bytes());
    buf.push((gain.clamp(0.0, 1.0) * 255.0) as u8);
    buf.push((pan.clamp(-1.0, 1.0) * 127.0) as i8 as u8);
    buf.push(dist.clamp(0.0, 255.0) as u8);
    buf.push(flags);
    let nb = speaker_name.as_bytes();
    let nlen = nb.len().min(32);
    buf.push(nlen as u8);
    buf.extend_from_slice(&nb[..nlen]);
    buf.extend_from_slice(&(adpcm.len() as u16).to_le_bytes());
    buf.extend_from_slice(adpcm);
}

/// One enabled catalog entry inside a `PKT_SHOP_SYNC_RES` page.
/// Wire: `[u16 item_id_num][u8 key_len][item_key][u8 name_len][display_name][u8 cat_len][category][u16 qty][u32 price]`
#[derive(Clone, Debug, PartialEq)]
pub struct ShopSyncItem {
    pub item_id_num: u16,
    pub item_key: String,
    pub display_name: String,
    pub category: String,
    pub qty: u16,
    pub price: u32,
}

impl ShopSyncItem {
    /// Encoded byte length of this item entry (without the 5-byte PV01 header).
    pub fn wire_len(&self) -> usize {
        2 + 1 + self.item_key.len() + 1 + self.display_name.len() + 1 + self.category.len() + 2 + 4
    }
}

/// One catalog entry inside a `PKT_SHOP_SYNC_V2_RES` page (adds `sell_price`).
/// Wire: `[u16 id][u8 key_len][key][u8 name_len][name][u8 cat_len][cat][u16 qty][u32 buy_price][u32 sell_price]`.
/// `buy_price == 0` means sell-only; `sell_price == 0` means not sellable.
#[derive(Clone, Debug, PartialEq)]
pub struct ShopSyncItemV2 {
    pub item_id_num: u16,
    pub item_key: String,
    pub display_name: String,
    pub category: String,
    pub qty: u16,
    pub buy_price: u32,
    pub sell_price: u32,
}

impl ShopSyncItemV2 {
    pub fn wire_len(&self) -> usize {
        2 + 1 + self.item_key.len() + 1 + self.display_name.len() + 1 + self.category.len() + 2 + 4 + 4
    }
}

pub fn encode_shop_sync_v2_res(
    buf: &mut Vec<u8>,
    balance: i64,
    page: u8,
    total_pages: u8,
    items: &[ShopSyncItemV2],
) {
    write_header(buf, PKT_SHOP_SYNC_V2_RES);
    buf.extend_from_slice(&balance.to_le_bytes());
    buf.push(page);
    buf.push(total_pages);
    buf.push(items.len().min(255) as u8);
    for it in items {
        buf.extend_from_slice(&it.item_id_num.to_le_bytes());
        let kb = it.item_key.as_bytes();
        let klen = kb.len().min(255);
        buf.push(klen as u8);
        buf.extend_from_slice(&kb[..klen]);
        let nb = it.display_name.as_bytes();
        let nlen = nb.len().min(255);
        buf.push(nlen as u8);
        buf.extend_from_slice(&nb[..nlen]);
        let cb = it.category.as_bytes();
        let clen = cb.len().min(255);
        buf.push(clen as u8);
        buf.extend_from_slice(&cb[..clen]);
        buf.extend_from_slice(&it.qty.to_le_bytes());
        buf.extend_from_slice(&it.buy_price.to_le_bytes());
        buf.extend_from_slice(&it.sell_price.to_le_bytes());
    }
}

/// Decodes a `PKT_SHOP_SYNC_V2_RES` payload (bytes after the PV01 header).
pub fn decode_shop_sync_v2_res(payload: &[u8]) -> Option<(i64, u8, u8, Vec<ShopSyncItemV2>)> {
    if payload.len() < 11 {
        return None;
    }
    let balance = i64::from_le_bytes([
        payload[0], payload[1], payload[2], payload[3], payload[4], payload[5], payload[6], payload[7],
    ]);
    let page = payload[8];
    let total_pages = payload[9];
    let count = payload[10] as usize;
    let mut off = 11usize;
    let mut items = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        if off + 2 > payload.len() {
            return None;
        }
        let item_id_num = u16::from_le_bytes([payload[off], payload[off + 1]]);
        off += 2;
        let read_str = |off: &mut usize| -> Option<String> {
            if *off >= payload.len() {
                return None;
            }
            let len = payload[*off] as usize;
            *off += 1;
            if *off + len > payload.len() {
                return None;
            }
            let s = String::from_utf8_lossy(&payload[*off..*off + len]).into_owned();
            *off += len;
            Some(s)
        };
        let item_key = read_str(&mut off)?;
        let display_name = read_str(&mut off)?;
        let category = read_str(&mut off)?;
        if off + 10 > payload.len() {
            return None;
        }
        let qty = u16::from_le_bytes([payload[off], payload[off + 1]]);
        let buy_price = u32::from_le_bytes([payload[off + 2], payload[off + 3], payload[off + 4], payload[off + 5]]);
        let sell_price = u32::from_le_bytes([payload[off + 6], payload[off + 7], payload[off + 8], payload[off + 9]]);
        off += 10;
        items.push(ShopSyncItemV2 { item_id_num, item_key, display_name, category, qty, buy_price, sell_price });
    }
    Some((balance, page, total_pages, items))
}

pub fn encode_shop_sell_req(buf: &mut Vec<u8>, req_id: u32, item_id_num: u16) {
    write_header(buf, PKT_SHOP_SELL_REQ);
    buf.extend_from_slice(&req_id.to_le_bytes());
    buf.extend_from_slice(&item_id_num.to_le_bytes());
}

pub fn encode_shop_sell_res(buf: &mut Vec<u8>, req_id: u32, ok: bool, new_balance: i64, message: &str) {
    write_header(buf, PKT_SHOP_SELL_RES);
    buf.extend_from_slice(&req_id.to_le_bytes());
    buf.push(if ok { 1 } else { 0 });
    buf.extend_from_slice(&new_balance.to_le_bytes());
    let mb = message.as_bytes();
    let mlen = mb.len().min(255);
    buf.push(mlen as u8);
    buf.extend_from_slice(&mb[..mlen]);
}

/// Decodes a `PKT_SHOP_SELL_RES` payload; wire layout matches `PKT_SHOP_BUY_RES`.
pub fn decode_shop_sell_res(payload: &[u8]) -> Option<(u32, bool, i64, String)> {
    decode_shop_buy_res(payload)
}

pub fn encode_shop_sync_req(buf: &mut Vec<u8>, page: u8) {
    write_header(buf, PKT_SHOP_SYNC_REQ);
    buf.push(page);
}

pub fn encode_shop_sync_res(
    buf: &mut Vec<u8>,
    balance: i64,
    page: u8,
    total_pages: u8,
    items: &[ShopSyncItem],
) {
    write_header(buf, PKT_SHOP_SYNC_RES);
    buf.extend_from_slice(&balance.to_le_bytes());
    buf.push(page);
    buf.push(total_pages);
    buf.push(items.len().min(255) as u8);
    for it in items {
        buf.extend_from_slice(&it.item_id_num.to_le_bytes());
        let kb = it.item_key.as_bytes();
        let klen = kb.len().min(255);
        buf.push(klen as u8);
        buf.extend_from_slice(&kb[..klen]);
        let nb = it.display_name.as_bytes();
        let nlen = nb.len().min(255);
        buf.push(nlen as u8);
        buf.extend_from_slice(&nb[..nlen]);
        let cb = it.category.as_bytes();
        let clen = cb.len().min(255);
        buf.push(clen as u8);
        buf.extend_from_slice(&cb[..clen]);
        buf.extend_from_slice(&it.qty.to_le_bytes());
        buf.extend_from_slice(&it.price.to_le_bytes());
    }
}

/// Decodes a `PKT_SHOP_SYNC_RES` payload (bytes after the 5-byte PV01 header).
/// Returns `(balance, page, total_pages, items)` or `None` on truncation.
pub fn decode_shop_sync_res(payload: &[u8]) -> Option<(i64, u8, u8, Vec<ShopSyncItem>)> {
    if payload.len() < 11 {
        return None;
    }
    let balance = i64::from_le_bytes([
        payload[0], payload[1], payload[2], payload[3], payload[4], payload[5], payload[6], payload[7],
    ]);
    let page = payload[8];
    let total_pages = payload[9];
    let count = payload[10] as usize;
    let mut off = 11usize;
    let mut items = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        if off + 2 > payload.len() {
            return None;
        }
        let item_id_num = u16::from_le_bytes([payload[off], payload[off + 1]]);
        off += 2;
        let read_str = |off: &mut usize| -> Option<String> {
            if *off >= payload.len() {
                return None;
            }
            let len = payload[*off] as usize;
            *off += 1;
            if *off + len > payload.len() {
                return None;
            }
            let s = String::from_utf8_lossy(&payload[*off..*off + len]).into_owned();
            *off += len;
            Some(s)
        };
        let item_key = read_str(&mut off)?;
        let display_name = read_str(&mut off)?;
        let category = read_str(&mut off)?;
        if off + 6 > payload.len() {
            return None;
        }
        let qty = u16::from_le_bytes([payload[off], payload[off + 1]]);
        let price = u32::from_le_bytes([payload[off + 2], payload[off + 3], payload[off + 4], payload[off + 5]]);
        off += 6;
        items.push(ShopSyncItem { item_id_num, item_key, display_name, category, qty, price });
    }
    Some((balance, page, total_pages, items))
}

pub fn encode_shop_buy_req(buf: &mut Vec<u8>, req_id: u32, item_id_num: u16) {
    write_header(buf, PKT_SHOP_BUY_REQ);
    buf.extend_from_slice(&req_id.to_le_bytes());
    buf.extend_from_slice(&item_id_num.to_le_bytes());
}

pub fn encode_shop_buy_res(buf: &mut Vec<u8>, req_id: u32, ok: bool, new_balance: i64, message: &str) {
    write_header(buf, PKT_SHOP_BUY_RES);
    buf.extend_from_slice(&req_id.to_le_bytes());
    buf.push(if ok { 1 } else { 0 });
    buf.extend_from_slice(&new_balance.to_le_bytes());
    let mb = message.as_bytes();
    let mlen = mb.len().min(255);
    buf.push(mlen as u8);
    buf.extend_from_slice(&mb[..mlen]);
}

/// Decodes a `PKT_SHOP_BUY_RES` payload (bytes after the 5-byte PV01 header).
/// Returns `(req_id, ok, new_balance, message)` or `None` on truncation.
pub fn decode_shop_buy_res(payload: &[u8]) -> Option<(u32, bool, i64, String)> {
    if payload.len() < 14 {
        return None;
    }
    let req_id = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let ok = payload[4] != 0;
    let new_balance = i64::from_le_bytes([
        payload[5], payload[6], payload[7], payload[8], payload[9], payload[10], payload[11], payload[12],
    ]);
    let mlen = payload[13] as usize;
    if payload.len() < 14 + mlen {
        return None;
    }
    let message = String::from_utf8_lossy(&payload[14..14 + mlen]).into_owned();
    Some((req_id, ok, new_balance, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_and_audio_down_roundtrip() {
        let mut buf = Vec::new();
        encode_audio_down(&mut buf, 42, 0.5, -0.5, 12.0, FLAG_TEAM, "DON_GAMER", &[1, 2, 3, 4]);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_AUDIO_DOWN);
        assert_eq!(u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]), 42);
        assert_eq!(rest[7], FLAG_TEAM);
        assert_eq!(rest[8], 9);
        assert_eq!(&rest[9..18], b"DON_GAMER");
        let alen = u16::from_le_bytes([rest[18], rest[19]]) as usize;
        assert_eq!(alen, 4);
        assert_eq!(&rest[20..24], &[1, 2, 3, 4]);
    }

    #[test]
    fn shop_packet_ids_are_additive_and_distinct() {
        // Frozen v1.6.0 IDs must not collide with the new shop range.
        let frozen = [
            PKT_PAIR_REQ, PKT_PAIR_OK, PKT_AUTH, PKT_AUTH_OK, PKT_AUDIO_UP, PKT_AUDIO_DOWN,
            PKT_CODEC_CAPS, PKT_TEAM_SET, PKT_TEAM_INVITE, PKT_TEAM_RESPOND, PKT_TEAM_EVENT,
            PKT_TEAM_MANAGE, PKT_ADMIN_CMD, PKT_PING, PKT_ROSTER, PKT_POS, PKT_ERROR,
        ];
        for id in [
            PKT_SHOP_SYNC_REQ, PKT_SHOP_SYNC_RES, PKT_SHOP_BUY_REQ, PKT_SHOP_BUY_RES,
            PKT_SHOP_SYNC_V2_REQ, PKT_SHOP_SYNC_V2_RES, PKT_SHOP_SELL_REQ, PKT_SHOP_SELL_RES,
        ] {
            assert!(!frozen.contains(&id), "shop packet {:#x} collides with a frozen packet", id);
            assert!((0x60..=0x67).contains(&id));
        }
    }

    #[test]
    fn codec_caps_and_opus_flags_roundtrip() {
        assert_eq!(FLAG_MEGAPHONE & CODEC_FLAG_MASK, 0);
        assert_eq!(FLAG_TEAM & CODEC_FLAG_MASK, 0);
        assert_eq!(CODEC_FLAG_MASK, FLAG_OPUS | FLAG_OPUS_24K);

        let mut buf = Vec::new();
        encode_codec_caps_req(&mut buf, CAP_OPUS_16K | CAP_INBAND_FEC | CAP_DTX);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_CODEC_CAPS);
        assert_eq!(rest, &[CAP_ADPCM_16K | CAP_OPUS_16K | CAP_INBAND_FEC | CAP_DTX]);

        encode_codec_caps_res(&mut buf, CAPS_OPUS_FULL, CAP_ADPCM_16K | CAP_OPUS_16K);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_CODEC_CAPS);
        assert_eq!(
            decode_codec_caps_res(rest),
            Some((CAPS_OPUS_FULL, CAP_ADPCM_16K | CAP_OPUS_16K))
        );
        assert_eq!(decode_codec_caps_res(&[CAP_OPUS_16K]), None);
    }

    #[test]
    fn shop_sync_and_buy_roundtrip() {
        let items = vec![
            ShopSyncItem {
                item_id_num: 1,
                item_key: "golden_apple".into(),
                display_name: "Golden Apple".into(),
                category: "Food".into(),
                qty: 4,
                price: 40,
            },
            ShopSyncItem {
                item_id_num: 10,
                item_key: "totem_of_undying".into(),
                display_name: "Totem of Undying".into(),
                category: "Combat".into(),
                qty: 1,
                price: 500,
            },
        ];
        let mut buf = Vec::new();
        encode_shop_sync_res(&mut buf, 1234, 0, 1, &items);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_SHOP_SYNC_RES);
        let (balance, page, total, decoded) = decode_shop_sync_res(rest).unwrap();
        assert_eq!(balance, 1234);
        assert_eq!(page, 0);
        assert_eq!(total, 1);
        assert_eq!(decoded, items);

        let mut buf = Vec::new();
        encode_shop_buy_req(&mut buf, 77, 10);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_SHOP_BUY_REQ);
        assert_eq!(rest.len(), 6);
        assert_eq!(u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]), 77);
        assert_eq!(u16::from_le_bytes([rest[4], rest[5]]), 10);

        let mut buf = Vec::new();
        encode_shop_buy_res(&mut buf, 77, true, 734, "Bought 1x Totem of Undying!");
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_SHOP_BUY_RES);
        let (req_id, ok, bal, msg) = decode_shop_buy_res(rest).unwrap();
        assert_eq!(req_id, 77);
        assert!(ok);
        assert_eq!(bal, 734);
        assert_eq!(msg, "Bought 1x Totem of Undying!");

        let mut buf = Vec::new();
        encode_shop_sync_req(&mut buf, 2);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_SHOP_SYNC_REQ);
        assert_eq!(rest, &[2u8]);
    }

    #[test]
    fn shop_v2_sync_and_sell_roundtrip() {
        let items = vec![
            ShopSyncItemV2 {
                item_id_num: 3,
                item_key: "diamond".into(),
                display_name: "Diamond".into(),
                category: "Minerals".into(),
                qty: 2,
                buy_price: 250,
                sell_price: 80,
            },
            ShopSyncItemV2 {
                item_id_num: 11,
                item_key: "cobblestone".into(),
                display_name: "Cobblestone".into(),
                category: "Blocks".into(),
                qty: 64,
                buy_price: 0, // sell-only
                sell_price: 5,
            },
        ];
        let mut buf = Vec::new();
        encode_shop_sync_v2_res(&mut buf, 500, 0, 1, &items);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_SHOP_SYNC_V2_RES);
        let (balance, page, total, decoded) = decode_shop_sync_v2_res(rest).unwrap();
        assert_eq!((balance, page, total), (500, 0, 1));
        assert_eq!(decoded, items);

        let mut buf = Vec::new();
        encode_shop_sell_req(&mut buf, 9, 3);
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_SHOP_SELL_REQ);
        assert_eq!(rest.len(), 6);

        let mut buf = Vec::new();
        encode_shop_sell_res(&mut buf, 9, true, 580, "Sold 2x Diamond (+80 Coins)!");
        let (pkt, rest) = parse_header(&buf).unwrap();
        assert_eq!(pkt, PKT_SHOP_SELL_RES);
        let (req_id, ok, bal, msg) = decode_shop_sell_res(rest).unwrap();
        assert_eq!((req_id, ok, bal), (9, true, 580));
        assert_eq!(msg, "Sold 2x Diamond (+80 Coins)!");

        // Truncated v2 payloads are rejected.
        assert!(decode_shop_sync_v2_res(&[1, 2]).is_none());
        let mut truncated = encode_shop_sync_v2_res_buffer(&items);
        truncated[10] = 5;
        assert!(decode_shop_sync_v2_res(&truncated).is_none());
    }

    fn encode_shop_sync_v2_res_buffer(items: &[ShopSyncItemV2]) -> Vec<u8> {
        let mut buf = Vec::new();
        encode_shop_sync_v2_res(&mut buf, 0, 0, 1, items);
        let (_, rest) = parse_header(&buf).unwrap();
        rest.to_vec()
    }

    #[test]
    fn shop_decoders_reject_truncated_payloads() {
        assert!(decode_shop_sync_res(&[1, 2, 3]).is_none());
        assert!(decode_shop_buy_res(&[1, 2, 3]).is_none());
        // Sync header claims 2 items but only carries 1.
        let items = vec![ShopSyncItem {
            item_id_num: 1,
            item_key: "torch".into(),
            display_name: "Torch".into(),
            category: "Misc".into(),
            qty: 64,
            price: 20,
        }];
        let mut buf = Vec::new();
        encode_shop_sync_res(&mut buf, 0, 0, 1, &items);
        let (_, rest) = parse_header(&buf).unwrap();
        let mut truncated = rest.to_vec();
        truncated[10] = 2;
        assert!(decode_shop_sync_res(&truncated).is_none());
    }
}

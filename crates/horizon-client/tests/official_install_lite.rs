use horizon_client::official_install::{
    LazyAssetQueue, is_lite_essential_asset, parse_asset_index_entries,
    plan_missing_or_corrupt_assets, set_auto_download_missing_assets,
};
use sha1::{Digest, Sha1};
use std::collections::HashSet;
use std::fs;

struct TempDir(std::path::PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "freedom-lite-test-{tag}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn lite_asset_filter_skips_music_and_extra_langs() {
    let mock_index = serde_json::json!({
        "objects": {
            "minecraft/sounds/music/game/calm1.ogg": {
                "hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 2500000
            },
            "minecraft/sounds/records/cat.ogg": {
                "hash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "size": 3100000
            },
            "minecraft/lang/fr_fr.json": {
                "hash": "cccccccccccccccccccccccccccccccccccccccc",
                "size": 450000
            },
            "minecraft/lang/bn_bd.json": {
                "hash": "dddddddddddddddddddddddddddddddddddddddd",
                "size": 520000
            },
            "minecraft/sounds/dig/stone1.ogg": {
                "hash": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                "size": 12000
            }
        }
    });
    let entries = parse_asset_index_entries(&mock_index).unwrap();
    let included: HashSet<&str> = entries
        .iter()
        .filter(|e| is_lite_essential_asset(&e.name))
        .map(|e| e.name.as_str())
        .collect();

    assert!(!included.contains("minecraft/sounds/music/game/calm1.ogg"));
    assert!(!included.contains("minecraft/sounds/records/cat.ogg"));
    assert!(!included.contains("minecraft/lang/fr_fr.json"));

    assert!(included.contains("minecraft/lang/bn_bd.json"));
    assert!(included.contains("minecraft/sounds/dig/stone1.ogg"));
    assert_eq!(included.len(), 2);
}

#[test]
fn missing_or_corrupt_asset_triggers_targeted_redownload() {
    let tmp = TempDir::new("selfheal");
    let assets_root = tmp.0.join("assets");
    fs::create_dir_all(assets_root.join("minecraft/sounds/dig")).unwrap();
    fs::create_dir_all(assets_root.join("minecraft/lang")).unwrap();

    let stone_bytes = b"OggS-valid-stone-sfx";
    let bn_bytes = br#"{"menu.play":"Play"}"#;
    let stone_hash = format!("{:x}", Sha1::digest(stone_bytes));
    let bn_hash = format!("{:x}", Sha1::digest(bn_bytes));
    let music_hash = "1111111111111111111111111111111111111111".to_string();

    fs::write(assets_root.join("minecraft/sounds/dig/stone1.ogg"), stone_bytes).unwrap();
    fs::write(assets_root.join("minecraft/lang/bn_bd.json"), bn_bytes).unwrap();

    let mock_index = serde_json::json!({
        "objects": {
            "minecraft/sounds/dig/stone1.ogg": {
                "hash": stone_hash,
                "size": stone_bytes.len() as u64
            },
            "minecraft/lang/bn_bd.json": {
                "hash": bn_hash,
                "size": bn_bytes.len() as u64
            },
            "minecraft/sounds/music/game/calm1.ogg": {
                "hash": music_hash,
                "size": 1234567u64
            }
        }
    });
    let entries = parse_asset_index_entries(&mock_index).unwrap();

    // 1. Intact directory -> 0 files queued
    assert_eq!(
        plan_missing_or_corrupt_assets(&assets_root, &entries, true, true).len(),
        0
    );

    // 2. Corrupt 1 essential file -> queues ONLY that 1 file (count == 1)
    fs::write(
        assets_root.join("minecraft/sounds/dig/stone1.ogg"),
        b"CORRUPTED_BYTES",
    )
    .unwrap();
    let corrupt_plan = plan_missing_or_corrupt_assets(&assets_root, &entries, true, true);
    assert_eq!(corrupt_plan.len(), 1);
    assert_eq!(corrupt_plan[0].name, "minecraft/sounds/dig/stone1.ogg");

    // 3. Restore stone1.ogg and delete bn_bd.json -> queues ONLY bn_bd.json (count == 1)
    fs::write(assets_root.join("minecraft/sounds/dig/stone1.ogg"), stone_bytes).unwrap();
    fs::remove_file(assets_root.join("minecraft/lang/bn_bd.json")).unwrap();
    let missing_plan = plan_missing_or_corrupt_assets(&assets_root, &entries, true, true);
    assert_eq!(missing_plan.len(), 1);
    assert_eq!(missing_plan[0].name, "minecraft/lang/bn_bd.json");

    // 4. Requesting skipped sounds/music/... returns gracefully & enqueues exact hash once
    set_auto_download_missing_assets(true);
    let mut lazy_q = LazyAssetQueue::from_index(assets_root, &mock_index).unwrap();
    let first = lazy_q.enqueue("minecraft/sounds/music/game/calm1.ogg");
    assert!(first.is_some());
    let (queued_hash, queued_size, _target) = first.unwrap();
    assert_eq!(queued_hash, music_hash);
    assert_eq!(queued_size, 1234567);

    // Duplicate request in same session is deduplicated (returns None)
    assert!(lazy_q.enqueue("minecraft/sounds/music/game/calm1.ogg").is_none());
}

#[test]
fn upgrade_from_v113_legacy_markers_and_malformed_index_never_panics() {
    let tmp = TempDir::new("upgrade_v113");
    let home = &tmp.0;
    let ver_root = home
        .join(".local/horizon-client")
        .join(horizon_core::VANILLA_VERSION);
    fs::create_dir_all(&ver_root).unwrap();

    // Simulate an existing v1.1.3 installation with legacy marker files and NO asset-index.json
    fs::write(ver_root.join("horizon-resources.json"), b"{}").unwrap();
    fs::write(ver_root.join("android-downloads-v2.json"), b"legacy-v113").unwrap();
    fs::write(ver_root.join("audio-complete.json"), b"{}").unwrap();

    // Startup self-heal must succeed gracefully with 0 downloads when asset-index.json is absent
    let repaired = horizon_client::official_install::repair_missing_assets(home, false, |_, _| {});
    assert_eq!(repaired.unwrap(), 0);

    // Corrupt / legacy-schema asset-index.json must NEVER panic or abort Play
    fs::write(ver_root.join("asset-index.json"), b"{not-valid-json").unwrap();
    let repaired_bad_json =
        horizon_client::official_install::repair_missing_assets(home, false, |_, _| {});
    assert_eq!(repaired_bad_json.unwrap(), 0);

    // Malformed short/empty hashes in asset-index.json must be safely skipped (zero slice panic)
    let malformed = serde_json::json!({
        "objects": {
            "minecraft/sounds/bad_empty.ogg": { "hash": "", "size": 10 },
            "minecraft/sounds/bad_short.ogg": { "hash": "a", "size": 10 },
            "../escape.ogg": { "hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "size": 10 },
            "minecraft/sounds/good.ogg": { "hash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "size": 42 }
        }
    });
    let entries = parse_asset_index_entries(&malformed).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "minecraft/sounds/good.ogg");

    // Requesting a lazy asset when fetcher is uninitialized or with a short/unknown name never panics
    assert!(!horizon_client::official_install::request_lazy_asset(""));
    assert!(!horizon_client::official_install::request_lazy_asset("minecraft/sounds/nonexistent.ogg"));
}

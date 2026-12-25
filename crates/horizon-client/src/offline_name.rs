//! The offline player name, when neither `--name`, `HORIZON_PLAYER_NAME` nor a
//! signed-in account gives one. The Freedom launcher's entered name
//! (`FREEDOM_USERNAME`, exported by the Android activity from its username
//! pref before the game starts) outranks the kept name below, so the name the
//! player typed in the launcher is the in-game profile name instead of a
//! random `PlayerXXXXX`. Vanilla's client defaults `--username` to
//! `"Player" + System.currentTimeMillis() % 1000` (net.minecraft.client.main.Main)
//! and the official launcher always passes the account's name, so two players
//! rarely share one. Horizon used plain `Player` for everyone, which is also
//! the LAN host's own profile: every guest got the host's offline UUID and was
//! refused with "You logged in from another location". The generated name is
//! kept in `horizon-player.txt` next to `options.txt` so the same player gets
//! the same offline UUID (and inventory on a friend's world) every time.
use std::{fs, path::Path};

pub const FILE: &str = "horizon-player.txt";
const KEY: &str = "name:";

/// StringUtil.isValidPlayerName, plus not empty (the login screen sends at least one character).
pub fn is_valid(name: &str) -> bool {
    crate::lan::conn::valid_name(name)
}

/// `Player` and five digits (vanilla's default has three: one shared name in a
/// thousand pairs is too many for a game that keeps it).
pub fn generate(seed: u64) -> String {
    format!("Player{:05}", seed % 100_000)
}

/// Trimmed launcher name, kept only when it passes the same validation as a
/// kept name (no silent truncation here; callers that accept longer text
/// truncate before handing it over).
fn clean_launcher_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    is_valid(name).then(|| name.to_owned())
}

/// The launcher-provided username, when the launcher gave one this run:
/// `FREEDOM_USERNAME` first (the Android activity exports its pref there
/// before the game starts), then the username the Freedom bridge recorded
/// (set from the joined profile; empty before the first join), then
/// `HORIZON_PLAYER_NAME`.
pub fn launcher_username() -> Option<String> {
    std::env::var("FREEDOM_USERNAME")
        .ok()
        .and_then(|v| clean_launcher_name(&v))
        .or_else(|| clean_launcher_name(&crate::freedom_bridge::current_username()))
        .or_else(|| {
            std::env::var("HORIZON_PLAYER_NAME")
                .ok()
                .and_then(|v| clean_launcher_name(&v))
        })
}

/// A launcher name outranks the kept name; the kept name outranks nothing.
/// `None` means neither exists and the caller generates a fallback.
fn resolve_name(saved: Option<String>, launcher: Option<String>) -> Option<String> {
    launcher.or(saved)
}

/// The name kept in `dir`, created on first use. A valid launcher-provided
/// username (see [`launcher_username`]) wins over the kept name — including a
/// stale generated `PlayerXXXXX` left by a run that had no launcher name —
/// and is persisted, so later runs without the env still play as that name.
/// The generated fallback is used only when neither is available. A file
/// that can't be written still yields a name for this run.
pub fn load_or_create(dir: &Path) -> String {
    load_or_create_with(dir, launcher_username())
}

fn load_or_create_with(dir: &Path, launcher: Option<String>) -> String {
    let path = dir.join(FILE);
    let saved = fs::read_to_string(&path).ok().and_then(|text| parse(&text));
    let launcher = launcher.and_then(|v| clean_launcher_name(&v));
    let name = resolve_name(saved.clone(), launcher).unwrap_or_else(|| generate(seed()));
    if saved.as_deref() != Some(name.as_str())
        && let Err(e) = fs::write(&path, format!("{KEY}{name}\n"))
    {
        log::warn!(
            "Horizon: could not keep the player name in {}: {e}",
            path.display()
        );
    }
    name
}

fn parse(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim_end_matches('\r').strip_prefix(KEY))
        .filter(|name| is_valid(name))
        .map(str::to_owned)
}

fn seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // Two players starting the game in the same millisecond still differ.
    let mut x = nanos ^ u64::from(std::process::id()).rotate_left(32);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^ (x >> 33)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "horizon-offline-name-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn generated_names_are_valid_and_never_the_hosts_profile() {
        for seed in [0, 7, 99_999, 100_000, u64::MAX] {
            let name = generate(seed);
            assert!(is_valid(&name), "{name}");
            // The LAN host's own profile (game/chat.rs PLAYER_NAME).
            assert_ne!(name, "Player");
            assert_eq!(name.len(), 11);
        }
        assert_eq!(generate(42), "Player00042");
    }

    #[test]
    fn the_name_is_kept_and_reused() {
        let d = dir("kept");
        let first = load_or_create(&d);
        assert_eq!(
            fs::read_to_string(d.join(FILE)).unwrap(),
            format!("name:{first}\n")
        );
        assert_eq!(load_or_create(&d), first);
        // An edited name is used as it is.
        fs::write(d.join(FILE), "name:Alex_2\r\n").unwrap();
        assert_eq!(load_or_create(&d), "Alex_2");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn invalid_names_are_replaced() {
        for text in [
            "",
            "name:",
            "name:has space",
            "name:ThisNameIsTooLong17",
            "name:été",
        ] {
            let d = dir("invalid");
            fs::write(d.join(FILE), text).unwrap();
            let name = load_or_create(&d);
            assert!(
                name.starts_with("Player") && is_valid(&name),
                "{text:?} -> {name}"
            );
            assert_eq!(load_or_create(&d), name);
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn launcher_names_are_trimmed_and_validated() {
        assert_eq!(
            clean_launcher_name("  Steve_1  ").as_deref(),
            Some("Steve_1")
        );
        for raw in ["", "   ", "has space", "ThisNameIsTooLong17", "été"] {
            assert_eq!(clean_launcher_name(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn a_launcher_name_replaces_a_stale_generated_name_and_is_kept() {
        let d = dir("launcher-stale");
        // A run with no launcher name left a generated fallback behind.
        fs::write(d.join(FILE), "name:Player00042\n").unwrap();
        let name = load_or_create_with(&d, Some("Steve_1".into()));
        assert_eq!(name, "Steve_1");
        assert_eq!(fs::read_to_string(d.join(FILE)).unwrap(), "name:Steve_1\n");
        // Later runs without the launcher env keep playing as Steve_1.
        assert_eq!(load_or_create_with(&d, None), "Steve_1");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_launcher_name_is_used_on_first_run_and_wins_over_the_kept_name() {
        let d = dir("launcher-first");
        assert_eq!(load_or_create_with(&d, Some("Alex".into())), "Alex");
        assert_eq!(fs::read_to_string(d.join(FILE)).unwrap(), "name:Alex\n");
        // The player changed their name in the launcher: the new entry wins.
        assert_eq!(load_or_create_with(&d, Some("NewName".into())), "NewName");
        assert_eq!(fs::read_to_string(d.join(FILE)).unwrap(), "name:NewName\n");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_invalid_launcher_name_falls_back_to_the_kept_name() {
        let d = dir("launcher-invalid");
        fs::write(d.join(FILE), "name:Alex_2\n").unwrap();
        assert_eq!(load_or_create_with(&d, Some("has space".into())), "Alex_2");
        assert_eq!(fs::read_to_string(d.join(FILE)).unwrap(), "name:Alex_2\n");
        let _ = fs::remove_dir_all(&d);
    }
}

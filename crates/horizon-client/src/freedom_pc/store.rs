//! In-app content store for the PC launcher: Modrinth (mods, resource packs,
//! shaders, modpacks) and the official Horizon registry. Downloads run on a
//! worker thread and every file is checked against its published SHA-1 and
//! SHA-512 before it is installed into the active instance.
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::Sha512;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MODRINTH: &str = "https://api.modrinth.com/v2";
const MAX_DOWNLOAD: u64 = 256 << 20;
const RECORDS: &str = "store-installed.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Modrinth,
    Horizon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Mod,
    ResourcePack,
    Shader,
    Modpack,
}

impl Kind {
    pub fn project_type(self) -> &'static str {
        match self {
            Kind::Mod => "mod",
            Kind::ResourcePack => "resourcepack",
            Kind::Shader => "shader",
            Kind::Modpack => "modpack",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Mod => "Mods",
            Kind::ResourcePack => "Resource Packs",
            Kind::Shader => "Shaders",
            Kind::Modpack => "Modpacks",
        }
    }
    pub const ALL: [Kind; 4] = [Kind::Mod, Kind::ResourcePack, Kind::Shader, Kind::Modpack];
}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub description: String,
    pub icon_url: String,
    pub kind: Kind,
    pub source: Source,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstalledRecord {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub version: String,
    pub path: String,
    #[serde(default)]
    pub source: String,
}

#[derive(Default, Serialize, Deserialize)]
struct RecordFile {
    #[serde(default)]
    projects: BTreeMap<String, InstalledRecord>,
}

fn records_path(home: &Path) -> PathBuf {
    home.join(RECORDS)
}

pub fn installed_records(home: &Path) -> Vec<InstalledRecord> {
    let mut v: Vec<_> = fs::read_to_string(records_path(home))
        .ok()
        .and_then(|s| serde_json::from_str::<RecordFile>(&s).ok())
        .map(|f| f.projects.into_values().collect())
        .unwrap_or_default();
    v.retain(|r| {
        let p = home.join(&r.path);
        p.exists()
    });
    v.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    v
}

fn save_record(home: &Path, rec: InstalledRecord) {
    let mut f: RecordFile = fs::read_to_string(records_path(home))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    f.projects.insert(rec.id.clone(), rec);
    if let Ok(s) = serde_json::to_string_pretty(&f) {
        let _ = fs::write(records_path(home), s);
    }
}

fn remove_record(home: &Path, id: &str) {
    let mut f: RecordFile = fs::read_to_string(records_path(home))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    f.projects.remove(id);
    if let Ok(s) = serde_json::to_string_pretty(&f) {
        let _ = fs::write(records_path(home), s);
    }
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(60))
        .user_agent("FreedomSMP-Launcher/3.0.21 (PC)")
        .build()
}

fn get_json(url: &str) -> Result<serde_json::Value, String> {
    let resp = agent().get(url).call().map_err(|e| e.to_string())?;
    let mut body = String::new();
    resp.into_reader()
        .take(8 << 20)
        .read_to_string(&mut body)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

fn parse_project(v: &serde_json::Value, source: Source, fallback: Option<Kind>) -> Option<Project> {
    let id = v["project_id"].as_str().or_else(|| v["id"].as_str())?.to_owned();
    let kind = match v["project_type"].as_str() {
        Some("mod") => Kind::Mod,
        Some("resourcepack") => Kind::ResourcePack,
        Some("shader") => Kind::Shader,
        Some("modpack") => Kind::Modpack,
        _ => fallback?,
    };
    Some(Project {
        id,
        title: v["title"].as_str().unwrap_or("Untitled").to_owned(),
        description: v["description"].as_str().unwrap_or("").to_owned(),
        icon_url: v["icon_url"].as_str().unwrap_or("").to_owned(),
        kind,
        source,
    })
}

pub fn horizon_projects(kind: Kind) -> Vec<Project> {
    match kind {
        Kind::Shader => horizon_shader_api::BUILTIN_SHADERS
            .iter()
            .map(|(id, title, desc, _)| Project {
                id: (*id).to_owned(),
                title: (*title).to_owned(),
                description: (*desc).to_owned(),
                icon_url: String::new(),
                kind: Kind::Shader,
                source: Source::Horizon,
            })
            .collect(),
        Kind::Mod => crate::freedom_pc::OFFICIAL_MODS
            .iter()
            .map(|(id, title, desc)| Project {
                id: (*id).to_owned(),
                title: (*title).to_owned(),
                description: (*desc).to_owned(),
                icon_url: String::new(),
                kind: Kind::Mod,
                source: Source::Horizon,
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn search_modrinth(kind: Kind, query: &str) -> Result<Vec<Project>, String> {
    let facets = format!(
        "[[\"project_type:{}\"]]",
        kind.project_type()
    );
    let url = format!(
        "{MODRINTH}/search?query={}&limit=18&index=downloads&facets={}",
        encode(query.trim()),
        encode(&facets)
    );
    let json = get_json(&url)?;
    Ok(json["hits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| parse_project(h, Source::Modrinth, Some(kind)))
        .collect())
}

struct Version {
    number: String,
    url: String,
    filename: String,
    sha1: Option<String>,
    sha512: Option<String>,
}

fn latest_version(project_id: &str) -> Result<Version, String> {
    let url = format!("{MODRINTH}/project/{}/version", encode(project_id));
    let list = get_json(&url)?;
    let arr = list.as_array().ok_or("No versions published")?;
    let pick = arr
        .iter()
        .find(|v| v["version_type"].as_str() == Some("release") && primary_file(v).is_some())
        .or_else(|| arr.iter().find(|v| primary_file(v).is_some()))
        .ok_or("No downloadable file for this project")?;
    let file = primary_file(pick).unwrap();
    Ok(Version {
        number: pick["version_number"].as_str().unwrap_or("?").to_owned(),
        url: file["url"].as_str().unwrap_or("").to_owned(),
        filename: file["filename"].as_str().unwrap_or("download.bin").to_owned(),
        sha1: file["hashes"]["sha1"].as_str().map(str::to_owned),
        sha512: file["hashes"]["sha512"].as_str().map(str::to_owned),
    })
}

fn primary_file(version: &serde_json::Value) -> Option<&serde_json::Value> {
    let files = version["files"].as_array()?;
    files
        .iter()
        .find(|f| f["primary"].as_bool() == Some(true))
        .or_else(|| files.first())
        .filter(|f| f["url"].as_str().is_some())
}

fn safe_filename(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download.bin");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .collect();
    if cleaned.is_empty() {
        "download.bin".to_owned()
    } else {
        cleaned
    }
}

fn download(
    url: &str,
    version: &Version,
    progress: &dyn Fn(f32),
) -> Result<Vec<u8>, String> {
    let resp = agent().get(url).call().map_err(|e| e.to_string())?;
    let total: u64 = resp
        .header("Content-Length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut out = Vec::new();
    let mut reader = resp.into_reader().take(MAX_DOWNLOAD + 1);
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() as u64 > MAX_DOWNLOAD {
            return Err("File is larger than the 256 MB safety limit".to_owned());
        }
        if total > 0 {
            progress((out.len() as f32 / total as f32).clamp(0.0, 1.0));
        }
    }
    if let Some(want) = &version.sha1 {
        let got = <Sha1 as sha1::Digest>::finalize(<Sha1 as sha1::Digest>::digest(&out));
        let got = got.iter().map(|b| format!("{b:02x}")).collect::<String>();
        if !got.eq_ignore_ascii_case(want) {
            return Err("SHA-1 check failed; download was not installed".to_owned());
        }
    }
    if let Some(want) = &version.sha512 {
        let got = <Sha512 as sha2::Digest>::finalize(<Sha512 as sha2::Digest>::digest(&out));
        let got = got.iter().map(|b| format!("{b:02x}")).collect::<String>();
        if !got.eq_ignore_ascii_case(want) {
            return Err("SHA-512 check failed; download was not installed".to_owned());
        }
    }
    Ok(out)
}

fn update_options(home: &Path, f: impl FnOnce(&mut crate::settings::Settings)) {
    let path = home.join("options.txt");
    let mut settings = crate::settings::Settings::load(&path);
    f(&mut settings);
    settings.save(&path);
}

/// Persist the picked shader pack in the PC launcher config of this instance so
/// the next Play uses it.
fn set_pc_shader_pack(home: &Path, fname: &str) {
    let path = home.join(crate::freedom_pc::CONFIG_FILE_NAME);
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "shader_pack".to_owned(),
            serde_json::Value::String(fname.to_owned()),
        );
        if let Ok(out) = serde_json::to_string_pretty(&value) {
            let _ = fs::write(&path, out);
        }
    }
}

fn install_bytes(
    home: &Path,
    project: &Project,
    version_number: &str,
    filename: &str,
    bytes: Vec<u8>,
    progress: &dyn Fn(Option<&str>, f32),
) -> Result<String, String> {
    let fname = safe_filename(filename);
    let lower = fname.to_ascii_lowercase();
    for d in ["horizon-mods", "resourcepacks", "shaderpacks", "mod-browser/downloads"] {
        fs::create_dir_all(home.join(d)).map_err(|e| e.to_string())?;
    }
    let (rel, rec_kind) = match project.kind {
        Kind::ResourcePack => {
            let rel = format!("resourcepacks/{fname}");
            fs::write(home.join(&rel), &bytes).map_err(|e| e.to_string())?;
            update_options(home, |s| {
                let id = format!("file/{fname}");
                if !s.resource_packs.contains(&id) {
                    s.resource_packs.push(id);
                }
            });
            (rel, "resourcepack".to_owned())
        }
        Kind::Shader => {
            progress(Some("Activating shader pack..."), 0.85);
            let rel = format!("shaderpacks/{fname}");
            fs::write(home.join(&rel), &bytes).map_err(|e| e.to_string())?;
            update_options(home, |s| {
                s.horizon.shader_pack = fname.clone();
            });
            set_pc_shader_pack(home, &fname);
            (rel, "shader".to_owned())
        }
        Kind::Mod | Kind::Modpack if lower.ends_with(".mrpack") || project.kind == Kind::Modpack => {
            let tmp = home.join("mod-browser/downloads").join(&fname);
            fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
            let port = |stage: &str, p: f32| progress(Some(stage), 0.75 + p * 0.2);
            let result = horizon_port_pack::android_port::port_modpack_natively(&tmp, home, &port);
            let _ = fs::remove_file(&tmp);
            let (pack, _, count) = result?;
            let rel = format!("ports/{}", pack.name);
            (rel, format!("modpack ({count} mods)"))
        }
        Kind::Mod if lower.ends_with(".jar") => {
            let tmp = home.join("mod-browser/downloads").join(&fname);
            fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
            let port = |stage: &str, p: f32| progress(Some(stage), 0.75 + p * 0.2);
            let res = horizon_port_pack::android_port::port_jar_natively(&tmp, home, &port);
            let _ = fs::remove_file(&tmp);
            let info = res?;
            let mod_id = crate::jar_transpiler::sanitize_mod_id(&info.mod_id);
            let _ = crate::jar_transpiler::install_builtin_horizon_mod(&mod_id, home);
            crate::jar_transpiler::enable_mod_in_profile(home, &mod_id);
            (
                format!("horizon-mods/{mod_id}.hmod"),
                "jar -> Horizon mod".to_owned(),
            )
        }
        Kind::Mod | Kind::Modpack => {
            let rel = format!("horizon-mods/{fname}");
            fs::write(home.join(&rel), &bytes).map_err(|e| e.to_string())?;
            let id = fname
                .trim_end_matches(".hnmod")
                .trim_end_matches(".hmod")
                .to_owned();
            crate::jar_transpiler::enable_mod_in_profile(home, &crate::jar_transpiler::sanitize_mod_id(&id));
            (rel, "mod".to_owned())
        }
    };
    save_record(
        home,
        InstalledRecord {
            id: project.id.clone(),
            title: project.title.clone(),
            kind: rec_kind,
            version: version_number.to_owned(),
            path: rel,
            source: match project.source {
                Source::Modrinth => "modrinth".to_owned(),
                Source::Horizon => "horizon".to_owned(),
            },
        },
    );
    Ok(format!("Installed {} {version_number}", project.title))
}

fn install_worker(
    home: &Path,
    project: &Project,
    progress: &dyn Fn(Option<&str>, f32),
) -> Result<String, String> {
    fs::create_dir_all(home.join("mod-browser/downloads")).map_err(|e| e.to_string())?;
    if project.source == Source::Horizon {
        match project.kind {
            Kind::Shader => {
                progress(Some("Building Horizon shader pack..."), 0.4);
                let pack = horizon_shader_api::builtin_shader_pack(&project.id)
                    .ok_or_else(|| format!("Unknown Horizon shader pack: {}", project.id))?;
                horizon_shader_api::check(&pack).map_err(|errs| {
                    errs.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
                })?;
                let bytes = pack.package().map_err(|e| e.to_string())?;
                let fname = format!("{}.hshader", project.id);
                return install_bytes(home, project, "Horizon", &fname, bytes, progress);
            }
            Kind::Mod => {
                progress(Some("Installing Horizon mod..."), 0.5);
                let info = crate::jar_transpiler::install_builtin_horizon_mod(&project.id, home)?;
                let id = crate::jar_transpiler::sanitize_mod_id(&info.id);
                crate::jar_transpiler::enable_mod_in_profile(home, &id);
                let rel = format!("horizon-native-mods/{}.hnmod", info.id);
                save_record(
                    home,
                    InstalledRecord {
                        id: project.id.clone(),
                        title: project.title.clone(),
                        kind: "mod".to_owned(),
                        version: info.version.clone(),
                        path: rel,
                        source: "horizon".to_owned(),
                    },
                );
                return Ok(format!("Installed {} {}", project.title, info.version));
            }
            _ => return Err("This Horizon item is not available".to_owned()),
        }
    }
    progress(Some("Checking latest version on Modrinth..."), 0.05);
    let version = latest_version(&project.id)?;
    progress(Some(&format!("Downloading {} {}...", project.title, version.number)), 0.1);
    let bytes = download(&version.url, &version, &|f| progress(None, 0.1 + f * 0.6))?;
    progress(Some("Verifying checksum..."), 0.72);
    install_bytes(home, project, &version.number, &version.filename, bytes, progress)
}

pub fn uninstall(home: &Path, id: &str) -> Result<String, String> {
    let recs = installed_records(home);
    let Some(rec) = recs.iter().find(|r| r.id == id) else {
        return Err("Not installed from the store".to_owned());
    };
    let path = home.join(&rec.path);
    if path.starts_with(home) && path.exists() {
        if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    remove_record(home, id);
    Ok(format!("Uninstalled {}", rec.title))
}

pub fn check_updates(home: &Path) -> Result<String, String> {
    let recs = installed_records(home);
    let mut updates = 0usize;
    for rec in &recs {
        if rec.source != "modrinth" {
            continue;
        }
        if let Ok(latest) = latest_version(&rec.id)
            && latest.number != rec.version
        {
            updates += 1;
        }
    }
    Ok(if recs.is_empty() {
        "Nothing installed from the store yet".to_owned()
    } else if updates == 0 {
        "All Modrinth items are up to date".to_owned()
    } else {
        format!("{updates} update(s) available - reinstall to update")
    })
}

enum Update {
    Search(Result<Vec<Project>, String>),
    Install(Result<String, String>),
    Status(Result<String, String>),
}

/// UI state for the store panel. Search and install run in the background.
pub struct StoreView {
    pub kind: Kind,
    pub query: String,
    pub results: Vec<Project>,
    pub loading: bool,
    pub busy: bool,
    pub status: String,
    pub progress: f32,
    pub status_is_error: bool,
    live: Arc<Mutex<(String, f32)>>,
    rx: Option<Receiver<Update>>,
}

impl StoreView {
    pub fn new() -> Self {
        Self {
            kind: Kind::Mod,
            query: String::new(),
            results: Vec::new(),
            loading: false,
            busy: false,
            status: String::new(),
            progress: 0.0,
            status_is_error: false,
            live: Arc::new(Mutex::new((String::new(), 0.0))),
            rx: None,
        }
    }

    pub fn can_act(&self) -> bool {
        !self.loading && !self.busy
    }

    pub fn search(&mut self, kind: Kind, query: String) {
        if !self.can_act() {
            return;
        }
        self.kind = kind;
        self.query = query.clone();
        self.loading = true;
        self.status = "Searching...".to_owned();
        self.status_is_error = false;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let res = if query.trim().starts_with("horizon:") || kind == Kind::Shader && query.trim().eq_ignore_ascii_case("horizon") {
                Ok(horizon_projects(kind))
            } else {
                search_modrinth(kind, &query)
            };
            let _ = tx.send(Update::Search(res));
        });
    }

    pub fn search_horizon(&mut self, kind: Kind) {
        if !self.can_act() {
            return;
        }
        self.kind = kind;
        self.results = horizon_projects(kind);
        self.status = if self.results.is_empty() {
            "Horizon has no built-in item for this category".to_owned()
        } else {
            format!("{} official Horizon item(s)", self.results.len())
        };
        self.status_is_error = false;
    }

    pub fn install(&mut self, home: &Path, project: Project) {
        if !self.can_act() {
            return;
        }
        self.busy = true;
        self.progress = 0.0;
        self.status = format!("Installing {}...", project.title);
        self.status_is_error = false;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let home = home.to_path_buf();
        let live = self.live.clone();
        *live.lock().unwrap_or_else(|e| e.into_inner()) = (String::new(), 0.0);
        std::thread::spawn(move || {
            let title = project.title.clone();
            let res = install_worker(&home, &project, &|stage, p| {
                let mut slot = live.lock().unwrap_or_else(|e| e.into_inner());
                *slot = (stage.unwrap_or(&title).to_owned(), p);
            });
            let _ = tx.send(Update::Install(res));
        });
    }

    pub fn check_updates(&mut self, home: &Path) {
        if !self.can_act() {
            return;
        }
        self.busy = true;
        self.status = "Checking installed items for updates...".to_owned();
        self.status_is_error = false;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let home = home.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(Update::Status(check_updates(&home)));
        });
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if self.busy {
            let (stage, p) = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if !stage.is_empty() && stage != self.status {
                self.status = stage;
                changed = true;
            }
            if p > self.progress {
                self.progress = p;
                changed = true;
            }
        }
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(Update::Search(res)) => {
                        self.loading = false;
                        self.rx = None;
                        changed = true;
                        match res {
                            Ok(list) => {
                                if list.is_empty() {
                                    self.status = "No results. Try another search or use Horizon.".to_owned();
                                    self.status_is_error = false;
                                } else {
                                    self.status = format!("{} result(s)", list.len());
                                    self.status_is_error = false;
                                }
                                self.results = list;
                            }
                            Err(e) => {
                                self.status = format!("Search failed: {e}");
                                self.status_is_error = true;
                            }
                        }
                        break;
                    }
                    Ok(Update::Install(res)) => {
                        self.busy = false;
                        self.rx = None;
                        changed = true;
                        match res {
                            Ok(msg) => {
                                self.status = msg;
                                self.status_is_error = false;
                                self.progress = 1.0;
                            }
                            Err(e) => {
                                self.status = format!("Install failed: {e}");
                                self.status_is_error = true;
                            }
                        }
                        break;
                    }
                    Ok(Update::Status(res)) => {
                        self.busy = false;
                        self.rx = None;
                        changed = true;
                        match res {
                            Ok(msg) => {
                                self.status = msg;
                                self.status_is_error = false;
                            }
                            Err(e) => {
                                self.status = format!("Update check failed: {e}");
                                self.status_is_error = true;
                            }
                        }
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.loading = false;
                        self.busy = false;
                        self.rx = None;
                        changed = true;
                        break;
                    }
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_cannot_escape_the_instance() {
        assert_eq!(safe_filename("../../evil.zip"), "evil.zip");
        assert_eq!(safe_filename("a/b/c.jar"), "c.jar");
        assert_eq!(safe_filename("..\\..\\x.zip"), "x.zip");
        assert_eq!(safe_filename(""), "download.bin");
    }

    #[test]
    fn horizon_lists_real_packs_only() {
        let shaders = horizon_projects(Kind::Shader);
        assert_eq!(shaders.len(), 2);
        assert!(shaders.iter().any(|p| p.id == "golden_hour"));
        assert!(shaders.iter().all(|p| !p.id.starts_with("freedom_")));
    }
}

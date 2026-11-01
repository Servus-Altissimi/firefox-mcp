use std::{
    collections::HashMap,
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde::Deserialize;
use tokio::{net::TcpStream, time::Instant};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::Error;

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The port a user's own Firefox listens on after `firefox --remote-debugging-port 9222`.
const DEFAULT_ATTACH: &str = "ws://127.0.0.1:9222";
const PORT_FILE: &str = "WebDriverBiDiServer.json";
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

// Firefox reads user.js on every start. Auto-deny the permission prompts (notifications,
// geolocation) whose doorhanger would otherwise silently block a page until dismissed by hand.
const USER_PREFS: &str = "user_pref(\"permissions.default.desktop-notification\", 2);\n\
    user_pref(\"permissions.default.geo\", 2);\n\
    user_pref(\"dom.webnotifications.enabled\", false);\n";

/// Login and session state refreshed from the live profile on every fresh launch.
const CLONE_SYNC: &[&str] = &[
    "cookies.sqlite",
    "cookies.sqlite-wal",
    "cookies.sqlite-shm",
    "key4.db",
    "logins.json",
    "cert9.db",
    "permissions.sqlite",
];
/// Top-level profile entries not worth copying into a clone: regenerable caches, runtime and lock files.
const CLONE_SKIP: &[&str] = &[
    "cache2",
    "startupCache",
    "shader-cache",
    "OfflineCache",
    "thumbnails",
    "crashes",
    "minidumps",
    "saved-telemetry-pings",
    "datareporting",
    "sessionstore-backups",
    "lock",
    ".parentlock",
    PORT_FILE,
];

/// Which Firefox profile this server launches.
#[derive(Debug, Clone)]
pub enum Profile {
    /// Launched directly: the dedicated default, or a path the user gave.
    Dir(PathBuf),
    /// A named `profiles.ini` profile, launched as a managed copy under `clone` seeded from `source`,
    /// so the agent's Firefox carries that profile's logins yet runs beside the user's own browser
    /// without Firefox's single-instance-per-profile lock clashing.
    Clone { name: String, source: PathBuf, clone: PathBuf },
}

impl Profile {
    /// The directory Firefox is launched with.
    fn dir(&self) -> &Path {
        match self {
            Profile::Dir(path) => path,
            Profile::Clone { clone, .. } => clone,
        }
    }

    /// How `status` names the profile, if it has a name.
    fn name(&self) -> Option<String> {
        match self {
            Profile::Dir(path) => profile_name(path),
            Profile::Clone { name, .. } => Some(format!("{name} (clone)")),
        }
    }
}

/// Where to find or how to start Firefox, read from the environment.
#[derive(Debug, Clone)]
pub struct Config {
    /// `FIREFOX_MCP_URL`: attach only to this endpoint.
    pub url: Option<String>,
    /// `FIREFOX_MCP_PROFILE`: profile of the Firefox this server launches.
    pub profile: Profile,
    /// `FIREFOX_MCP_HEADLESS=1`: launch without a window.
    pub headless: bool,
    /// The raw `FIREFOX_MCP_PROFILE` value, re-exported to the broker child so it resolves the same.
    spec: Option<OsString>,
}

/// How the broker reached Firefox.
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub url: String,
    pub launched: bool,
    pub dir: Option<PathBuf>,
    pub name: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self, Error> {
        let url = env::var("FIREFOX_MCP_URL").ok().filter(|u| !u.is_empty());
        if let Some(url) = &url
            && !(url.starts_with("ws://") || url.starts_with("wss://"))
        {
            return Err(Error::Connect(format!("FIREFOX_MCP_URL must be a ws:// URL, got {url}")));
        }
        let spec = env::var_os("FIREFOX_MCP_PROFILE").filter(|v| !v.is_empty());
        let profile = match &spec {
            Some(value) => resolve_profile(value)?,
            None => Profile::Dir(data_dir()?.join("firefox-mcp/profile")),
        };
        let headless = env::var("FIREFOX_MCP_HEADLESS").is_ok_and(|v| v == "1");
        Ok(Self { url, profile, headless, spec })
    }

    /// Whether a Firefox on port 9222 may stand in. Not when a profile was named: that profile's
    /// servers would otherwise share the everyday browser through brokers that each want its one session.
    fn attaches_default(&self) -> bool {
        self.spec.is_none()
    }

    /// A config that only ever attaches to `url`; the profile is never launched.
    pub fn for_url(url: String) -> Self {
        Self { url: Some(url), profile: Profile::Dir(PathBuf::new()), headless: false, spec: None }
    }

    /// Passes this configuration to a child `firefox-mcp broker` through its environment.
    pub fn export(&self, command: &mut Command) {
        match &self.url {
            Some(url) => command.env("FIREFOX_MCP_URL", url),
            None => command.env_remove("FIREFOX_MCP_URL"),
        };
        match &self.spec {
            Some(value) => command.env("FIREFOX_MCP_PROFILE", value),
            None => command.env_remove("FIREFOX_MCP_PROFILE"),
        };
        command.env("FIREFOX_MCP_HEADLESS", if self.headless { "1" } else { "0" });
    }

    /// The broker's unix socket; one broker per target so differently configured servers do not share.
    pub fn socket(&self) -> PathBuf {
        let target = match &self.url {
            Some(url) => format!("url {url}"),
            None => format!("profile {} {}", self.profile.dir().display(), self.headless),
        };
        let dir = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(env::temp_dir);
        dir.join(format!("firefox-mcp-{:016x}.sock", fnv(&target)))
    }
}

fn data_dir() -> Result<PathBuf, Error> {
    if let Some(dir) = env::var_os("XDG_DATA_HOME") {
        return Ok(PathBuf::from(dir));
    }
    let home = env::var_os("HOME").ok_or_else(|| Error::Connect("neither XDG_DATA_HOME nor HOME is set".into()))?;
    Ok(PathBuf::from(home).join(".local/share"))
}

/// `FIREFOX_MCP_PROFILE` is a `profiles.ini` name (the "work" in Firefox's own profile manager), driven
/// through a managed copy; anything else is taken as a path and launched directly.
fn resolve_profile(value: &OsStr) -> Result<Profile, Error> {
    let text = value.to_string_lossy();
    match profiles().into_iter().find(|(name, _)| name == text.as_ref()) {
        Some((name, source)) => {
            let clone = data_dir()?.join("firefox-mcp/clones").join(&name);
            Ok(Profile::Clone { name, source, clone })
        }
        None => Ok(Profile::Dir(PathBuf::from(value))),
    }
}

/// The `profiles.ini` name for a resolved profile directory, if Firefox knows it by one.
pub fn profile_name(path: &Path) -> Option<String> {
    profiles().into_iter().find(|(_, p)| p == path).map(|(name, _)| name)
}

/// Every profile Firefox's own `profiles.ini` lists, as (Name, absolute Path).
fn profiles() -> Vec<(String, PathBuf)> {
    let Some(home) = env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let xdg_config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    // Linux keeps profiles.ini under XDG_CONFIG_HOME since Firefox 67; older installs still use ~/.mozilla.
    [xdg_config.join("mozilla/firefox"), home.join(".mozilla/firefox")]
        .into_iter()
        .find_map(|dir| std::fs::read_to_string(dir.join("profiles.ini")).ok().map(|text| (dir, text)))
        .map(|(dir, text)| {
            ini_sections(&text)
                .into_iter()
                .filter_map(|section| {
                    let name = (*section.get("Name")?).to_string();
                    let path = *section.get("Path")?;
                    let absolute =
                        if section.get("IsRelative") == Some(&"0") { PathBuf::from(path) } else { dir.join(path) };
                    Some((name, absolute))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `key=value` lines grouped by the `[Section]` header they fall under, in a Windows-INI file.
fn ini_sections(text: &str) -> Vec<HashMap<&str, &str>> {
    let mut sections = Vec::new();
    let mut current = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            if !current.is_empty() {
                sections.push(std::mem::take(&mut current));
            }
        } else if let Some((key, value)) = line.split_once('=') {
            current.insert(key.trim(), value.trim());
        }
    }
    if !current.is_empty() {
        sections.push(current);
    }
    sections
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3))
}

/// Opens a BiDi socket: the configured URL, else a Firefox on port 9222 when no profile was named, else
/// this server's own Firefox (reused if running, launched if not).
pub async fn open(config: &Config) -> Result<(Endpoint, Socket), Error> {
    if let Some(url) = &config.url {
        let socket = connect(url).await?;
        return Ok((Endpoint { url: url.clone(), launched: false, dir: None, name: None }, socket));
    }
    if config.attaches_default()
        && let Ok(socket) = connect(DEFAULT_ATTACH).await
    {
        return Ok((Endpoint { url: DEFAULT_ATTACH.into(), launched: false, dir: None, name: None }, socket));
    }
    let dir = config.profile.dir();
    let endpoint =
        |url: String| Endpoint { url, launched: true, dir: Some(dir.to_path_buf()), name: config.profile.name() };
    // Reuse a Firefox already on this profile before touching the clone's files underneath it.
    if let Some(url) = running(dir)
        && let Ok(socket) = connect(&url).await
    {
        return Ok((endpoint(url), socket));
    }
    if let Profile::Clone { source, clone, .. } = &config.profile {
        seed(source, clone)?;
    }
    let url = launch(dir, config.headless).await?;
    let socket = connect(&url).await?;
    Ok((endpoint(url), socket))
}

/// Prepares the managed copy of a named profile: a full seed the first time, then a refresh of just the
/// login files when the source Firefox is closed (a live source could be copied mid-write).
fn seed(source: &Path, clone: &Path) -> Result<(), Error> {
    if !clone.exists() {
        return first_copy(source, clone).map_err(|e| Error::Connect(format!("seed profile {}: {e}", clone.display())));
    }
    if in_use(source) {
        return Ok(());
    }
    for file in CLONE_SYNC {
        let (from, to) = (source.join(file), clone.join(file));
        if from.exists() {
            std::fs::copy(&from, &to).map_err(|e| Error::Connect(format!("refresh {}: {e}", to.display())))?;
        } else {
            // Gone from the source (e.g. a checkpointed -wal) means a stale copy must go too, or it corrupts the db.
            let _ = std::fs::remove_file(&to);
        }
    }
    Ok(())
}

/// Copies under another name first, so a copy that failed halfway is never taken for a finished one.
fn first_copy(source: &Path, clone: &Path) -> std::io::Result<()> {
    let mut partial = clone.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    if partial.exists() {
        std::fs::remove_dir_all(&partial)?;
    }
    copy_tree(source, &partial)?;
    std::fs::rename(&partial, clone)
}

/// True while a Firefox holds this profile. Its `lock` link names the process, as in `127.0.1.1:+4321`,
/// and stays behind after a crash; `.parentlock` always stays behind, so it says nothing.
fn in_use(profile: &Path) -> bool {
    let Ok(holder) = std::fs::read_link(profile.join("lock")) else { return false };
    holder.to_string_lossy().rsplit_once('+').is_none_or(|(_, pid)| Path::new("/proc").join(pid).exists())
}

fn copy_tree(source: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if CLONE_SKIP.iter().any(|skip| OsStr::new(skip) == name) {
            continue;
        }
        let (from, to) = (entry.path(), dest.join(&name));
        if entry.file_type()?.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

async fn connect(url: &str) -> Result<Socket, Error> {
    let attempt = tokio::time::timeout(PROBE_TIMEOUT, connect_async(format!("{url}/session")));
    match attempt.await {
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(e)) => Err(Error::Connect(format!("{url}: {e}"))),
        Err(_) => Err(Error::Connect(format!("{url}: no WebSocket handshake within {} s", PROBE_TIMEOUT.as_secs()))),
    }
}

#[derive(Deserialize)]
struct PortFile {
    ws_host: String,
    ws_port: u16,
}

/// The endpoint a Firefox on this profile wrote at startup, if the file is there.
fn running(profile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile.join(PORT_FILE)).ok()?;
    let port: PortFile = serde_json::from_str(&text).ok()?;
    Some(format!("ws://{}:{}", port.ws_host, port.ws_port))
}

fn write_prefs(profile: &Path) -> std::io::Result<()> {
    std::fs::write(profile.join("user.js"), USER_PREFS)
}

async fn launch(profile: &Path, headless: bool) -> Result<String, Error> {
    std::fs::create_dir_all(profile).map_err(|e| Error::Connect(format!("create {}: {e}", profile.display())))?;
    write_prefs(profile).map_err(|e| Error::Connect(format!("write prefs {}: {e}", profile.display())))?;
    let port_file = profile.join(PORT_FILE);
    match std::fs::remove_file(&port_file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::Connect(format!("remove stale {}: {e}", port_file.display()))),
    }
    let mut command = Command::new("firefox");
    command.arg("--profile").arg(profile).args(["--no-remote", "--remote-debugging-port", "0"]);
    if headless {
        command.arg("--headless");
    }
    // Its own process group, so the browser outlives this server and ignores its signals.
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::Connect(format!("start firefox: {e}")))?;
    let deadline = Instant::now() + LAUNCH_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(url) = running(profile) {
            return Ok(url);
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(Error::Connect(format!(
                "firefox exited ({status}) before listening; is the profile {} open in another Firefox?",
                profile.display()
            )));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(Error::Connect(format!("firefox did not start listening within {} s", LAUNCH_TIMEOUT.as_secs())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(url: Option<&str>, profile: &str) -> Config {
        Config {
            url: url.map(String::from),
            profile: Profile::Dir(PathBuf::from(profile)),
            headless: false,
            spec: None,
        }
    }

    #[test]
    fn socket_per_target() {
        let a = config(None, "/p/one").socket();
        assert_eq!(a, config(None, "/p/one").socket());
        assert_ne!(a, config(None, "/p/two").socket());
        assert_ne!(a, config(Some("ws://127.0.0.1:9222"), "/p/one").socket());
    }

    #[test]
    fn named_profile_skips_the_everyday_browser() {
        assert!(config(None, "/p/one").attaches_default());
        let named = Config { spec: Some(OsString::from("work")), ..config(None, "/p/one") };
        assert!(!named.attaches_default());
    }

    #[test]
    fn reads_port_file() {
        let dir = env::temp_dir().join(format!("firefox-mcp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(running(&dir), None);
        std::fs::write(dir.join(PORT_FILE), r#"{"ws_host":"127.0.0.1","ws_port":38567}"#).unwrap();
        assert_eq!(running(&dir).as_deref(), Some("ws://127.0.0.1:38567"));
        std::fs::remove_file(dir.join(PORT_FILE)).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn parses_profiles_ini() {
        let text = "[Profile1]\nName=default\nIsRelative=1\nPath=abcd.default\n\n\
                     [Profile2]\nName=work\nIsRelative=0\nPath=/srv/firefox/work\n\n\
                     [Install0]\nDefault=abcd.default\nLocked=1\n";
        let sections = ini_sections(text);
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].get("Name"), Some(&"default"));
        assert_eq!(sections[1].get("Path"), Some(&"/srv/firefox/work"));
        assert_eq!(sections[2].get("Default"), Some(&"abcd.default"));
    }

    #[test]
    fn write_prefs_denies_notification_and_geo_prompts() {
        let dir = env::temp_dir().join(format!("firefox-mcp-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_prefs(&dir).unwrap();
        let prefs = std::fs::read_to_string(dir.join("user.js")).unwrap();
        assert!(prefs.contains("permissions.default.desktop-notification\", 2"), "{prefs}");
        assert!(prefs.contains("permissions.default.geo\", 2"), "{prefs}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn closed_profile_is_not_in_use() {
        let dir = env::temp_dir().join(format!("firefox-mcp-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".parentlock"), b"").unwrap();
        assert!(!in_use(&dir));

        let lock = dir.join("lock");
        std::os::unix::fs::symlink(format!("127.0.0.1:+{}", std::process::id()), &lock).unwrap();
        assert!(in_use(&dir));
        std::fs::remove_file(&lock).unwrap();
        std::os::unix::fs::symlink("127.0.0.1:+4294967295", &lock).unwrap();
        assert!(!in_use(&dir), "left behind by a crash");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_seed_leaves_no_clone() {
        let base = env::temp_dir().join(format!("firefox-mcp-partial-{}", std::process::id()));
        let (source, clone) = (base.join("src"), base.join("dst"));
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("cookies.sqlite"), b"cookies").unwrap();
        std::os::unix::fs::symlink(base.join("nowhere"), source.join("broken")).unwrap();
        assert!(seed(&source, &clone).is_err());
        assert!(!clone.exists());

        std::fs::remove_file(source.join("broken")).unwrap();
        seed(&source, &clone).unwrap();
        assert_eq!(std::fs::read(clone.join("cookies.sqlite")).unwrap(), b"cookies");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn copy_tree_seeds_without_caches_or_locks() {
        let base = env::temp_dir().join(format!("firefox-mcp-seed-{}", std::process::id()));
        let (source, dest) = (base.join("src"), base.join("dst"));
        std::fs::create_dir_all(source.join("cache2")).unwrap();
        std::fs::create_dir_all(source.join("storage/default")).unwrap();
        std::fs::write(source.join("cookies.sqlite"), b"cookies").unwrap();
        std::fs::write(source.join("cache2/entry"), b"junk").unwrap();
        std::fs::write(source.join(".parentlock"), b"").unwrap();
        std::fs::write(source.join("storage/default/ls"), b"local").unwrap();

        copy_tree(&source, &dest).unwrap();

        assert_eq!(std::fs::read(dest.join("cookies.sqlite")).unwrap(), b"cookies");
        assert_eq!(std::fs::read(dest.join("storage/default/ls")).unwrap(), b"local");
        assert!(!dest.join("cache2").exists());
        assert!(!dest.join(".parentlock").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}

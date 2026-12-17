//! Self-update.
//!
//! A device follows its server's release series: it installs the version the
//! server runs and, by default, newer patch releases in the same `major.minor`
//! (so a fix that only touches `voleryd` doesn't wait for a server update).
//! A new minor or major version waits until the server is on it.
//!
//! The server is not trusted with code. It only says *which version* it runs;
//! the new binary comes from a release signed by the key pinned at join time,
//! or, on devices without one, from Volery's GitHub releases. A version that
//! isn't newer than ours is never installed.
//!
//! An update is on probation until the new `voleryd` has stayed connected for a
//! minute. If it keeps crashing, or can't connect although the server is
//! reachable, the previous program is put back and that version is skipped.
//!
//! Replacing the file restarts only `voleryd`. Agents run in sessiond, which is
//! restarted once no chats are open (or when an admin asks for it).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::run::Ev;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const RELEASES: &str = "https://github.com/harry-betts/Volery/releases/download";
/// Overrides [`RELEASES`] (a mirror, or a test server). Also turns updates on in debug builds.
const RELEASES_ENV: &str = "VOLERY_RELEASES_URL";
/// How long a version that failed to download or verify is left alone.
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
/// How long the answer to "are there newer patch releases?" is reused.
const PROBE_EVERY: Duration = Duration::from_secs(30 * 60);
const SETTINGS_FILE: &str = "update.json";
/// Present while a freshly installed version is on probation.
const PENDING_FILE: &str = "update-pending.json";
/// Versions that were installed here and had to be rolled back.
const BAD_FILE: &str = "update-bad.json";
/// How long the new version must stay connected to be kept.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
/// How long the new version gets to connect, counting only time the server is reachable.
const CONNECT_WITHIN: Duration = Duration::from_secs(180);
/// Starts the new version gets before it counts as crashing.
const MAX_ATTEMPTS: u32 = 3;

/// When a device installs new versions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The server's version, and newer patch releases in its series.
    #[default]
    Patch,
    /// Exactly the server's version.
    Server,
    /// Only when an admin presses the button.
    Never,
}

#[derive(Default, Serialize, Deserialize)]
struct Settings {
    #[serde(default)]
    mode: Option<Mode>,
    /// What 0.1.2 saved: on or off.
    #[serde(default, skip_serializing)]
    auto: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    from: String,
    to: String,
    attempts: u32,
    #[serde(default)]
    boot: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Idle,
    Checking,
    Installing,
    /// Installed, but this voleryd can't restart itself.
    RestartNeeded,
}

#[derive(Default)]
struct State {
    /// The server's version, once it has told us.
    server: Option<String>,
    /// The newest version this device would install.
    latest: Option<String>,
    phase: Phase,
    error: Option<String>,
    failed: Option<(String, Instant)>,
    /// Patch releases found for a server version, and when we looked.
    probed: Option<(String, Instant, Vec<String>)>,
    /// Signed checksums whose build we looked at and don't want.
    unwanted: Option<Vec<u8>>,
    connected_since: Option<Instant>,
}

#[derive(Clone)]
pub struct Updater {
    dir: PathBuf,
    server: String,
    /// The pinned release key (hex): updates then come only from the server's
    /// signed downloads. An admin can set it after joining.
    release_key: Arc<Mutex<Option<String>>>,
    /// Where this program is, read at startup: once the file has been
    /// replaced, asking the OS again doesn't give a usable path.
    pub exe: PathBuf,
    state: Arc<Mutex<State>>,
}

type Version = (u64, u64, u64);

/// `1.2.3` (an optional leading `v`), and nothing else: it ends up in a URL.
fn parse(v: &str) -> Option<Version> {
    let mut it = v.strip_prefix('v').unwrap_or(v).split('.');
    let mut n = || it.next().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))?.parse::<u64>().ok();
    let out = (n()?, n()?, n()?);
    it.next().is_none().then_some(out)
}

pub(crate) fn newer(candidate: &str, than: &str) -> bool {
    matches!((parse(candidate), parse(than)), (Some(a), Some(b)) if a > b)
}

/// Whether a device on `current`, with a server on `server`, may move to `candidate`.
fn wanted(mode: Mode, candidate: &str, current: &str, server: &str) -> bool {
    let (Some(c), Some(s)) = (parse(candidate), parse(server)) else { return false };
    newer(candidate, current)
        && match mode {
            Mode::Server => c == s,
            // `Never` only gets here when an admin asked for an update.
            Mode::Patch | Mode::Never => (c.0, c.1) == (s.0, s.1) && c >= s,
        }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn bad_versions(dir: &Path) -> Vec<String> {
    read_json(&dir.join(BAD_FILE)).unwrap_or_default()
}

fn releases() -> String {
    std::env::var(RELEASES_ENV).unwrap_or_else(|_| RELEASES.to_owned()).trim_end_matches('/').to_owned()
}

/// Published patch releases after `server` (and after `current`), oldest first.
async fn newer_patches(server: Version) -> Vec<String> {
    let mut patch = server.2 + 1;
    if let Some(c) = parse(VERSION).filter(|c| (c.0, c.1) == (server.0, server.1)) {
        patch = patch.max(c.2 + 1);
    }
    let base = releases();
    let (mut found, mut misses) = (vec![], 0);
    // A few misses in a row: a number may have been skipped.
    while misses < 3 && found.len() < 100 {
        let v = format!("{}.{}.{patch}", server.0, server.1);
        if volery_net::http::download(&format!("{base}/v{v}/SHA256SUMS")).await.is_ok() {
            found.push(v);
            misses = 0;
        } else {
            misses += 1;
        }
        patch += 1;
    }
    found
}

fn binary_name() -> String {
    let os = std::env::consts::OS.replace("macos", "darwin");
    format!("voleryd-{os}-{}{}", std::env::consts::ARCH, std::env::consts::EXE_SUFFIX)
}

async fn get(url: String) -> Result<Vec<u8>, String> {
    volery_net::http::download(&url).await.map_err(|e| format!("Couldn't download the update: {e}"))
}

fn checked(sums: &[u8], bin: &[u8]) -> Result<(), String> {
    volery_core::release::check_file(sums, &binary_name(), bin).map_err(|e| format!("The downloaded update didn't match its checksum, so it wasn't installed ({e})."))
}

impl Updater {
    pub fn new(dir: &Path, server: &str, release_key: Option<String>) -> Self {
        Self { dir: dir.to_owned(), server: server.trim_end_matches('/').to_owned(), release_key: Arc::new(Mutex::new(release_key)), exe: std::env::current_exe().unwrap_or_default(), state: Arc::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn release_key(&self) -> Option<String> {
        self.release_key.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Pins `key` (hex), or unpins with `None`. The caller saves it in the device's state.
    pub fn set_release_key(&self, key: Option<String>) -> Result<(), String> {
        if let Some(k) = &key {
            let bytes = ::hex::decode(k.trim()).map_err(|_| "That isn't a release key (it should be hex).".to_string())?;
            volery_crypto::sig::VerifyingKey::from_bytes(&bytes).map_err(|_| "That isn't a release key.".to_string())?;
        }
        *self.release_key.lock().unwrap_or_else(|e| e.into_inner()) = key.map(|k| k.trim().to_lowercase());
        // What was found with the old key no longer counts.
        let mut s = self.lock();
        s.unwanted = None;
        s.failed = None;
        s.latest = None;
        Ok(())
    }

    pub fn mode(&self) -> Mode {
        let s: Settings = read_json(&self.dir.join(SETTINGS_FILE)).unwrap_or_default();
        s.mode.unwrap_or(if s.auto == Some(false) { Mode::Never } else { Mode::Patch })
    }

    pub fn set_mode(&self, mode: Mode) -> Result<(), String> {
        let b = serde_json::to_vec(&Settings { mode: Some(mode), auto: None }).map_err(|e| e.to_string())?;
        std::fs::write(self.dir.join(SETTINGS_FILE), b).map_err(|e| format!("The device couldn't save this setting: {e}"))
    }

    /// A freshly installed version hasn't proved itself yet.
    pub fn on_probation(&self) -> bool {
        self.dir.join(PENDING_FILE).exists()
    }

    /// Called every second: keeps a new version once it has stayed connected long enough.
    pub fn note_connection(&self, connected: bool) {
        let mut s = self.lock();
        if !connected {
            s.connected_since = None;
            return;
        }
        let since = *s.connected_since.get_or_insert_with(Instant::now);
        // Only the new version can prove itself: the old one keeps running (and stays
        // connected) between the install and the restart, and must not confirm it.
        let is_it = read_json::<Pending>(&self.dir.join(PENDING_FILE)).is_none_or(|p| p.to == VERSION);
        if since.elapsed() >= HEALTHY_AFTER && self.on_probation() && is_it && std::fs::remove_file(self.dir.join(PENDING_FILE)).is_ok() {
            let _ = std::fs::remove_file(previous_path(&self.exe));
            tracing::info!(version = VERSION, "update confirmed working");
        }
    }

    pub fn status(&self) -> serde_json::Value {
        let mode = self.mode();
        let bad = bad_versions(&self.dir);
        let s = self.lock();
        serde_json::json!({
            "version": VERSION,
            "server": s.server,
            "latest": s.latest,
            "available": s.latest.as_deref().is_some_and(|l| newer(l, VERSION)),
            "mode": mode,
            "phase": s.phase,
            "error": s.error,
            "rolledBack": bad.iter().filter(|v| newer(v, VERSION)).max_by_key(|v| parse(v)),
            "chatsOutdated": crate::sessiond::outdated(),
            // Which key updates must be signed by, if any.
            "releaseKey": self.release_key().and_then(|k| ::hex::decode(k).ok()).map(|k| volery_core::release::fingerprint(&k)),
        })
    }

    /// Looks for a version to move to and, if `manual` or the mode allows,
    /// installs it. Runs in the background; [`Ev::Updated`] follows an install.
    pub fn check(&self, manual: bool, ev: mpsc::UnboundedSender<Ev>) {
        if self.on_probation() {
            return;
        }
        {
            let mut s = self.lock();
            if matches!(s.phase, Phase::Checking | Phase::Installing | Phase::RestartNeeded) {
                return;
            }
            s.phase = Phase::Checking;
        }
        let me = self.clone();
        tokio::spawn(async move {
            match me.run(manual).await {
                Ok(true) => {
                    let _ = ev.send(Ev::Updated);
                }
                Ok(false) => me.lock().phase = Phase::Idle,
                Err(e) => {
                    tracing::warn!("update: {e}");
                    let mut s = me.lock();
                    s.phase = Phase::Idle;
                    s.failed = s.latest.clone().map(|v| (v, Instant::now()));
                    s.error = Some(e);
                }
            }
        });
    }

    async fn run(&self, manual: bool) -> Result<bool, String> {
        let body = match volery_net::http::get(&format!("{}/v1/version", self.server)).await {
            Ok(b) => b,
            Err(e) => {
                // Unreachable, or a server from before it reported its version.
                return if manual { Err(format!("Couldn't ask the server which version it runs: {e}")) } else { Ok(false) };
            }
        };
        let server = String::from_utf8_lossy(&body).trim().to_owned();
        let Some(server_v) = parse(&server) else {
            return if manual { Err("The server didn't say which version it runs.".into()) } else { Ok(false) };
        };
        self.lock().server = Some(server.clone());
        if cfg!(debug_assertions) && std::env::var_os(RELEASES_ENV).is_none() {
            return if manual { Err("This is a development build of voleryd, which doesn't update itself.".into()) } else { Ok(false) };
        }
        let mode = self.mode();
        // A version that was rolled back here is only tried again if an admin asks.
        let bad = if manual { vec![] } else { bad_versions(&self.dir) };
        match &self.release_key() {
            Some(key) => self.run_signed(key, mode, manual, &server, bad).await,
            None => self.run_unsigned(mode, manual, &server, server_v, bad).await,
        }
    }

    /// From GitHub releases, where the version is known before downloading.
    async fn run_unsigned(&self, mode: Mode, manual: bool, server: &str, server_v: Version, bad: Vec<String>) -> Result<bool, String> {
        let mut candidates = vec![server.to_owned()];
        if mode != Mode::Server {
            let cached = self.lock().probed.clone().filter(|(s, at, _)| !manual && s == server && at.elapsed() < PROBE_EVERY);
            let patches = match cached {
                Some((_, _, p)) => p,
                None => {
                    let p = newer_patches(server_v).await;
                    self.lock().probed = Some((server.to_owned(), Instant::now(), p.clone()));
                    p
                }
            };
            candidates.extend(patches);
        }
        let target = {
            let mut s = self.lock();
            let failed = s.failed.clone().filter(|(_, at)| !manual && at.elapsed() < RETRY_AFTER).map(|(v, _)| v);
            candidates.retain(|v| wanted(mode, v, VERSION, server) && !bad.contains(v) && failed.as_ref() != Some(v));
            let target = candidates.into_iter().max_by_key(|v| parse(v));
            match &target {
                Some(t) => s.latest = Some(t.clone()),
                // Nothing to install: keep showing a failure's version and message until it's retried.
                None if failed.is_none() => {
                    s.latest = None;
                    s.error = None;
                }
                None => {}
            }
            match target {
                Some(t) if manual || mode != Mode::Never => {
                    s.phase = Phase::Installing;
                    s.error = None;
                    t
                }
                _ => return Ok(false),
            }
        };
        tracing::info!(from = VERSION, to = %target, "installing update");
        let base = format!("{}/v{target}", releases());
        let sums = get(format!("{base}/SHA256SUMS")).await?;
        let bin = get(format!("{base}/{}", binary_name())).await?;
        checked(&sums, &bin)?;
        let (dir, exe, t) = (self.dir.clone(), self.exe.clone(), target.clone());
        let installed = tokio::task::spawn_blocking(move || install(&dir, &exe, &bin, |v| v == t)).await.map_err(|e| e.to_string())??;
        installed.map(|_| true).ok_or(format!("The download isn't voleryd {target}, so it wasn't installed."))
    }

    /// From the server's downloads, signed by the pinned key. The signed
    /// checksums don't name a version: the verified build says which it is.
    async fn run_signed(&self, key: &str, mode: Mode, manual: bool, server: &str, bad: Vec<String>) -> Result<bool, String> {
        let server_newer = newer(server, VERSION);
        self.lock().latest = server_newer.then(|| server.to_owned());
        if mode == Mode::Never && !manual {
            return Ok(false);
        }
        if !manual && self.lock().failed.as_ref().is_some_and(|(_, at)| at.elapsed() < RETRY_AFTER) {
            return Ok(false);
        }
        let key = ::hex::decode(key).map_err(|e| e.to_string())?;
        let base = format!("{}/download", self.server);
        let sums = get(format!("{base}/SHA256SUMS")).await?;
        let sig = get(format!("{base}/SHA256SUMS.sig")).await?;
        volery_core::release::verify_sums(&key, &sums, &String::from_utf8_lossy(&sig)).map_err(|e| format!("The update isn't signed by this device's release key, so it wasn't installed ({e})."))?;
        let current = std::fs::read(&self.exe).map_err(|e| e.to_string())?;
        let same = volery_core::release::check_file(&sums, &binary_name(), &current).is_ok();
        if same || (!manual && self.lock().unwanted.as_ref() == Some(&sums)) {
            return if manual && server_newer { Err(format!("Your server doesn't have a signed voleryd {server} to download yet.")) } else { Ok(false) };
        }
        let bin = get(format!("{base}/{}", binary_name())).await?;
        checked(&sums, &bin)?;
        self.lock().phase = Phase::Installing;
        let (dir, exe, server_owned) = (self.dir.clone(), self.exe.clone(), server.to_owned());
        let installed = tokio::task::spawn_blocking(move || install(&dir, &exe, &bin, |v| wanted(mode, v, VERSION, &server_owned) && !bad.iter().any(|b| b == v))).await.map_err(|e| e.to_string())??;
        match installed {
            Some(v) => {
                self.lock().latest = Some(v);
                Ok(true)
            }
            None => {
                self.lock().unwanted = Some(sums);
                if manual && server_newer { Err(format!("Your server doesn't have a signed voleryd {server} to download yet.")) } else { Ok(false) }
            }
        }
    }

    pub fn needs_manual_restart(&self) {
        self.lock().phase = Phase::RestartNeeded;
    }
}

/// Where the program from before an update is kept while the new one is on probation.
fn previous_path(exe: &Path) -> PathBuf {
    exe.with_extension(if cfg!(windows) { "previous.exe" } else { "previous" })
}

/// Moves `from` to where the running program `exe` is.
fn replace(from: &Path, exe: &Path) -> std::io::Result<()> {
    // Windows won't replace a running program's file, but lets it be renamed.
    #[cfg(windows)]
    {
        let old = exe.with_extension("old.exe");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old)?;
        if let Err(e) = std::fs::rename(from, exe) {
            let _ = std::fs::rename(&old, exe);
            return Err(e);
        }
        Ok(())
    }
    #[cfg(not(windows))]
    std::fs::rename(from, exe)
}

/// Puts `bin` where `exe` is, on probation, after checking that it runs here.
/// Returns its version, or `None` (and changes nothing) if `accept` doesn't want that version.
fn install(dir: &Path, exe: &Path, bin: &[u8], accept: impl Fn(&str) -> bool) -> Result<Option<String>, String> {
    let tmp = exe.with_extension(if cfg!(windows) { "new.exe" } else { "new" });
    let cant = |e: std::io::Error| format!("voleryd can't replace its own program at {}: {e}", exe.display());
    std::fs::write(&tmp, bin).map_err(cant)?;
    let result = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(cant)?;
        }
        let out = version_of(&tmp).map_err(|e| format!("The downloaded voleryd doesn't run on this machine, so it wasn't installed: {e}"))?;
        let Some(version) = out.strip_prefix("voleryd ").filter(|v| parse(v).is_some() && accept(v)) else { return Ok(None) };
        std::fs::copy(exe, previous_path(exe)).map_err(cant)?;
        let pending = Pending { from: VERSION.into(), to: version.into(), attempts: 0, boot: None };
        std::fs::write(dir.join(PENDING_FILE), serde_json::to_vec(&pending).expect("json")).map_err(cant)?;
        if let Err(e) = replace(&tmp, exe) {
            let _ = std::fs::remove_file(dir.join(PENDING_FILE));
            let _ = std::fs::remove_file(previous_path(exe));
            return Err(cant(e));
        }
        Ok(Some(version.to_owned()))
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Call first thing in `voleryd run`. If this version is on probation, counts
/// the start and watches it: the previous version comes back if this one keeps
/// crashing or can't connect to a server that is reachable.
pub fn guard(dir: &Path, server: Option<String>) {
    let path = dir.join(PENDING_FILE);
    let Some(mut p) = read_json::<Pending>(&path) else { return };
    let Ok(exe) = std::env::current_exe() else { return };
    if p.to != VERSION {
        // Replaced by hand since, or the swap never happened.
        let _ = std::fs::remove_file(&path);
        return;
    }
    // Starts are counted to catch a crash loop. A reboot isn't a crash.
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().to_owned());
    if boot.is_some() && p.boot != boot {
        p.attempts = 0;
        p.boot = boot;
    }
    if p.attempts >= MAX_ATTEMPTS {
        roll_back(dir, &exe, "it kept stopping");
        return;
    }
    p.attempts += 1;
    let _ = std::fs::write(&path, serde_json::to_vec(&p).expect("json"));
    let Some(server) = server else { return };
    let dir = dir.to_owned();
    // Its own thread and runtime: it must work even if the daemon is stuck.
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        let url = format!("{}/v1/version", server.trim_end_matches('/'));
        let step = Duration::from_secs(5);
        let mut reachable = Duration::ZERO;
        while path.exists() {
            std::thread::sleep(step);
            let up = rt.block_on(async { tokio::time::timeout(step, volery_net::http::get(&url)).await.is_ok_and(|r| r.is_ok()) });
            if up {
                reachable += step;
            }
            // Connecting, then staying connected long enough to be confirmed.
            if reachable > CONNECT_WITHIN + HEALTHY_AFTER && path.exists() {
                roll_back(&dir, &exe, "it couldn't connect to the server");
                return;
            }
        }
    });
}

fn roll_back(dir: &Path, exe: &Path, why: &str) {
    // Removing the file is the claim: it loses against a confirmation that got there first.
    if std::fs::remove_file(dir.join(PENDING_FILE)).is_err() {
        return;
    }
    tracing::error!(version = VERSION, "this update doesn't work here ({why}); going back to the previous version");
    let mut bad = bad_versions(dir);
    bad.push(VERSION.into());
    let _ = std::fs::write(dir.join(BAD_FILE), serde_json::to_vec(&bad).expect("json"));
    if let Err(e) = replace(&previous_path(exe), exe) {
        tracing::error!("couldn't put the previous voleryd back: {e}");
        return;
    }
    restart(exe);
}

/// What `<program> version` prints, if it answers within a few seconds.
pub(crate) fn version_of(program: &Path) -> Result<String, String> {
    let mut cmd = std::process::Command::new(program);
    cmd.arg("version").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    // Just written: another thread's fork may hold it open for a moment ("text file busy").
    let mut tries = 0;
    let mut child = loop {
        match cmd.spawn() {
            Ok(c) => break c,
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().map_err(|e| e.to_string())?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("it didn't answer".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("it exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Becomes the newly installed voleryd. Returns only if that isn't possible
/// here, in which case the old one keeps running until it's restarted.
pub fn restart(exe: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Same process id, so systemd, launchd and a terminal all carry on.
        let e = std::process::Command::new(exe).arg("run").env("VOLERY_HOME", crate::config::home()).exec();
        tracing::error!("couldn't start the updated voleryd: {e}");
    }
    #[cfg(windows)]
    {
        let _ = exe;
        // `voleryd run --background` has a supervisor, which starts the new one.
        if std::env::var_os("VOLERY_SUPERVISED").is_some() {
            std::process::exit(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_plain_versions() {
        assert!(newer("0.1.2", "0.1.1"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("v1.0.0", "0.99.99"));
        assert!(!newer("0.1.1", "0.1.1"));
        assert!(!newer("0.1.0", "0.1.1"), "never a downgrade");
        for bad in ["", "1.2", "1.2.3.4", "1.2.3-rc1", "1.2.3/../../x", "latest", "1.2.+3"] {
            assert!(!newer(bad, "0.0.1"), "{bad}");
        }
    }

    #[test]
    fn patches_follow_the_servers_series() {
        use Mode::*;
        assert!(wanted(Patch, "0.1.3", "0.1.2", "0.1.2"), "a fix newer than the server");
        assert!(wanted(Patch, "0.1.2", "0.1.1", "0.1.2"), "the server's version");
        assert!(!wanted(Patch, "0.2.0", "0.1.2", "0.1.2"), "a new series waits for the server");
        assert!(wanted(Patch, "0.2.0", "0.1.9", "0.2.0"), "the server moved to it");
        assert!(!wanted(Patch, "0.2.0", "0.1.9", "0.2.1"), "older than the server");
        assert!(!wanted(Patch, "0.1.3", "0.1.4", "0.1.2"), "never a downgrade");
        assert!(wanted(Server, "0.1.2", "0.1.1", "0.1.2"));
        assert!(!wanted(Server, "0.1.3", "0.1.2", "0.1.2"));
    }

    #[test]
    fn the_setting_from_0_1_2_still_counts() {
        let dir = std::env::temp_dir().join(format!("volery-update-mode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let u = Updater::new(&dir, "http://localhost", None);
        assert_eq!(u.mode(), Mode::Patch);
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"auto":false}"#).unwrap();
        assert_eq!(u.mode(), Mode::Never);
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"auto":true}"#).unwrap();
        assert_eq!(u.mode(), Mode::Patch);
        u.set_mode(Mode::Server).unwrap();
        assert_eq!(u.mode(), Mode::Server);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn installs_on_probation_only_a_program_that_runs_and_is_wanted() {
        let dir = std::env::temp_dir().join(format!("volery-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("voleryd");
        std::fs::write(&exe, "old").unwrap();
        let only = |v: &str| v == "9.9.9";
        assert_eq!(install(&dir, &exe, b"#!/bin/sh\necho voleryd 0.0.1\n", only).unwrap(), None);
        assert!(install(&dir, &exe, b"#!/bin/sh\nexit 3\n", only).unwrap_err().contains("doesn't run"));
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        assert!(!dir.join(PENDING_FILE).exists());
        assert_eq!(install(&dir, &exe, b"#!/bin/sh\necho voleryd 9.9.9\n", only).unwrap().as_deref(), Some("9.9.9"));
        assert!(std::fs::read_to_string(&exe).unwrap().contains("9.9.9"));
        assert_eq!(std::fs::read_to_string(previous_path(&exe)).unwrap(), "old");
        assert!(dir.join(PENDING_FILE).exists());
        assert!(!dir.join("voleryd.new").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

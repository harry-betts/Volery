//! Self-update: keep this `voleryd` on the same version as its server.
//!
//! The server is not trusted with code. It only says *which version* it runs;
//! the new binary comes from a release signed by the key pinned at join time,
//! or, on devices without one, from Volery's GitHub releases. A version that
//! isn't newer than ours is never installed, so the server can't roll a device
//! back to an old release either.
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
/// How long a version that failed to install is left alone before trying again.
const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
const SETTINGS_FILE: &str = "update.json";

#[derive(Serialize, Deserialize)]
struct Settings {
    auto: bool,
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
    latest: Option<String>,
    phase: Phase,
    error: Option<String>,
    failed: Option<(String, Instant)>,
}

#[derive(Clone)]
pub struct Updater {
    dir: PathBuf,
    server: String,
    release_key: Option<String>,
    /// Where this program is, read at startup: once the file has been
    /// replaced, asking the OS again doesn't give a usable path.
    pub exe: PathBuf,
    state: Arc<Mutex<State>>,
}

/// `1.2.3` (an optional leading `v`), and nothing else: it ends up in a URL.
fn parse(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.strip_prefix('v').unwrap_or(v).split('.');
    let mut n = || it.next().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))?.parse::<u64>().ok();
    let out = (n()?, n()?, n()?);
    it.next().is_none().then_some(out)
}

fn newer(candidate: &str, than: &str) -> bool {
    matches!((parse(candidate), parse(than)), (Some(a), Some(b)) if a > b)
}

impl Updater {
    pub fn new(dir: &Path, server: &str, release_key: Option<String>) -> Self {
        Self { dir: dir.to_owned(), server: server.trim_end_matches('/').to_owned(), release_key, exe: std::env::current_exe().unwrap_or_default(), state: Arc::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn auto(&self) -> bool {
        std::fs::read(self.dir.join(SETTINGS_FILE)).ok().and_then(|b| serde_json::from_slice::<Settings>(&b).ok()).is_none_or(|s| s.auto)
    }

    pub fn set_auto(&self, auto: bool) -> Result<(), String> {
        let b = serde_json::to_vec(&Settings { auto }).map_err(|e| e.to_string())?;
        std::fs::write(self.dir.join(SETTINGS_FILE), b).map_err(|e| format!("The device couldn't save this setting: {e}"))
    }

    pub fn status(&self) -> serde_json::Value {
        let s = self.lock();
        serde_json::json!({
            "version": VERSION,
            "latest": s.latest,
            "available": s.latest.as_deref().is_some_and(|l| newer(l, VERSION)),
            "auto": self.auto(),
            "phase": s.phase,
            "error": s.error,
            "chatsOutdated": crate::sessiond::outdated(),
        })
    }

    /// Asks the server what it runs and, if that is newer and either `manual`
    /// or automatic updates are on, installs it. Runs in the background;
    /// [`Ev::Updated`] follows a successful install.
    pub fn check(&self, manual: bool, ev: mpsc::UnboundedSender<Ev>) {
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
        let latest = String::from_utf8_lossy(&body).trim().to_owned();
        if parse(&latest).is_none() {
            return if manual { Err("The server didn't say which version it runs.".into()) } else { Ok(false) };
        }
        {
            let mut s = self.lock();
            s.latest = Some(latest.clone());
            if !newer(&latest, VERSION) {
                s.error = None;
                return Ok(false);
            }
            let failed_lately = s.failed.as_ref().is_some_and(|(v, at)| *v == latest && at.elapsed() < RETRY_AFTER);
            if !manual && (!self.auto() || failed_lately) {
                return Ok(false);
            }
            if cfg!(debug_assertions) && std::env::var_os(RELEASES_ENV).is_none() {
                return if manual { Err("This is a development build of voleryd, which doesn't update itself.".into()) } else { Ok(false) };
            }
            s.phase = Phase::Installing;
            s.error = None;
        }
        tracing::info!(from = VERSION, to = %latest, "installing update");
        let bin = self.fetch(&latest).await?;
        let exe = self.exe.clone();
        tokio::task::spawn_blocking(move || install(&exe, &bin, &latest)).await.map_err(|e| e.to_string())??;
        Ok(true)
    }

    /// The verified `voleryd` for this machine.
    async fn fetch(&self, version: &str) -> Result<Vec<u8>, String> {
        let os = std::env::consts::OS.replace("macos", "darwin");
        let name = format!("voleryd-{os}-{}{}", std::env::consts::ARCH, std::env::consts::EXE_SUFFIX);
        let base = match &self.release_key {
            Some(_) => format!("{}/download", self.server),
            None => format!("{}/v{version}", std::env::var(RELEASES_ENV).unwrap_or_else(|_| RELEASES.to_owned()).trim_end_matches('/')),
        };
        let get = |f: &str| {
            let url = format!("{base}/{f}");
            async move { volery_net::http::download(&url).await.map_err(|e| format!("Couldn't download the update: {e}")) }
        };
        let sums = get("SHA256SUMS").await?;
        if let Some(key) = &self.release_key {
            let key = ::hex::decode(key).map_err(|e| e.to_string())?;
            let sig = get("SHA256SUMS.sig").await?;
            volery_core::release::verify_sums(&key, &sums, &String::from_utf8_lossy(&sig)).map_err(|e| format!("The update isn't signed by this device's release key, so it wasn't installed ({e})."))?;
        }
        let bin = get(&name).await?;
        volery_core::release::check_file(&sums, &name, &bin).map_err(|e| format!("The downloaded update didn't match its checksum, so it wasn't installed ({e})."))?;
        Ok(bin)
    }

    pub fn needs_manual_restart(&self) {
        self.lock().phase = Phase::RestartNeeded;
    }
}

/// Puts `bin` where `exe` is, after checking that it runs here and really is `version`.
fn install(exe: &Path, bin: &[u8], version: &str) -> Result<(), String> {
    let tmp = exe.with_extension(if cfg!(windows) { "new.exe" } else { "new" });
    let cant = |e: std::io::Error| format!("voleryd can't replace its own program at {}: {e}", exe.display());
    std::fs::write(&tmp, bin).map_err(cant)?;
    let checked = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(cant)?;
        }
        let out = version_of(&tmp).map_err(|e| format!("The downloaded voleryd doesn't run on this machine, so it wasn't installed: {e}"))?;
        if out != format!("voleryd {version}") {
            return Err(format!("The download isn't voleryd {version}, so it wasn't installed."));
        }
        // Windows won't replace a running program's file, but lets it be renamed.
        #[cfg(windows)]
        {
            let old = exe.with_extension("old.exe");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(exe, &old).map_err(cant)?;
            if let Err(e) = std::fs::rename(&tmp, exe) {
                let _ = std::fs::rename(&old, exe);
                return Err(cant(e));
            }
        }
        #[cfg(unix)]
        std::fs::rename(&tmp, exe).map_err(cant)?;
        Ok(())
    })();
    if checked.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    checked
}

/// What `<program> version` prints, if it answers within a few seconds.
fn version_of(program: &Path) -> Result<String, String> {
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

    #[cfg(unix)]
    #[test]
    fn installs_only_a_program_that_says_it_is_that_version() {
        let dir = std::env::temp_dir().join(format!("volery-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("voleryd");
        std::fs::write(&exe, "old").unwrap();
        assert!(install(&exe, b"#!/bin/sh\necho voleryd 0.0.1\n", "9.9.9").unwrap_err().contains("isn't voleryd 9.9.9"));
        assert!(install(&exe, b"#!/bin/sh\nexit 3\n", "9.9.9").unwrap_err().contains("doesn't run"));
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "old");
        install(&exe, b"#!/bin/sh\necho voleryd 9.9.9\n", "9.9.9").unwrap();
        assert!(std::fs::read_to_string(&exe).unwrap().contains("9.9.9"));
        assert!(!dir.join("voleryd.new").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

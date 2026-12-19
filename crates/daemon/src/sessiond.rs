//! `voleryd sessiond`: the session supervisor (DESIGN.md §8.1).
//!
//! Owns agent processes so that `voleryd` (network, keys, policy) can restart or
//! upgrade without killing running sessions. Talks to `voleryd` over a Unix
//! socket (JSON lines, owner-only permissions). Events are buffered until
//! `voleryd` acknowledges them, so nothing is lost across a `voleryd` restart.
//! If sessiond itself restarts (reboot, crash), it resumes sessions through ACP
//! `session/resume` where the agent supports it; otherwise they end as lost.

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, mpsc},
};

use crate::agent::{self, Cmd, SessEvent, StartSpec};

/// voleryd → sessiond.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToSessiond {
    /// Replays unacknowledged events, then reports running sessions.
    Hello,
    Start { sid: String, start: StartSpec },
    Prompt {
        sid: String,
        text: String,
        #[serde(default)]
        images: Vec<volery_protocol::payload::Attachment>,
    },
    SetMode { sid: String, mode_id: String },
    SetConfig { sid: String, config_id: String, value: serde_json::Value },
    TerminalInput { sid: String, data: Vec<u8> },
    TerminalResize {
        sid: String,
        cols: u16,
        rows: u16,
        #[serde(default)]
        attach: bool,
    },
    Cancel { sid: String },
    Close { sid: String },
    Permission { sid: String, ask_id: String, allow: bool },
    /// Everything up to and including `seq` is safely handled.
    Ack { seq: u64 },
    /// The device left the account: end every session, forget them (nothing
    /// is resumed) and exit.
    Shutdown,
}

/// sessiond → voleryd.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum FromSessiond {
    Event { seq: u64, sid: String, ev: SessEvent },
    /// Sent after `Hello`: sessions alive right now, and permission questions still open.
    Running { sids: Vec<String>, open_asks: Vec<(String, String)> },
    /// Not sent by sessiond: the client reports that the link dropped.
    #[serde(skip)]
    Disconnected,
}

pub fn socket_path() -> PathBuf {
    crate::config::home().join("sessiond.sock")
}

fn state_path() -> PathBuf {
    crate::config::home().join("sessiond.json")
}

/// Persisted so sessions can be resumed after sessiond restarts.
#[derive(Clone, Serialize, Deserialize)]
struct Persisted {
    sid: String,
    start: StartSpec,
    acp_session: Option<String>,
    /// A turn was running (a restart interrupts it).
    #[serde(default)]
    busy: bool,
    /// The agent said it can't continue this session in a new process.
    #[serde(default)]
    no_resume: bool,
}

/// The session's current mode and option values, from its controls record:
/// re-applied when the session is resumed after a restart, so a mode the
/// person changed since the chat started stays changed.
fn current_choices(modes: Option<&serde_json::Value>, options: Option<&serde_json::Value>) -> Option<volery_protocol::payload::StartChoices> {
    let mode = modes.and_then(|m| m.get("currentModeId")).and_then(serde_json::Value::as_str).map(str::to_owned);
    let config: Vec<(String, serde_json::Value)> = options
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let id = o.get("id")?.as_str()?.to_owned();
            let v = o.get("currentValue").filter(|v| v.is_string() || v.is_boolean())?.clone();
            Some((id, v))
        })
        .collect();
    (mode.is_some() || !config.is_empty()).then_some(volery_protocol::payload::StartChoices { mode, config })
}

const MAX_BUFFER: usize = 20_000;

struct Shared {
    pool: Arc<agent::Pool>,
    sessions: HashMap<String, (mpsc::UnboundedSender<Cmd>, Persisted)>,
    open_asks: Vec<(String, String)>,
    buffer: Vec<(u64, String, SessEvent)>,
    next_seq: u64,
    out: Option<mpsc::UnboundedSender<FromSessiond>>,
}

impl Shared {
    fn persist(&self) {
        let v: Vec<&Persisted> = self.sessions.values().map(|(_, p)| p).filter(|p| !p.start.probe).collect();
        if let Ok(b) = serde_json::to_vec(&v) {
            let path = state_path();
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(tmp, path);
            }
        }
    }

    fn set_busy(&mut self, sid: &str, busy: bool) {
        if let Some((_, p)) = self.sessions.get_mut(sid)
            && p.busy != busy
        {
            p.busy = busy;
            self.persist();
        }
    }

    fn emit(&mut self, sid: &str, ev: SessEvent) {
        match &ev {
            SessEvent::Started { acp_session, resumable, .. } => {
                // Terminals have no ACP session: they end with sessiond instead of resuming.
                if let Some((_, p)) = self.sessions.get_mut(sid)
                    && !acp_session.is_empty()
                {
                    p.acp_session = Some(acp_session.clone());
                    p.no_resume = *resumable == Some(false);
                }
                self.persist();
            }
            SessEvent::Ended { .. } | SessEvent::Failed { .. } => {
                self.sessions.remove(sid);
                self.open_asks.retain(|(s, _)| s != sid);
                self.persist();
            }
            SessEvent::Permission { ask_id, .. } => self.open_asks.push((sid.to_owned(), ask_id.clone())),
            SessEvent::PermissionGone { ask_ids, .. } => self.open_asks.retain(|(s, a)| !(s == sid && ask_ids.contains(a))),
            SessEvent::TurnEnd { queued: 0, .. } => self.set_busy(sid, false),
            SessEvent::Record { payload: volery_protocol::Payload::SessionControls { modes, config_options, .. } } => {
                if let Some((_, p)) = self.sessions.get_mut(sid)
                    && let Some(c) = current_choices(modes.as_ref(), config_options.as_ref())
                    && p.start.initial.as_ref() != Some(&c)
                {
                    p.start.initial = Some(c);
                    self.persist();
                }
            }
            _ => {}
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.buffer.len() >= MAX_BUFFER {
            // Under pressure, drop the oldest live updates first; records are never dropped.
            if let Some(i) = self.buffer.iter().position(|(_, _, e)| matches!(e, SessEvent::Live { .. })) {
                self.buffer.remove(i);
            }
        }
        self.buffer.push((seq, sid.to_owned(), ev.clone()));
        if let Some(out) = &self.out
            && out.send(FromSessiond::Event { seq, sid: sid.to_owned(), ev }).is_err()
        {
            self.out = None;
        }
    }
}

fn start_session(shared: &Arc<Mutex<Shared>>, sid: String, start: StartSpec, me: &mut Shared) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let busy = start.prompt.is_some();
    me.sessions.insert(sid.clone(), (cmd_tx, Persisted { sid: sid.clone(), start: start.clone(), acp_session: start.resume.clone(), busy, no_resume: false }));
    me.persist();
    if start.spec.id == crate::terminal::AGENT_ID {
        tokio::spawn(crate::terminal::run(start, cmd_rx, ev_tx));
    } else {
        tokio::spawn(agent::run(me.pool.clone(), start, cmd_rx, ev_tx));
    }
    let sh = shared.clone();
    tokio::spawn(async move {
        while let Some(ev) = ev_rx.recv().await {
            sh.lock().await.emit(&sid, ev);
        }
    });
}

/// Runs the supervisor until killed.
pub async fn main() {
    let path = socket_path();
    if crate::ipc::connect(&path).await.is_ok() {
        eprintln!("sessiond is already running");
        return;
    }
    let mut listener = match crate::ipc::Listener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("sessiond: {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    let _ = std::fs::write(crate::config::home().join(VERSION_FILE), crate::update::VERSION);
    let _ = std::fs::write(crate::config::home().join("sessiond.pid"), std::process::id().to_string());
    let shared = Arc::new(Mutex::new(Shared { pool: Arc::default(), sessions: HashMap::new(), open_asks: vec![], buffer: vec![], next_seq: 1, out: None }));

    // Resume what was running before we stopped.
    let previous: Vec<Persisted> = std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    {
        let mut me = shared.lock().await;
        for p in previous {
            match p.acp_session.clone() {
                Some(acp) if !p.start.probe => {
                    let mut start = p.start.clone();
                    start.prompt = None;
                    start.resume = Some(acp);
                    start_session(&shared, p.sid.clone(), start, &mut me);
                    if p.busy {
                        // The turn that was running is gone: say so, and let the session be idle.
                        me.emit(&p.sid, SessEvent::Record { payload: volery_protocol::Payload::Error { message: "The device restarted while the agent was working; that reply was interrupted.".into() } });
                        me.emit(&p.sid, SessEvent::TurnEnd { stop: "cancelled".into(), queued: 0 });
                    }
                }
                Some(_) => {}
                None => me.emit(&p.sid, SessEvent::Ended { reason: "lost when the device restarted".into() }),
            }
        }
    }

    // Stopped from outside: agents have process groups of their own and would
    // keep running with nobody listening. Their chats resume on the next start.
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        let sh = shared.clone();
        tokio::spawn(async move {
            term.recv().await;
            let pool = sh.lock().await.pool.clone();
            pool.kill_all();
            std::process::exit(0);
        });
    }

    loop {
        let Ok(stream) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let sh = shared.clone();
        tokio::spawn(async move { serve(stream, sh).await });
    }
}

async fn serve(stream: crate::ipc::Stream, shared: Arc<Mutex<Shared>>) {
    let (r, mut w) = stream.into_split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<FromSessiond>();
    let writer = tokio::spawn(async move {
        while let Some(m) = out_rx.recv().await {
            let mut line = serde_json::to_vec(&m).unwrap_or_default();
            line.push(b'\n');
            if w.write_all(&line).await.is_err() {
                break;
            }
        }
    });
    let mut lines = BufReader::new(r).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<ToSessiond>(&line) else { continue };
        if matches!(msg, ToSessiond::Shutdown) {
            shutdown(&shared).await;
        }
        let mut me = shared.lock().await;
        match msg {
            ToSessiond::Shutdown => {}
            ToSessiond::Hello => {
                // One voleryd at a time: the newest connection takes over.
                me.out = Some(out_tx.clone());
                for (seq, sid, ev) in me.buffer.clone() {
                    let _ = out_tx.send(FromSessiond::Event { seq, sid, ev });
                }
                let _ = out_tx.send(FromSessiond::Running { sids: me.sessions.keys().cloned().collect(), open_asks: me.open_asks.clone() });
            }
            ToSessiond::Ack { seq } => me.buffer.retain(|(s, _, _)| *s > seq),
            ToSessiond::Start { sid, start } => {
                if !me.sessions.contains_key(&sid) {
                    start_session(&shared, sid, start, &mut me);
                }
            }
            ToSessiond::Prompt { sid, text, images } => {
                me.set_busy(&sid, true);
                send(&me, &sid, Cmd::Prompt(text, images));
            }
            ToSessiond::SetMode { sid, mode_id } => send(&me, &sid, Cmd::SetMode(mode_id)),
            ToSessiond::SetConfig { sid, config_id, value } => send(&me, &sid, Cmd::SetConfig(config_id, value)),
            ToSessiond::TerminalInput { sid, data } => send(&me, &sid, Cmd::TerminalInput(data)),
            ToSessiond::TerminalResize { sid, cols, rows, attach } => send(&me, &sid, Cmd::TerminalResize(cols, rows, attach)),
            ToSessiond::Cancel { sid } => send(&me, &sid, Cmd::Cancel),
            ToSessiond::Close { sid } => send(&me, &sid, Cmd::Close),
            ToSessiond::Permission { sid, ask_id, allow } => {
                me.open_asks.retain(|(s, a)| !(s == &sid && a == &ask_id));
                send(&me, &sid, Cmd::Permission { ask_id, allow });
            }
        }
    }
    writer.abort();
}

/// Ends every session (stopping their agents), forgets them and exits.
async fn shutdown(shared: &Arc<Mutex<Shared>>) -> ! {
    eprintln!("sessiond: the device left the account; ending every session");
    {
        let me = shared.lock().await;
        for (tx, _) in me.sessions.values() {
            let _ = tx.send(Cmd::Close);
        }
    }
    // Agents get a moment to exit cleanly before their process groups are killed.
    for _ in 0..80 {
        if shared.lock().await.sessions.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    forget_files();
    std::process::exit(0);
}

fn forget_files() {
    let home = crate::config::home();
    for f in ["sessiond.json", "sessiond.tmp", "sessiond.pid"] {
        let _ = std::fs::remove_file(home.join(f));
    }
    let _ = std::fs::remove_file(socket_path());
}

/// For `voleryd leave` and a revoked device: stops sessiond (ending every
/// session) if it is running, and makes sure nothing is resumed later.
/// False if a sessiond is still running (its files are then kept, so it can
/// still be reached and stopped).
pub async fn shutdown_running() -> bool {
    if let Ok(mut s) = crate::ipc::connect(&socket_path()).await {
        let mut line = serde_json::to_vec(&ToSessiond::Shutdown).unwrap_or_default();
        line.push(b'\n');
        if s.write_all(&line).await.is_ok() {
            // sessiond closes the connection when it exits.
            let mut buf = [0u8; 4096];
            let exited = tokio::time::timeout(Duration::from_secs(12), async {
                use tokio::io::AsyncReadExt;
                while matches!(s.read(&mut buf).await, Ok(n) if n > 0) {}
            })
            .await
            .is_ok();
            if exited {
                forget_files();
                return true;
            }
        }
    }
    // Unreachable, or it ignored the request (a sessiond from before an update).
    stop_by_pid().await
}

/// The pid of the running sessiond, if one runs for this state folder.
pub fn running_pid() -> Option<i32> {
    std::fs::read_to_string(crate::config::home().join("sessiond.pid")).ok().and_then(|p| p.trim().parse::<i32>().ok()).filter(|p| *p > 1 && is_sessiond(*p))
}

/// The version of voleryd the running sessiond was started from.
const VERSION_FILE: &str = "sessiond.version";

/// Whether a sessiond from another version is running (one from before
/// versions were recorded counts).
pub fn outdated() -> bool {
    running_pid().is_some() && std::fs::read_to_string(crate::config::home().join(VERSION_FILE)).map(|v| v.trim() != crate::update::VERSION).unwrap_or(true)
}

/// Whether the sessiond that's running holds chats to read-only. One from an older
/// voleryd would start them as ordinary chats; it keeps running for a while after an update.
pub fn enforces_read_only() -> bool {
    if !outdated() {
        return true;
    }
    let v = std::fs::read_to_string(crate::config::home().join(VERSION_FILE)).unwrap_or_default();
    let mut n = v.trim().split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0)) >= (0, 1, 17)
}

/// Stops sessiond but keeps its saved sessions: the next one (voleryd starts
/// it when the link drops) resumes them. Used to move it to a new version.
pub fn restart() {
    if let Some(pid) = running_pid() {
        tracing::info!("restarting the session supervisor to finish an update");
        crate::procs::stop(pid, false);
    }
}

/// Whether sessiond has chats open (its saved session list isn't empty).
pub fn has_open_sessions() -> bool {
    std::fs::read_to_string(state_path()).is_ok_and(|s| !matches!(s.split_whitespace().collect::<String>().as_str(), "" | "[]"))
}

/// Whether restarting sessiond now would lose something: a reply in progress,
/// a chat that can't be reopened, or a command running in a terminal.
pub fn restart_would_interrupt() -> bool {
    let Ok(b) = std::fs::read(state_path()) else { return false };
    let Ok(sessions) = serde_json::from_slice::<Vec<Persisted>>(&b) else { return true };
    let mut shells = false;
    for p in &sessions {
        if p.start.spec.id == crate::terminal::AGENT_ID {
            // A sign-in is a command of its own; a shell may just be at its prompt.
            if !p.start.spec.command.is_empty() {
                return true;
            }
            shells = true;
        } else if p.busy || p.acp_session.is_none() || (p.no_resume && active_within(Duration::from_secs(6 * 3600))) {
            // A chat that can't be resumed (the built-in orchestrator) blocks
            // while it's in use, but not for ever.
            return true;
        }
    }
    shells && running_pid().is_some_and(crate::procs::has_foreground_job)
}

/// Whether any chat here has done something in the last `window`.
fn active_within(window: Duration) -> bool {
    std::fs::metadata(state_path()).and_then(|m| m.modified()).map_or(true, |t| t.elapsed().map_or(true, |e| e < window))
}

/// Stops the sessiond recorded in `sessiond.pid` with a signal, but only if
/// that process really is a `voleryd sessiond` (after a crash or a reboot the
/// pid may belong to anything). Removes its files once it's gone.
async fn stop_by_pid() -> bool {
    let pid = std::fs::read_to_string(crate::config::home().join("sessiond.pid")).ok().and_then(|p| p.trim().parse::<i32>().ok()).filter(|p| *p > 1);
    let Some(pid) = pid.filter(|p| is_sessiond(*p)) else {
        // Nothing of ours runs under that pid: the files are stale.
        forget_files();
        return true;
    };
    for (force, wait) in [(false, 50), (true, 20)] {
        crate::procs::stop(pid, force);
        for _ in 0..wait {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !is_sessiond(pid) {
                forget_files();
                return true;
            }
        }
    }
    false
}

/// Whether `pid` runs `voleryd sessiond`.
fn is_sessiond(pid: i32) -> bool {
    crate::procs::is_voleryd(pid, "sessiond")
}

fn send(me: &Shared, sid: &str, cmd: Cmd) {
    if let Some((tx, _)) = me.sessions.get(sid) {
        let _ = tx.send(cmd);
    }
}

/// voleryd side: connects to sessiond (starting it if needed) and forwards messages.
pub struct Client {
    tx: mpsc::UnboundedSender<ToSessiond>,
    /// False once the link dropped (sessiond exited or crashed).
    open: Arc<std::sync::atomic::AtomicBool>,
    /// Messages that couldn't be delivered, to send again after reconnecting.
    unsent: Arc<std::sync::Mutex<Vec<ToSessiond>>>,
}

impl Client {
    /// Starts sessiond as a separate process group if it isn't running, so it
    /// survives `voleryd` restarts (the service unit must not kill the whole group).
    async fn ensure_running() -> Result<crate::ipc::Stream, String> {
        if let Ok(s) = crate::ipc::connect(&socket_path()).await {
            return Ok(s);
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new(exe);
        let log = std::fs::OpenOptions::new().create(true).append(true).open(crate::config::home().join("sessiond.log")).map_err(|e| format!("sessiond log: {e}"))?;
        cmd.arg("sessiond").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log);
        crate::procs::detach(&mut cmd);
        cmd.spawn().map_err(|e| format!("start sessiond: {e}"))?;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Ok(s) = crate::ipc::connect(&socket_path()).await {
                return Ok(s);
            }
        }
        Err("sessiond didn't start".into())
    }

    /// Connects and pumps messages from sessiond into `events` until the link
    /// drops (then sends [`FromSessiond::Disconnected`]). `resend` (from the
    /// previous link's [`Client::take_unsent`]) goes first, before `Hello`, so
    /// sessiond's answer already counts the sessions it starts.
    pub async fn connect(events: mpsc::UnboundedSender<FromSessiond>, resend: Vec<ToSessiond>) -> Result<Self, String> {
        let stream = Self::ensure_running().await?;
        let (r, mut w) = stream.into_split();
        let (tx, mut rx) = mpsc::unbounded_channel::<ToSessiond>();
        let open = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let unsent: Arc<std::sync::Mutex<Vec<ToSessiond>>> = Arc::default();
        let (o, u) = (open.clone(), unsent.clone());
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                let mut line = serde_json::to_vec(&m).unwrap_or_default();
                line.push(b'\n');
                if w.write_all(&line).await.is_err() {
                    o.store(false, std::sync::atomic::Ordering::Relaxed);
                    let mut u = u.lock().unwrap_or_else(|e| e.into_inner());
                    u.push(m);
                    rx.close();
                    while let Ok(m) = rx.try_recv() {
                        u.push(m);
                    }
                    break;
                }
            }
        });
        let o = open.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(m) = serde_json::from_str::<FromSessiond>(&line)
                    && events.send(m).is_err()
                {
                    return;
                }
            }
            o.store(false, std::sync::atomic::Ordering::Relaxed);
            let _ = events.send(FromSessiond::Disconnected);
        });
        let c = Self { tx, open, unsent };
        for m in resend {
            if !matches!(m, ToSessiond::Hello | ToSessiond::Ack { .. }) {
                c.send(m);
            }
        }
        c.send(ToSessiond::Hello);
        Ok(c)
    }

    pub fn send(&self, m: ToSessiond) {
        if let Err(e) = self.tx.send(m) {
            self.unsent.lock().unwrap_or_else(|e| e.into_inner()).push(e.0);
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.load(std::sync::atomic::Ordering::Relaxed) && !self.tx.is_closed()
    }

    /// Messages this link failed to deliver.
    pub fn take_unsent(&self) -> Vec<ToSessiond> {
        std::mem::take(&mut *self.unsent.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Asks sessiond to end every session and exit; waits (a few seconds at
    /// most) until it has. False if it is still running.
    pub async fn shutdown(&self) -> bool {
        self.send(ToSessiond::Shutdown);
        for _ in 0..120 {
            if !self.is_open() {
                forget_files();
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        // It ignored the request (a sessiond from before an update).
        stop_by_pid().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use volery_protocol::Payload;

    #[test]
    fn current_settings_are_kept_for_a_resume() {
        let modes = serde_json::json!({"currentModeId": "default", "availableModes": []});
        let options = serde_json::json!([
            {"id": "model", "type": "select", "currentValue": "opus"},
            {"id": "thinking", "type": "boolean", "currentValue": true},
            {"id": "unset", "type": "select"}
        ]);
        let c = current_choices(Some(&modes), Some(&options)).unwrap();
        assert_eq!(c.mode.as_deref(), Some("default"));
        assert_eq!(c.config, vec![("model".into(), serde_json::json!("opus")), ("thinking".into(), serde_json::json!(true))]);
        assert!(current_choices(None, None).is_none());
    }

    #[test]
    fn only_a_voleryd_sessiond_is_signalled() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(crate::procs::is_voleryd_cmdline(&a(&["/home/me/.local/bin/voleryd", "sessiond"]), "sessiond"));
        assert!(crate::procs::is_voleryd_cmdline(&a(&["voleryd", "sessiond"]), "sessiond"));
        assert!(!crate::procs::is_voleryd_cmdline(&a(&["/usr/bin/voleryd", "run"]), "sessiond"));
        assert!(!crate::procs::is_voleryd_cmdline(&a(&["/usr/bin/postgres", "sessiond"]), "sessiond"));
        assert!(!crate::procs::is_voleryd_cmdline(&a(&[]), "sessiond"));
        // This test's own process isn't one.
        assert!(!is_sessiond(std::process::id() as i32));
    }

    #[test]
    fn events_survive_json() {
        for ev in [
            SessEvent::Record { payload: Payload::AgentMessage { parent: None, text: "hi".into() } },
            SessEvent::TurnEnd { stop: "end_turn".into(), queued: 0 },
            SessEvent::PermissionGone { ask_ids: vec!["a1".into()], reason: "stopped".into() },
            SessEvent::Record { payload: Payload::Plan { entries: vec![] } },
        ] {
            let m = FromSessiond::Event { seq: 1, sid: "x".into(), ev };
            let line = serde_json::to_string(&m).unwrap();
            serde_json::from_str::<FromSessiond>(&line).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    }
}

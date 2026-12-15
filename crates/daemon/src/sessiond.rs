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
    net::{UnixListener, UnixStream},
    sync::{Mutex, mpsc},
};

use crate::agent::{self, Cmd, SessEvent, StartSpec};

/// voleryd → sessiond.
#[derive(Debug, Serialize, Deserialize)]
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
    TerminalResize { sid: String, cols: u16, rows: u16 },
    Cancel { sid: String },
    Close { sid: String },
    Permission { sid: String, ask_id: String, allow: bool },
    /// Everything up to and including `seq` is safely handled.
    Ack { seq: u64 },
}

/// sessiond → voleryd.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum FromSessiond {
    Event { seq: u64, sid: String, ev: SessEvent },
    /// Sent after `Hello`: sessions alive right now, and permission questions still open.
    Running { sids: Vec<String>, open_asks: Vec<(String, String)> },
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
        let v: Vec<&Persisted> = self.sessions.values().map(|(_, p)| p).collect();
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

    fn emit(&mut self, sid: &str, ev: SessEvent) {
        match &ev {
            SessEvent::Started { acp_session, .. } => {
                // Terminals have no ACP session: they end with sessiond instead of resuming.
                if let Some((_, p)) = self.sessions.get_mut(sid)
                    && !acp_session.is_empty()
                {
                    p.acp_session = Some(acp_session.clone());
                }
                self.persist();
            }
            SessEvent::Ended { .. } | SessEvent::Failed { .. } => {
                self.sessions.remove(sid);
                self.open_asks.retain(|(s, _)| s != sid);
                self.persist();
            }
            SessEvent::Permission { ask_id, .. } => self.open_asks.push((sid.to_owned(), ask_id.clone())),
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
    me.sessions.insert(sid.clone(), (cmd_tx, Persisted { sid: sid.clone(), start: start.clone(), acp_session: start.resume.clone() }));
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
    if UnixStream::connect(&path).await.is_ok() {
        eprintln!("sessiond is already running");
        return;
    }
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("sessiond: {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    let _ = std::fs::write(crate::config::home().join("sessiond.pid"), std::process::id().to_string());
    let shared = Arc::new(Mutex::new(Shared { pool: Arc::default(), sessions: HashMap::new(), open_asks: vec![], buffer: vec![], next_seq: 1, out: None }));

    // Resume what was running before we stopped.
    let previous: Vec<Persisted> = std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    {
        let mut me = shared.lock().await;
        for p in previous {
            match p.acp_session.clone() {
                Some(acp) => {
                    let mut start = p.start.clone();
                    start.prompt = None;
                    start.resume = Some(acp);
                    start_session(&shared, p.sid.clone(), start, &mut me);
                }
                None => me.emit(&p.sid, SessEvent::Ended { reason: "lost when the device restarted".into() }),
            }
        }
    }

    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let sh = shared.clone();
        tokio::spawn(async move { serve(stream, sh).await });
    }
}

async fn serve(stream: UnixStream, shared: Arc<Mutex<Shared>>) {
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
        let mut me = shared.lock().await;
        match msg {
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
            ToSessiond::Prompt { sid, text, images } => send(&me, &sid, Cmd::Prompt(text, images)),
            ToSessiond::SetMode { sid, mode_id } => send(&me, &sid, Cmd::SetMode(mode_id)),
            ToSessiond::SetConfig { sid, config_id, value } => send(&me, &sid, Cmd::SetConfig(config_id, value)),
            ToSessiond::TerminalInput { sid, data } => send(&me, &sid, Cmd::TerminalInput(data)),
            ToSessiond::TerminalResize { sid, cols, rows } => send(&me, &sid, Cmd::TerminalResize(cols, rows)),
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

fn send(me: &Shared, sid: &str, cmd: Cmd) {
    if let Some((tx, _)) = me.sessions.get(sid) {
        let _ = tx.send(cmd);
    }
}

/// voleryd side: connects to sessiond (starting it if needed) and forwards messages.
pub struct Client {
    tx: mpsc::UnboundedSender<ToSessiond>,
}

impl Client {
    /// Starts sessiond as a separate process group if it isn't running, so it
    /// survives `voleryd` restarts (the service unit must not kill the whole group).
    async fn ensure_running() -> Result<UnixStream, String> {
        if let Ok(s) = UnixStream::connect(socket_path()).await {
            return Ok(s);
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new(exe);
        let log = std::fs::OpenOptions::new().create(true).append(true).open(crate::config::home().join("sessiond.log")).map_err(|e| format!("sessiond log: {e}"))?;
        cmd.arg("sessiond").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        cmd.spawn().map_err(|e| format!("start sessiond: {e}"))?;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Ok(s) = UnixStream::connect(socket_path()).await {
                return Ok(s);
            }
        }
        Err("sessiond didn't start".into())
    }

    /// Connects and pumps messages from sessiond into `events` until the link drops.
    pub async fn connect(events: mpsc::UnboundedSender<FromSessiond>) -> Result<Self, String> {
        let stream = Self::ensure_running().await?;
        let (r, mut w) = stream.into_split();
        let (tx, mut rx) = mpsc::unbounded_channel::<ToSessiond>();
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                let mut line = serde_json::to_vec(&m).unwrap_or_default();
                line.push(b'\n');
                if w.write_all(&line).await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(m) = serde_json::from_str::<FromSessiond>(&line)
                    && events.send(m).is_err()
                {
                    break;
                }
            }
        });
        let c = Self { tx };
        c.send(ToSessiond::Hello);
        Ok(c)
    }

    pub fn send(&self, m: ToSessiond) {
        let _ = self.tx.send(m);
    }

    pub fn is_open(&self) -> bool {
        !self.tx.is_closed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use volery_protocol::Payload;

    #[test]
    fn events_survive_json() {
        for ev in [
            SessEvent::Record { payload: Payload::AgentMessage { text: "hi".into() } },
            SessEvent::TurnEnd { stop: "end_turn".into() },
            SessEvent::Record { payload: Payload::Plan { entries: vec![] } },
        ] {
            let m = FromSessiond::Event { seq: 1, sid: "x".into(), ev };
            let line = serde_json::to_string(&m).unwrap();
            serde_json::from_str::<FromSessiond>(&line).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    }
}

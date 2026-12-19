//! Interactive terminals (DESIGN.md §9): a login shell in a PTY (ConPTY on
//! Windows), run by `sessiond` as a session with agent id `terminal`, so it
//! survives `voleryd` restarts like agent sessions do. Keystrokes arrive as
//! `TerminalInput`, output leaves as live events, and a screen snapshot is
//! recorded now and then so a reloaded browser can redraw it.

use std::{
    io::ErrorKind,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde_json::json;
use tokio::sync::mpsc;
use volery_protocol::Payload;

use crate::agent::{Cmd, SessEvent, StartSpec};

/// Agent id of terminal sessions.
pub const AGENT_ID: &str = "terminal";
/// Output is sent at most this often, so a busy program doesn't flood the server.
const OUTPUT_EVERY: Duration = Duration::from_millis(40);
/// How long output that follows a quiet spell waits for the rest of its burst.
const OUTPUT_GATHER: Duration = Duration::from_millis(4);
/// Scrollback kept for snapshots.
const KEEP: usize = 128 * 1024;
const SNAPSHOT_EVERY: Duration = Duration::from_secs(10);
/// A new terminal's first output (the prompt) is usually printed before the
/// browser that opened it is listening, and live output isn't kept. So while
/// the terminal is new and nobody has typed, a snapshot is also saved each time
/// the output settles.
const NEW_FOR: Duration = Duration::from_secs(15);
const SETTLED: Duration = Duration::from_millis(300);

/// Runs the shell until it exits or the session is closed.
pub async fn run(start: StartSpec, mut cmd_rx: mpsc::UnboundedReceiver<Cmd>, ev: mpsc::UnboundedSender<SessEvent>) {
    // A login shell, or a given command (an agent's sign-in).
    let (prog, args) = match start.spec.command.split_first() {
        Some((p, a)) => (p.clone(), a.to_vec()),
        None => crate::pty::default_shell(),
    };
    let mut env = vec![("TERM", "xterm-256color"), ("COLORTERM", "truecolor")];
    if !start.spec.command.is_empty() {
        // An agent's sign-in: the person is in a browser elsewhere, so print the
        // sign-in link rather than opening a browser on the device (Cursor and others).
        env.push(("NO_OPEN_BROWSER", "1"));
    }
    // PTY reads and writes block, so two threads do them; both let go of the
    // PTY when the terminal ends (`stop`, or the end of its output).
    let stop = Arc::new(AtomicBool::new(false));
    let crate::pty::Spawned { mut pty, mut reader, mut writer } = match crate::pty::spawn(&prog, &args, &start.cwd, &env, (100, 30), stop.clone()) {
        Ok(s) => s,
        Err(e) => {
            let _ = ev.send(SessEvent::Failed { error: format!("no terminal could be started on this device ({prog}: {e})") });
            return;
        }
    };
    let _ = ev.send(SessEvent::Started { agent_name: Some("Terminal".into()), acp_session: String::new(), resumable: None });

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (in_tx, in_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
    std::thread::spawn(move || {
        while let Ok(data) = in_rx.recv() {
            if writer.write_all(&data).is_err() {
                break;
            }
        }
    });
    let mut scrollback: Vec<u8> = Vec::new();
    let mut dirty = false;
    let mut pending: Vec<u8> = Vec::new();
    let mut flush = tokio::time::interval(Duration::from_millis(40));
    let mut snap = tokio::time::interval(SNAPSHOT_EVERY);
    let opened = tokio::time::Instant::now();
    let mut last_output = opened;
    let mut typed = false;
    let mut last_sent = opened;
    // When `pending` is due to be sent.
    let mut send_at: Option<tokio::time::Instant> = None;

    let reason = loop {
        tokio::select! {
            c = cmd_rx.recv() => match c {
                Some(Cmd::TerminalInput(data)) => {
                    typed = true;
                    if in_tx.send(data).is_err() {
                        break "the terminal closed".to_owned();
                    }
                }
                Some(Cmd::TerminalResize(cols, rows, attach)) => {
                    pty.resize(cols.clamp(2, 1000), rows.clamp(2, 500));
                    if attach {
                        // A browser just opened this terminal: give it the screen as it is now (not
                        // a saved copy up to ten seconds old), and drop output it would see twice.
                        pending.clear();
                        send_at = None;
                        let _ = ev.send(SessEvent::Live { updates: vec![json!({ "sessionUpdate": "terminal_replay", "data": B64.encode(&scrollback) })] });
                    }
                }
                Some(Cmd::Close) | None => break "closed".to_owned(),
                Some(_) => {}
            },
            o = out_rx.recv() => match o {
                Some(bytes) => {
                    scrollback.extend_from_slice(&bytes);
                    if scrollback.len() > KEEP {
                        scrollback.drain(..scrollback.len() - KEEP);
                    }
                    pending.extend_from_slice(&bytes);
                    last_output = tokio::time::Instant::now();
                    send_at.get_or_insert_with(|| (last_output + OUTPUT_GATHER).max(last_sent + OUTPUT_EVERY));
                    dirty = true;
                }
                None => {
                    // The PTY closed: the program has exited or is about to.
                    let mut code = None;
                    for _ in 0..20 {
                        if let Some(c) = pty.try_wait() {
                            code = c;
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    break match code { Some(0) | None => "the shell exited".to_owned(), Some(c) => format!("the shell exited with code {c}") };
                }
            },
            _ = tokio::time::sleep_until(send_at.unwrap_or(opened)), if send_at.is_some() => {
                send_at = None;
                last_sent = tokio::time::Instant::now();
                if !pending.is_empty() {
                    let data = B64.encode(std::mem::take(&mut pending));
                    let _ = ev.send(SessEvent::Live { updates: vec![json!({ "sessionUpdate": "terminal_output", "data": data })] });
                }
            }
            _ = flush.tick() => {
                // Backstop: the program may exit while something still holds the PTY open.
                if let Some(code) = pty.try_wait() {
                    // What it printed just before exiting may still be on its way from
                    // the reader thread: collect it (until the output ends, or briefly).
                    let until = tokio::time::Instant::now() + Duration::from_millis(500);
                    while let Ok(Some(bytes)) = tokio::time::timeout_at(until, out_rx.recv()).await {
                        scrollback.extend_from_slice(&bytes);
                        pending.extend_from_slice(&bytes);
                    }
                    if scrollback.len() > KEEP {
                        scrollback.drain(..scrollback.len() - KEEP);
                    }
                    if !pending.is_empty() {
                        let _ = ev.send(SessEvent::Live { updates: vec![json!({ "sessionUpdate": "terminal_output", "data": B64.encode(std::mem::take(&mut pending)) })] });
                    }
                    break match code { Some(0) | None => "the program exited".to_owned(), Some(c) => format!("the program exited with code {c}") };
                }
                if dirty && !typed && opened.elapsed() < NEW_FOR && last_output.elapsed() >= SETTLED {
                    dirty = false;
                    let _ = ev.send(SessEvent::Record { payload: Payload::TerminalSnapshot { data: B64.encode(&scrollback) } });
                }
            }
            _ = snap.tick() => {
                if dirty {
                    dirty = false;
                    let _ = ev.send(SessEvent::Record { payload: Payload::TerminalSnapshot { data: B64.encode(&scrollback) } });
                }
            }
        }
    };
    if !pending.is_empty() {
        let _ = ev.send(SessEvent::Live { updates: vec![json!({ "sessionUpdate": "terminal_output", "data": B64.encode(&pending) })] });
    }
    let _ = ev.send(SessEvent::Record { payload: Payload::TerminalSnapshot { data: B64.encode(&scrollback) } });
    // Let go of the PTY (the threads drop their copies shortly), so anything
    // still holding it sees the hangup, and end the session's processes.
    stop.store(true, Ordering::Relaxed);
    drop(in_tx);
    pty.hang_up().await;
    let _ = ev.send(SessEvent::Ended { reason });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentSpec;

    #[cfg(unix)]
    fn alive(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, r)| r.split_whitespace().next() != Some("Z")))
    }

    /// What a new shell prints is saved straight away, for a browser that
    /// wasn't listening yet when it was printed.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_terminals_prompt_is_saved_at_once() {
        let command = vec!["/bin/sh".into(), "-c".into(), "printf volery-prompt; sleep 30".into()];
        let spec = AgentSpec { id: AGENT_ID.into(), name: "Terminal".into(), command, login: None, status: None };
        let start = StartSpec { spec, cwd: std::env::temp_dir(), prompt: None, mcp: vec![], resume: None, initial: None, probe: false, read_only: false };
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(start, cmd_rx, ev_tx));
        let saved = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = ev_rx.recv().await {
                if let SessEvent::Record { payload: Payload::TerminalSnapshot { data } } = ev
                    && B64.decode(data).unwrap().windows(13).any(|w| w == b"volery-prompt")
                {
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(saved, Ok(true), "no snapshot with the prompt within 5 seconds");
        let _ = cmd_tx.send(Cmd::Close);
        task.await.unwrap();
    }

    /// A program's output comes back through the terminal (PTY, or ConPTY on
    /// Windows), and the session ends when the program does.
    #[tokio::test]
    async fn output_arrives_and_the_session_ends() {
        let command: Vec<String> = if cfg!(windows) { vec!["cmd.exe".into(), "/c".into(), "echo volery-pty-ok".into()] } else { vec!["/bin/sh".into(), "-c".into(), "echo volery-pty-ok".into()] };
        let spec = AgentSpec { id: AGENT_ID.into(), name: "Terminal".into(), command, login: None, status: None };
        let start = StartSpec { spec, cwd: std::env::temp_dir(), prompt: None, mcp: vec![], resume: None, initial: None, probe: false, read_only: false };
        let (_cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(start, cmd_rx, ev_tx));
        let mut out = Vec::new();
        let ended = tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(ev) = ev_rx.recv().await {
                match ev {
                    SessEvent::Live { updates } => {
                        for u in updates {
                            if let Some(d) = u["data"].as_str() {
                                out.extend(B64.decode(d).unwrap());
                            }
                        }
                    }
                    SessEvent::Failed { error } => panic!("{error}"),
                    SessEvent::Ended { .. } => return true,
                    _ => {}
                }
            }
            false
        })
        .await;
        assert_eq!(ended, Ok(true), "the session never ended");
        assert!(String::from_utf8_lossy(&out).contains("volery-pty-ok"), "{:?}", String::from_utf8_lossy(&out));
        task.await.unwrap();
    }

    /// A paste the program never reads doesn't freeze the terminal, and
    /// closing it ends background jobs too (Linux: checked through /proc).
    #[cfg(unix)]
    #[tokio::test]
    async fn close_ends_jobs_even_with_unread_input() {
        let dir = std::env::temp_dir().join(format!("volery-term-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // `set -m`: the job gets its own process group, like in an interactive shell.
        let script = "set -m; sleep 300 & echo $! > job.pid; sleep 300";
        let spec = AgentSpec { id: AGENT_ID.into(), name: "Terminal".into(), command: vec!["/bin/sh".into(), "-c".into(), script.into()], login: None, status: None };
        let start = StartSpec { spec, cwd: dir.clone(), prompt: None, mcp: vec![], resume: None, initial: None, probe: false, read_only: false };
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(start, cmd_rx, ev_tx));
        let pid_file = dir.join("job.pid");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let job = loop {
            if let Some(p) = std::fs::read_to_string(&pid_file).ok().and_then(|s| s.trim().parse::<i32>().ok()) {
                break p;
            }
            assert!(tokio::time::Instant::now() < deadline, "job never started");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        // Far more than the PTY's input buffer, while nothing reads it.
        cmd_tx.send(Cmd::TerminalInput(vec![b'x'; 256 * 1024])).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        cmd_tx.send(Cmd::TerminalResize(120, 40, false)).unwrap();
        cmd_tx.send(Cmd::Close).unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(ev) = ev_rx.recv().await {
                if let SessEvent::Ended { reason } = ev {
                    return reason;
                }
            }
            String::new()
        })
        .await
        .expect("the terminal ends promptly");
        assert_eq!(ended, "closed");
        task.await.unwrap();
        if std::path::Path::new("/proc/self/stat").exists() {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while alive(job) && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(!alive(job), "background job {job} survived closing the terminal");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

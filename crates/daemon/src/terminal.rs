//! Interactive terminals (DESIGN.md §9): a login shell in a PTY, run by
//! `sessiond` as a session with agent id `terminal`, so it survives `voleryd`
//! restarts like agent sessions do. Keystrokes arrive as `TerminalInput`,
//! output leaves as live events, and a screen snapshot is recorded now and then
//! so a reloaded browser can redraw it.

use std::{
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    process::Stdio,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde_json::json;
use tokio::sync::mpsc;
use volery_protocol::Payload;

use crate::agent::{Cmd, SessEvent, StartSpec};

/// Agent id of terminal sessions.
pub const AGENT_ID: &str = "terminal";
/// Scrollback kept for snapshots.
const KEEP: usize = 128 * 1024;
const SNAPSHOT_EVERY: Duration = Duration::from_secs(10);

fn set_size(fd: &OwnedFd, cols: u16, rows: u16) {
    let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: valid fd and a properly initialised winsize.
    unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
}

fn open_pty() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: out-pointers to two ints; no name/termios/winsize requested.
    if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openpty returned two fresh descriptors we now own.
    Ok(unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) })
}

/// Runs the shell until it exits or the session is closed.
pub async fn run(start: StartSpec, mut cmd_rx: mpsc::UnboundedReceiver<Cmd>, ev: mpsc::UnboundedSender<SessEvent>) {
    let (master, slave) = match open_pty() {
        Ok(p) => p,
        Err(e) => {
            let _ = ev.send(SessEvent::Failed { error: format!("no terminal available: {e}") });
            return;
        }
    };
    set_size(&master, 100, 30);
    // A login shell, or a given command (an agent's sign-in).
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = match start.spec.command.split_first() {
        Some((prog, args)) => {
            let mut c = std::process::Command::new(prog);
            c.args(args);
            c
        }
        None => {
            let mut c = std::process::Command::new(&shell);
            c.arg("-l");
            c
        }
    };
    cmd.current_dir(&start.cwd).env("TERM", "xterm-256color").env("COLORTERM", "truecolor");
    let (Ok(i), Ok(o), Ok(e)) = (slave.try_clone(), slave.try_clone(), slave.try_clone()) else {
        let _ = ev.send(SessEvent::Failed { error: "couldn't set up the terminal".into() });
        return;
    };
    cmd.stdin(Stdio::from(i)).stdout(Stdio::from(o)).stderr(Stdio::from(e));
    // SAFETY: only async-signal-safe calls between fork and exec: a new session
    // whose controlling terminal is the PTY.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = ev.send(SessEvent::Failed { error: format!("{shell}: {e}") });
            return;
        }
    };
    // The Command still holds the PTY's child side: close every copy, or the
    // master never sees end-of-file when the program exits.
    drop(cmd);
    drop(slave);
    let _ = ev.send(SessEvent::Started { agent_name: Some("Terminal".into()), acp_session: String::new() });

    // Output: a reader thread (PTY reads block).
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let mut reader = match master.try_clone().map(std::fs::File::from) {
        Ok(f) => f,
        Err(e) => {
            let _ = ev.send(SessEvent::Failed { error: e.to_string() });
            let _ = child.kill();
            return;
        }
    };
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut writer = std::fs::File::from(master.try_clone().expect("dup pty"));
    let mut scrollback: Vec<u8> = Vec::new();
    let mut dirty = false;
    let mut pending: Vec<u8> = Vec::new();
    let mut flush = tokio::time::interval(Duration::from_millis(40));
    let mut snap = tokio::time::interval(SNAPSHOT_EVERY);

    let reason = loop {
        tokio::select! {
            c = cmd_rx.recv() => match c {
                Some(Cmd::TerminalInput(data)) => {
                    if writer.write_all(&data).is_err() {
                        break "the terminal closed".to_owned();
                    }
                }
                Some(Cmd::TerminalResize(cols, rows)) => set_size(&master, cols.clamp(2, 1000), rows.clamp(2, 500)),
                Some(Cmd::Close) | None => {
                    let _ = child.kill();
                    break "closed".to_owned();
                }
                Some(_) => {}
            },
            o = out_rx.recv() => match o {
                Some(bytes) => {
                    scrollback.extend_from_slice(&bytes);
                    if scrollback.len() > KEEP {
                        scrollback.drain(..scrollback.len() - KEEP);
                    }
                    pending.extend_from_slice(&bytes);
                    dirty = true;
                }
                None => {
                    let code = child.wait().ok().and_then(|s| s.code());
                    break match code { Some(0) | None => "the shell exited".to_owned(), Some(c) => format!("the shell exited with code {c}") };
                }
            },
            _ = flush.tick() => {
                // Backstop: the program may exit while something still holds the PTY open.
                if let Ok(Some(st)) = child.try_wait() {
                    if !pending.is_empty() {
                        let _ = ev.send(SessEvent::Live { updates: vec![json!({ "sessionUpdate": "terminal_output", "data": B64.encode(std::mem::take(&mut pending)) })] });
                    }
                    break match st.code() { Some(0) | None => "the program exited".to_owned(), Some(c) => format!("the program exited with code {c}") };
                }
                if !pending.is_empty() {
                    let data = B64.encode(std::mem::take(&mut pending));
                    let _ = ev.send(SessEvent::Live { updates: vec![json!({ "sessionUpdate": "terminal_output", "data": data })] });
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
    let _ = child.kill();
    let _ = child.wait();
    let _ = ev.send(SessEvent::Ended { reason });
}

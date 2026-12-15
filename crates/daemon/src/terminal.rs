//! Interactive terminals (DESIGN.md §9): a login shell in a PTY, run by
//! `sessiond` as a session with agent id `terminal`, so it survives `voleryd`
//! restarts like agent sessions do. Keystrokes arrive as `TerminalInput`,
//! output leaves as live events, and a screen snapshot is recorded now and then
//! so a reloaded browser can redraw it.

use std::{
    io::{ErrorKind, Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    process::Stdio,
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
/// Scrollback kept for snapshots.
const KEEP: usize = 128 * 1024;
const SNAPSHOT_EVERY: Duration = Duration::from_secs(10);
/// How often the PTY threads look at the stop flag.
const POLL_MS: i32 = 250;
/// How long the shell gets to pass the hangup on to its jobs before it is killed.
const HANGUP_GRACE: Duration = Duration::from_secs(2);

/// Waits until the descriptor is ready for `events` (or has hung up), at most `ms`.
fn wait_fd(fd: RawFd, events: libc::c_short, ms: i32) -> bool {
    let mut p = libc::pollfd { fd, events, revents: 0 };
    // SAFETY: one valid pollfd for the duration of the call.
    unsafe { libc::poll(&mut p, 1, ms) > 0 }
}

fn set_nonblocking(fd: &OwnedFd) -> std::io::Result<()> {
    // SAFETY: fcntl on a descriptor we own; only O_NONBLOCK is added.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Writes everything, waiting while the program isn't reading its input, until `stop`.
fn write_all(f: &mut std::fs::File, mut data: &[u8], stop: &AtomicBool) -> std::io::Result<()> {
    while !data.is_empty() {
        if stop.load(Ordering::Relaxed) {
            return Err(ErrorKind::Interrupted.into());
        }
        match f.write(data) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                wait_fd(f.as_raw_fd(), libc::POLLOUT, POLL_MS);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Processes in the terminal's session (Linux; elsewhere none are found).
fn session_members(sid: i32) -> Vec<i32> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return vec![] };
    dir.filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| {
            // Fields after the command name (which may contain spaces): state ppid pgrp session …
            std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(3)?.parse::<i32>().ok())) == Some(sid)
        })
        .collect()
}

/// Ends the terminal like closing a terminal window does: a hangup for the
/// shell and everything started in it (the shell passes it on to its jobs),
/// then, after a grace period, a kill for whatever of the shell's own group is left.
async fn hang_up(child: &mut std::process::Child) {
    let pid = child.id() as i32;
    for p in std::iter::once(pid).chain(session_members(pid)) {
        // SAFETY: plain kill(2); the session's processes are our own children's.
        unsafe { libc::kill(p, libc::SIGHUP) };
    }
    // SAFETY: as above; `-pid` is the shell's process group (it called setsid).
    unsafe { libc::kill(-pid, libc::SIGHUP) };
    let deadline = tokio::time::Instant::now() + HANGUP_GRACE;
    while tokio::time::Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) && session_members(pid).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // SAFETY: as above.
    unsafe { libc::kill(-pid, libc::SIGKILL) };
    let _ = child.kill();
}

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
            let _ = ev.send(SessEvent::Failed { error: format!("no terminal is available on this device: {e}") });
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
    if !start.spec.command.is_empty() {
        // An agent's sign-in: the person is in a browser elsewhere, so print the
        // sign-in link rather than opening a browser on the device (Cursor and others).
        cmd.env("NO_OPEN_BROWSER", "1");
    }
    let (Ok(i), Ok(o), Ok(e)) = (slave.try_clone(), slave.try_clone(), slave.try_clone()) else {
        let _ = ev.send(SessEvent::Failed { error: "the device couldn't set it up".into() });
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

    // PTY reads and writes block, so two threads do them; both poll so they
    // notice `stop` and let go of the PTY when the terminal ends.
    let stop = Arc::new(AtomicBool::new(false));
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (in_tx, in_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let fds = set_nonblocking(&master).and_then(|_| Ok((master.try_clone()?, master.try_clone()?)));
    let (mut reader, mut writer) = match fds {
        Ok((r, w)) => (std::fs::File::from(r), std::fs::File::from(w)),
        Err(e) => {
            let _ = ev.send(SessEvent::Failed { error: e.to_string() });
            hang_up(&mut child).await;
            return;
        }
    };
    let st = stop.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        while !st.load(Ordering::Relaxed) {
            if !wait_fd(reader.as_raw_fd(), libc::POLLIN, POLL_MS) {
                continue;
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => break,
            }
        }
    });
    let st = stop.clone();
    std::thread::spawn(move || {
        while let Ok(data) = in_rx.recv() {
            if write_all(&mut writer, &data, &st).is_err() {
                break;
            }
        }
    });
    let mut scrollback: Vec<u8> = Vec::new();
    let mut dirty = false;
    let mut pending: Vec<u8> = Vec::new();
    let mut flush = tokio::time::interval(Duration::from_millis(40));
    let mut snap = tokio::time::interval(SNAPSHOT_EVERY);

    let reason = loop {
        tokio::select! {
            c = cmd_rx.recv() => match c {
                Some(Cmd::TerminalInput(data)) => {
                    if in_tx.send(data).is_err() {
                        break "the terminal closed".to_owned();
                    }
                }
                Some(Cmd::TerminalResize(cols, rows)) => set_size(&master, cols.clamp(2, 1000), rows.clamp(2, 500)),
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
                    dirty = true;
                }
                None => {
                    // The PTY closed: the program has exited or is about to.
                    let mut code = None;
                    for _ in 0..20 {
                        if let Ok(Some(st)) = child.try_wait() {
                            code = st.code();
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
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
    // Let go of the PTY (the threads drop their copies within POLL_MS), so
    // anything still holding it sees the hangup, and end the session's processes.
    stop.store(true, Ordering::Relaxed);
    drop(in_tx);
    drop(master);
    hang_up(&mut child).await;
    tokio::task::spawn_blocking(move || child.wait());
    let _ = ev.send(SessEvent::Ended { reason });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentSpec;

    fn alive(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, r)| r.split_whitespace().next() != Some("Z")))
    }

    /// A paste the program never reads doesn't freeze the terminal, and
    /// closing it ends background jobs too (Linux: checked through /proc).
    #[tokio::test]
    async fn close_ends_jobs_even_with_unread_input() {
        let dir = std::env::temp_dir().join(format!("volery-term-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // `set -m`: the job gets its own process group, like in an interactive shell.
        let script = "set -m; sleep 300 & echo $! > job.pid; sleep 300";
        let spec = AgentSpec { id: AGENT_ID.into(), name: "Terminal".into(), command: vec!["/bin/sh".into(), "-c".into(), script.into()], login: None, status: None };
        let start = StartSpec { spec, cwd: dir.clone(), prompt: None, mcp: vec![], resume: None, initial: None, probe: false };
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
        cmd_tx.send(Cmd::TerminalResize(120, 40)).unwrap();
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

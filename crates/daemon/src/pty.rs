//! A program in a pseudo-terminal: Unix PTYs, Windows ConPTY.
//!
//! [`spawn`] starts the program; its output is read and its input written by
//! two blocking threads (through [`Spawned::reader`] and [`Spawned::writer`]),
//! which give up once `stop` is set. [`Pty::hang_up`] ends the program and
//! everything started in it, the way closing a terminal window does.

use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

pub struct Spawned {
    pub pty: Pty,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
}

pub use imp::Pty;

/// Starts `prog args` in a new terminal of `cols`×`rows`, in `cwd`, with `env` added.
pub fn spawn(prog: &str, args: &[String], cwd: &Path, env: &[(&str, &str)], size: (u16, u16), stop: Arc<AtomicBool>) -> io::Result<Spawned> {
    imp::spawn(prog, args, cwd, env, size, stop)
}

/// The shell a terminal opens when no program is given.
pub fn default_shell() -> (String, Vec<String>) {
    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        (shell, vec!["-l".into()])
    }
    #[cfg(windows)]
    {
        // PowerShell 7 if installed, else Windows PowerShell (always there).
        let ps = crate::config::which("pwsh").or_else(|| crate::config::which("powershell")).map(|p| p.display().to_string()).unwrap_or_else(|| "powershell.exe".into());
        (ps, vec!["-NoLogo".into()])
    }
}

#[cfg(unix)]
mod imp {
    use std::{
        io::{self, ErrorKind, Read, Write},
        os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        path::Path,
        process::Stdio,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use super::Spawned;

    /// How often the PTY threads look at the stop flag.
    const POLL_MS: i32 = 250;
    /// How long the shell gets to pass the hangup on to its jobs before it is killed.
    const HANGUP_GRACE: Duration = Duration::from_secs(2);

    pub struct Pty {
        master: Option<OwnedFd>,
        child: std::process::Child,
    }

    /// Waits until the descriptor is ready for `events` (or has hung up), at most `ms`.
    fn wait_fd(fd: RawFd, events: libc::c_short, ms: i32) -> bool {
        let mut p = libc::pollfd { fd, events, revents: 0 };
        // SAFETY: one valid pollfd for the duration of the call.
        unsafe { libc::poll(&mut p, 1, ms) > 0 }
    }

    fn set_nonblocking(fd: &OwnedFd) -> io::Result<()> {
        // SAFETY: fcntl on a descriptor we own; only O_NONBLOCK is added.
        unsafe {
            let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
            if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn set_size(fd: &OwnedFd, cols: u16, rows: u16) {
        let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: valid fd and a properly initialised winsize.
        unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }

    fn open_pty() -> io::Result<(OwnedFd, OwnedFd)> {
        let (mut master, mut slave) = (0, 0);
        // SAFETY: out-pointers to two ints; no name/termios/winsize requested.
        // (null_mut: macOS takes *mut for these, Linux *const; *mut fits both.)
        if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openpty returned two fresh descriptors we now own.
        Ok(unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) })
    }

    /// Reads, waiting in short polls so `stop` is noticed.
    struct PollReader(std::fs::File, Arc<AtomicBool>);
    impl Read for PollReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                if self.1.load(Ordering::Relaxed) {
                    return Ok(0);
                }
                if !wait_fd(self.0.as_raw_fd(), libc::POLLIN, POLL_MS) {
                    continue;
                }
                match self.0.read(buf) {
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                    r => return r,
                }
            }
        }
    }

    /// Writes everything, waiting while the program isn't reading its input, until `stop`.
    struct PollWriter(std::fs::File, Arc<AtomicBool>);
    impl Write for PollWriter {
        fn write(&mut self, mut data: &[u8]) -> io::Result<usize> {
            let n = data.len();
            while !data.is_empty() {
                if self.1.load(Ordering::Relaxed) {
                    return Err(ErrorKind::Interrupted.into());
                }
                match self.0.write(data) {
                    Ok(0) => return Err(ErrorKind::WriteZero.into()),
                    Ok(k) => data = &data[k..],
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        wait_fd(self.0.as_raw_fd(), libc::POLLOUT, POLL_MS);
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn spawn(prog: &str, args: &[String], cwd: &Path, env: &[(&str, &str)], (cols, rows): (u16, u16), stop: Arc<AtomicBool>) -> io::Result<Spawned> {
        let (master, slave) = open_pty()?;
        set_size(&master, cols, rows);
        let mut cmd = std::process::Command::new(prog);
        cmd.args(args).current_dir(cwd).envs(env.iter().copied());
        cmd.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave.try_clone()?));
        // SAFETY: only async-signal-safe calls between fork and exec: a new session
        // whose controlling terminal is the PTY.
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        // The Command still holds the PTY's child side: close every copy, or the
        // master never sees end-of-file when the program exits.
        drop(cmd);
        drop(slave);
        set_nonblocking(&master)?;
        let reader = PollReader(std::fs::File::from(master.try_clone()?), stop.clone());
        let writer = PollWriter(std::fs::File::from(master.try_clone()?), stop);
        Ok(Spawned { pty: Pty { master: Some(master), child }, reader: Box::new(reader), writer: Box::new(writer) })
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

    impl Pty {
        pub fn resize(&self, cols: u16, rows: u16) {
            if let Some(m) = &self.master {
                set_size(m, cols, rows);
            }
        }

        /// The exit code once the program has exited (`Some(None)`: no code, e.g. killed).
        pub fn try_wait(&mut self) -> Option<Option<i32>> {
            self.child.try_wait().ok().flatten().map(|s| s.code())
        }

        /// Ends the terminal like closing a terminal window does: a hangup for the
        /// shell and everything started in it (the shell passes it on to its jobs),
        /// then, after a grace period, a kill for whatever of the shell's own group is left.
        pub async fn hang_up(mut self) {
            // Let go of the PTY, so anything still holding it sees the hangup.
            drop(self.master.take());
            let pid = self.child.id() as i32;
            for p in std::iter::once(pid).chain(session_members(pid)) {
                // SAFETY: plain kill(2); the session's processes are our own children's.
                unsafe { libc::kill(p, libc::SIGHUP) };
            }
            // SAFETY: as above; `-pid` is the shell's process group (it called setsid).
            unsafe { libc::kill(-pid, libc::SIGHUP) };
            let deadline = tokio::time::Instant::now() + HANGUP_GRACE;
            while tokio::time::Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) && session_members(pid).is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // SAFETY: as above.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            let _ = self.child.kill();
            let mut child = self.child;
            tokio::task::spawn_blocking(move || child.wait());
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::{
        io,
        os::windows::io::{FromRawHandle, RawHandle},
        path::Path,
        sync::{Arc, atomic::AtomicBool},
        time::Duration,
    };

    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_OBJECT_0},
        System::{
            Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
            Pipes::CreatePipe,
            Threading::{
                CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
                LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
                WaitForSingleObject,
            },
        },
    };

    use super::Spawned;
    use crate::procs::Job;

    /// How long the program gets to exit after its console closes before it is killed.
    const HANGUP_GRACE: Duration = Duration::from_secs(2);

    /// A pseudo-console and the program in it (in a job with what it starts).
    pub struct Pty {
        hpc: HPCON,
        process: HANDLE,
        job: Option<Job>,
    }
    // SAFETY: these handles may be used from any thread.
    unsafe impl Send for Pty {}

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// One argument quoted the way programs split their command line (MSVC rules).
    fn quote(arg: &str, out: &mut String) {
        if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
            out.push_str(arg);
            return;
        }
        out.push('"');
        let mut backslashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                    out.push('"');
                    backslashes = 0;
                }
                c => {
                    out.extend(std::iter::repeat_n('\\', backslashes));
                    out.push(c);
                    backslashes = 0;
                }
            }
        }
        out.extend(std::iter::repeat_n('\\', backslashes * 2));
        out.push('"');
    }

    /// The command line. Batch files (`.cmd`, `.bat`: npm-installed tools) run through `cmd.exe`.
    pub fn command_line(prog: &str, args: &[String]) -> String {
        let resolved = crate::config::which(prog).map(|p| p.display().to_string()).unwrap_or_else(|| prog.to_owned());
        let mut line = String::new();
        let lower = resolved.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
            quote(&comspec, &mut line);
            line.push_str(" /d /s /c \"");
            quote(&resolved, &mut line);
            for a in args {
                line.push(' ');
                quote(a, &mut line);
            }
            line.push('"');
        } else {
            quote(&resolved, &mut line);
            for a in args {
                line.push(' ');
                quote(a, &mut line);
            }
        }
        line
    }

    /// This process's environment with `extra` added, as a sorted Unicode block.
    fn environment(extra: &[(&str, &str)]) -> Vec<u16> {
        let mut vars: Vec<(String, String)> = std::env::vars().filter(|(k, _)| !extra.iter().any(|(e, _)| e.eq_ignore_ascii_case(k))).collect();
        vars.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        vars.sort_by_key(|(k, _)| k.to_uppercase());
        let mut block: Vec<u16> = vars.iter().flat_map(|(k, v)| format!("{k}={v}").encode_utf16().chain([0]).collect::<Vec<_>>()).collect();
        block.push(0);
        block
    }

    fn pipe() -> io::Result<(HANDLE, HANDLE)> {
        let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: out-pointers to two handles; default security, default size.
        if unsafe { CreatePipe(&mut r, &mut w, std::ptr::null(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((r, w))
    }

    pub fn spawn(prog: &str, args: &[String], cwd: &Path, env: &[(&str, &str)], (cols, rows): (u16, u16), _stop: Arc<AtomicBool>) -> io::Result<Spawned> {
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = match pipe() {
            Ok(p) => p,
            Err(e) => {
                // SAFETY: handles we created.
                unsafe {
                    CloseHandle(in_read);
                    CloseHandle(in_write);
                }
                return Err(e);
            }
        };
        let mut hpc: HPCON = 0;
        let size = COORD { X: cols as i16, Y: rows as i16 };
        // SAFETY: valid pipe handles; the console keeps its own copies.
        let hr = unsafe { CreatePseudoConsole(size, in_read, out_write, 0, &mut hpc) };
        // SAFETY: the console duplicated these; ours aren't needed any more.
        unsafe {
            CloseHandle(in_read);
            CloseHandle(out_write);
        }
        if hr < 0 {
            // SAFETY: our ends of the pipes.
            unsafe {
                CloseHandle(in_write);
                CloseHandle(out_read);
            }
            return Err(io::Error::from_raw_os_error(hr));
        }
        // From here on, `fail` closes everything we hold.
        let fail = |e: io::Error| {
            // SAFETY: handles and console we created and haven't handed out.
            unsafe {
                ClosePseudoConsole(hpc);
                CloseHandle(in_write);
                CloseHandle(out_read);
            }
            Err(e)
        };

        // The attribute list that attaches the new process to the console.
        let mut list_size = 0usize;
        // SAFETY: the documented size query (null list).
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut list_size) };
        let mut list_buf = vec![0u8; list_size];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = list_buf.as_mut_ptr().cast();
        // SAFETY: `list` points to `list_size` bytes.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut list_size) } == 0 {
            return fail(io::Error::last_os_error());
        }
        // SAFETY: the attribute's value is the console handle itself, as documented.
        let ok = unsafe { UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize, hpc as *const core::ffi::c_void, size_of::<HPCON>(), std::ptr::null_mut(), std::ptr::null()) };
        if ok == 0 {
            // SAFETY: initialised above.
            unsafe { DeleteProcThreadAttributeList(list) };
            return fail(io::Error::last_os_error());
        }

        // SAFETY: an all-zero STARTUPINFOEXW is valid; the fields used are set below.
        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Explicitly no standard handles: otherwise the program can inherit this
        // process's redirected ones (sessiond's log) instead of the console's.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        si.lpAttributeList = list;
        let mut line = wide(&command_line(prog, args));
        let cwd = wide(&cwd.display().to_string());
        let env = environment(env);
        // SAFETY: an all-zero PROCESS_INFORMATION is valid output space.
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: every pointer is valid for the call; the command line buffer is mutable as required.
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
                env.as_ptr().cast(),
                cwd.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            )
        };
        // SAFETY: initialised above; the process has its own copy.
        unsafe { DeleteProcThreadAttributeList(list) };
        if ok == 0 {
            return fail(io::Error::last_os_error());
        }
        // Into a job before it runs, so whatever it starts is ended with it.
        let job = Job::new().filter(|j| j.assign(pi.hProcess));
        // SAFETY: the thread handle from CreateProcessW, resumed once and closed.
        unsafe {
            ResumeThread(pi.hThread);
            CloseHandle(pi.hThread);
        }
        // SAFETY: our pipe ends, now owned by the Files.
        let reader = unsafe { std::fs::File::from_raw_handle(out_read as RawHandle) };
        // SAFETY: as above.
        let writer = unsafe { std::fs::File::from_raw_handle(in_write as RawHandle) };
        Ok(Spawned { pty: Pty { hpc, process: pi.hProcess, job }, reader: Box::new(reader), writer: Box::new(writer) })
    }

    impl Pty {
        pub fn resize(&self, cols: u16, rows: u16) {
            // SAFETY: a live console handle.
            unsafe { ResizePseudoConsole(self.hpc, COORD { X: cols as i16, Y: rows as i16 }) };
        }

        pub fn try_wait(&mut self) -> Option<Option<i32>> {
            // SAFETY: a valid process handle; zero timeout.
            if unsafe { WaitForSingleObject(self.process, 0) } != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0u32;
            // SAFETY: as above.
            let ok = unsafe { GetExitCodeProcess(self.process, &mut code) } != 0;
            Some((ok && code != STILL_ACTIVE as u32).then_some(code as i32))
        }

        /// Closes the console (its programs get a close event, and the output
        /// reader sees the end), then ends whatever is left in the job.
        pub async fn hang_up(mut self) {
            let hpc = std::mem::take(&mut self.hpc);
            // Closing can wait for the reader to drain the output: off the async threads.
            let _ = tokio::task::spawn_blocking(move || {
                // SAFETY: the console we created, closed once (taken out of `self`).
                unsafe { ClosePseudoConsole(hpc) }
            })
            .await;
            let deadline = tokio::time::Instant::now() + HANGUP_GRACE;
            while tokio::time::Instant::now() < deadline && self.try_wait().is_none() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if let Some(j) = self.job.take() {
                j.terminate();
            }
        }
    }

    impl Drop for Pty {
        fn drop(&mut self) {
            // SAFETY: handles we own; a console already closed by hang_up is 0.
            unsafe {
                if self.hpc != 0 {
                    ClosePseudoConsole(self.hpc);
                }
                CloseHandle(self.process);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn quoting_follows_msvc_rules() {
            let q = |a: &str| {
                let mut s = String::new();
                super::quote(a, &mut s);
                s
            };
            assert_eq!(q("plain"), "plain");
            assert_eq!(q("two words"), r#""two words""#);
            assert_eq!(q(""), r#""""#);
            assert_eq!(q(r#"say "hi""#), r#""say \"hi\"""#);
            assert_eq!(q(r"C:\dir\"), r"C:\dir\");
            assert_eq!(q(r"C:\my dir\"), r#""C:\my dir\\""#);
        }
    }
}

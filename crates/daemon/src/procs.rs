//! Processes across platforms: starting detached helpers, recognising our own
//! processes by pid, and ending an agent together with everything it started.
//!
//! Unix uses process groups and signals. Windows has neither: a job object
//! holds an agent and its children, and processes are ended outright.

use std::process::Command;

/// Lets `cmd` outlive the caller's terminal or service: its own process
/// group on Unix; on Windows no console window and its own Ctrl-C group.
pub fn detach(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
}

/// Prepares an agent's command so [`Tree::of`] can end it with its children
/// later (Unix: a session and process group it leads; Windows: no console
/// window of its own).
///
/// A new session, not just a new group: an agent must not inherit voleryd's
/// terminal. A command that asks on `/dev/tty` (sudo or ssh wanting a
/// password) would otherwise be stopped by the kernel and hang, with nothing
/// to see in the chat. Without a terminal it fails at once and says why.
pub fn own_group(cmd: &mut tokio::process::Command) {
    #[cfg(unix)]
    // SAFETY: setsid is async-signal-safe and touches only the new child.
    unsafe {
        cmd.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

/// A started agent and whatever it starts.
pub struct Tree {
    #[cfg(unix)]
    pgid: Option<i32>,
    #[cfg(windows)]
    job: Option<win::Job>,
}

impl Tree {
    pub fn of(child: &tokio::process::Child) -> Tree {
        #[cfg(unix)]
        {
            Tree { pgid: child.id().and_then(|p| i32::try_from(p).ok()) }
        }
        #[cfg(windows)]
        {
            Tree { job: child.raw_handle().and_then(win::Job::holding) }
        }
    }

    /// Asks the whole tree to stop (Unix: SIGTERM; on Windows there's no
    /// polite request for console programs, so this does nothing and
    /// [`Tree::kill`] does the work).
    pub fn terminate(&self) {
        #[cfg(unix)]
        self.signal(libc::SIGTERM);
    }

    /// Ends the whole tree.
    pub fn kill(&self) {
        #[cfg(unix)]
        self.signal(libc::SIGKILL);
        #[cfg(windows)]
        if let Some(j) = &self.job {
            j.terminate();
        }
    }

    #[cfg(unix)]
    fn signal(&self, sig: i32) {
        if let Some(pg) = self.pgid
            && pg > 1
        {
            // SAFETY: killpg only sends a signal; `pg` is the group this agent leads.
            unsafe {
                libc::killpg(pg, sig);
            }
        }
    }
}

/// Whether `pid` is `voleryd <sub>` (e.g. `sessiond`). On Windows the
/// arguments aren't readable without extra privileges: the program being
/// voleryd is the check there.
pub fn is_voleryd(pid: i32, sub: &str) -> bool {
    #[cfg(unix)]
    {
        let args: Vec<String> = match std::fs::read(format!("/proc/{pid}/cmdline")) {
            Ok(b) => b.split(|c| *c == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect(),
            // No /proc (macOS): ask ps.
            Err(_) => match std::process::Command::new("ps").args(["-o", "command=", "-p", &pid.to_string()]).output() {
                Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).split_whitespace().map(str::to_owned).collect(),
                _ => return false,
            },
        };
        is_voleryd_cmdline(&args, sub)
    }
    #[cfg(windows)]
    {
        let _ = sub;
        win::image_name(pid).is_some_and(|n| n.eq_ignore_ascii_case("voleryd.exe"))
    }
}

#[cfg(any(unix, test))]
pub fn is_voleryd_cmdline(args: &[String], sub: &str) -> bool {
    let exe = args.first().and_then(|a| std::path::Path::new(a).file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    exe.starts_with("voleryd") && args.get(1).is_some_and(|a| a == sub)
}

/// Whether a shell started by `parent` is running something in the foreground
/// (its terminal belongs to another process group than the shell's own).
/// When that can't be told, the answer is yes.
pub fn has_foreground_job(parent: i32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(dir) = std::fs::read_dir("/proc") else { return true };
        dir.flatten().any(|e| {
            let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { return false };
            // After the name: state ppid pgrp session tty_nr tpgid
            let Some((_, rest)) = stat.rsplit_once(')') else { return false };
            let f: Vec<i32> = rest.split_whitespace().skip(1).take(5).filter_map(|x| x.parse().ok()).collect();
            matches!(f[..], [ppid, pgrp, _, _, tpgid] if ppid == parent && tpgid > 0 && tpgid != pgrp)
        })
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let Ok(o) = std::process::Command::new("ps").args(["-A", "-o", "ppid=,pgid=,tpgid="]).output() else { return true };
        if !o.status.success() {
            return true;
        }
        String::from_utf8_lossy(&o.stdout).lines().any(|l| {
            let f: Vec<i32> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            matches!(f[..], [ppid, pgrp, tpgid] if ppid == parent && tpgid > 0 && tpgid != pgrp)
        })
    }
    #[cfg(windows)]
    {
        let _ = parent;
        true
    }
}

/// Ends `pid`: politely first on Unix (SIGTERM), then for sure.
pub fn stop(pid: i32, force: bool) {
    #[cfg(unix)]
    // SAFETY: only sends a signal; callers check `pid` is ours first.
    unsafe {
        libc::kill(pid, if force { libc::SIGKILL } else { libc::SIGTERM });
    }
    #[cfg(windows)]
    {
        let _ = force;
        win::terminate(pid);
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject},
            Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess},
        },
    };

    /// A job object that ends its processes when terminated or closed.
    pub struct Job(HANDLE);
    // SAFETY: a job handle may be used from any thread.
    unsafe impl Send for Job {}
    // SAFETY: as above; the calls made on it are thread-safe.
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new() -> Option<Job> {
            // SAFETY: no attributes, no name; the handle is owned by the Job.
            let h = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if h.is_null() {
                return None;
            }
            let job = Job(h);
            // SAFETY: a zeroed struct is a valid "no limits"; only kill-on-close is set.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the pointer and size describe `info`.
            unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) };
            Some(job)
        }

        /// A job holding `process` (and, from now on, what it starts).
        pub fn holding(process: std::os::windows::io::RawHandle) -> Option<Job> {
            let job = Job::new()?;
            // SAFETY: both handles are valid for the call.
            (unsafe { AssignProcessToJobObject(job.0, process as HANDLE) } != 0).then_some(job)
        }

        /// Assigns another process (by handle).
        pub fn assign(&self, process: HANDLE) -> bool {
            // SAFETY: both handles are valid for the call.
            unsafe { AssignProcessToJobObject(self.0, process) != 0 }
        }

        pub fn terminate(&self) {
            // SAFETY: a valid job handle.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: we own the handle. Closing it ends what's left in the job.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// The file name of `pid`'s program, if it can be opened.
    pub fn image_name(pid: i32) -> Option<String> {
        // SAFETY: OpenProcess with a plain pid; the handle is closed below.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, u32::try_from(pid).ok()?) };
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` wide characters.
        let ok = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } != 0;
        // SAFETY: we opened it.
        unsafe { CloseHandle(h) };
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize])).and_then(|p| std::path::Path::new(&p).file_name().map(|f| f.to_string_lossy().into_owned()))
    }

    pub fn terminate(pid: i32) {
        let Ok(pid) = u32::try_from(pid) else { return };
        // SAFETY: OpenProcess with a plain pid; the handle is closed below.
        let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if !h.is_null() {
            // SAFETY: a handle we opened with terminate rights.
            unsafe {
                TerminateProcess(h, 1);
                CloseHandle(h);
            }
        }
    }
}

#[cfg(windows)]
pub use win::Job;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn agents_get_a_session_of_their_own() {
        let mut cmd = tokio::process::Command::new("sleep");
        cmd.arg("30").kill_on_drop(true);
        own_group(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let pid = child.id().unwrap() as i32;
        // SAFETY: both only read the ids of a child we own.
        let (sid, pgid) = unsafe { (libc::getsid(pid), libc::getpgid(pid)) };
        child.kill().await.unwrap();
        assert_eq!(sid, pid, "a new session has no controlling terminal");
        assert_eq!(pgid, pid, "Tree signals the group by the agent's pid");
    }

    #[test]
    fn recognises_voleryd_command_lines() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(is_voleryd_cmdline(&s(&["/home/u/.local/bin/voleryd", "sessiond"]), "sessiond"));
        assert!(!is_voleryd_cmdline(&s(&["/usr/bin/sleep", "sessiond"]), "sessiond"));
        assert!(!is_voleryd_cmdline(&s(&["voleryd", "run"]), "sessiond"));
    }
}

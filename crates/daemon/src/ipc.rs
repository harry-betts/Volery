//! Local connections between voleryd, sessiond and the fleet MCP helper.
//!
//! Unix: a socket file (mode 0600) in the state folder. Windows: a named pipe
//! whose name is derived from that same path (so two state folders never
//! share one), local only, and open to the user who created it (plus SYSTEM)
//! and nobody else, like the socket's 0600.

use std::{
    io,
    path::Path,
    pin::Pin,
    task::{Context, Poll},
};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};

/// One connection, either end.
pub struct Stream(Inner);

#[cfg(unix)]
type Inner = tokio::net::UnixStream;

#[cfg(windows)]
enum Inner {
    Client(tokio::net::windows::named_pipe::NamedPipeClient),
    Server(tokio::net::windows::named_pipe::NamedPipeServer),
}

impl Stream {
    pub fn into_split(self) -> (ReadHalf<Stream>, WriteHalf<Stream>) {
        tokio::io::split(self)
    }
}

/// Connects to the listener at `path`.
pub async fn connect(path: &Path) -> io::Result<Stream> {
    #[cfg(unix)]
    {
        Ok(Stream(tokio::net::UnixStream::connect(path).await?))
    }
    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;
        // ERROR_PIPE_BUSY: every instance is taken for a moment; the server makes a new one.
        const ERROR_PIPE_BUSY: i32 = 231;
        let name = pipe_name(path);
        for _ in 0..50 {
            match ClientOptions::new().open(&name) {
                Ok(c) => return Ok(Stream(Inner::Client(c))),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "the pipe stayed busy"))
    }
}

/// Accepts connections at `path`.
pub struct Listener {
    #[cfg(unix)]
    inner: tokio::net::UnixListener,
    #[cfg(windows)]
    name: String,
    /// The instance waiting for the next client.
    #[cfg(windows)]
    next: tokio::net::windows::named_pipe::NamedPipeServer,
}

impl Listener {
    /// Listens at `path`, replacing a stale socket file. Only this user can connect.
    pub fn bind(path: &Path) -> io::Result<Listener> {
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(path);
            let inner = tokio::net::UnixListener::bind(path)?;
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            Ok(Listener { inner })
        }
        #[cfg(windows)]
        {
            let name = pipe_name(path);
            // The first instance fails if another process already serves this name.
            let next = win::server(&name, true)?;
            Ok(Listener { name, next })
        }
    }

    pub async fn accept(&mut self) -> io::Result<Stream> {
        #[cfg(unix)]
        {
            Ok(Stream(self.inner.accept().await?.0))
        }
        #[cfg(windows)]
        {
            self.next.connect().await?;
            let fresh = win::server(&self.name, false)?;
            Ok(Stream(Inner::Server(std::mem::replace(&mut self.next, fresh))))
        }
    }
}

/// `\\.\pipe\volery-<hash of the path>`: pipes don't live in folders.
#[cfg(windows)]
fn pipe_name(path: &Path) -> String {
    let p = path.to_string_lossy().to_lowercase();
    let h = volery_crypto::hash::digest32("volery-pipe", p.as_bytes());
    format!(r"\\.\pipe\volery-{}", hex::encode(&h[..12]))
}

#[cfg(windows)]
mod win {
    use std::io;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::{
        Foundation::{LocalFree, HLOCAL},
        Security::{
            Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
    };

    /// A pipe instance that only its owner (the user who created it) and SYSTEM may open.
    pub fn server(name: &str, first: bool) -> io::Result<NamedPipeServer> {
        // D:P = a protected DACL; OW = owner rights, SY = LocalSystem; GA = full access.
        let sddl: Vec<u16> = "D:P(A;;GA;;;OW)(A;;GA;;;SY)".encode_utf16().chain([0]).collect();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: a NUL-terminated wide string and out-pointers; the descriptor is freed below.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let mut opts = ServerOptions::new();
        opts.first_pipe_instance(first).reject_remote_clients(true);
        // SAFETY: `sa` and the descriptor it points to are valid for the call.
        let r = unsafe { opts.create_with_security_attributes_raw(name, (&mut sa as *mut SECURITY_ATTRIBUTES).cast()) };
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(sd as HLOCAL) };
        r
    }
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.get_mut().0).poll_read(cx, buf)
        }
        #[cfg(windows)]
        match &mut self.get_mut().0 {
            Inner::Client(c) => Pin::new(c).poll_read(cx, buf),
            Inner::Server(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.get_mut().0).poll_write(cx, buf)
        }
        #[cfg(windows)]
        match &mut self.get_mut().0 {
            Inner::Client(c) => Pin::new(c).poll_write(cx, buf),
            Inner::Server(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.get_mut().0).poll_flush(cx)
        }
        #[cfg(windows)]
        match &mut self.get_mut().0 {
            Inner::Client(c) => Pin::new(c).poll_flush(cx),
            Inner::Server(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        #[cfg(unix)]
        {
            Pin::new(&mut self.get_mut().0).poll_shutdown(cx)
        }
        #[cfg(windows)]
        match &mut self.get_mut().0 {
            Inner::Client(c) => Pin::new(c).poll_shutdown(cx),
            Inner::Server(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::*;

    #[tokio::test]
    async fn round_trip_and_only_one_listener() {
        let dir = std::env::temp_dir().join(format!("volery-ipc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sock");
        let mut l = Listener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (r, mut w) = l.accept().await.unwrap().into_split();
                let line = BufReader::new(r).lines().next_line().await.unwrap().unwrap();
                w.write_all(format!("echo {line}\n").as_bytes()).await.unwrap();
            }
        });
        for i in 0..2 {
            let (r, mut w) = connect(&path).await.unwrap().into_split();
            w.write_all(format!("hi{i}\n").as_bytes()).await.unwrap();
            assert_eq!(BufReader::new(r).lines().next_line().await.unwrap().unwrap(), format!("echo hi{i}"));
        }
        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

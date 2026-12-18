//! A byte budget for connections that haven't signed in.
//!
//! A WebSocket library assembles a whole message in memory before handing it
//! over, and signed-in clients may send messages of many megabytes. Without a
//! limit before sign-in, a stranger could make the server hold that much per
//! connection. The limit sits under the WebSocket layer: once a connection has
//! upgraded, the server arms its [`Gate`], and the connection's bytes are
//! counted until it signs in (or closes). A stranger gets [`ANON_BYTES`], so
//! no message can grow beyond that, and the protocol itself is unchanged.

use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};

use axum::{extract::connect_info::Connected, serve::IncomingStream};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
};

/// What a connection that hasn't signed in may send in all: its largest
/// message (`conn::MAX_ANON_FRAME`) plus the WebSocket framing around it.
pub const ANON_BYTES: usize = 2 * 1024 * 1024 + 64 * 1024;

/// One connection's budget; shared by its socket and its handler.
#[derive(Default)]
pub struct Gate {
    armed: AtomicBool,
    read: AtomicUsize,
}

impl Gate {
    /// Starts counting (from zero).
    pub fn arm(&self) {
        self.read.store(0, Ordering::Release);
        self.armed.store(true, Ordering::Release);
    }

    /// The connection signed in: no more limit.
    pub fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }

    fn count(&self, n: usize) -> bool {
        !self.armed.load(Ordering::Acquire) || self.read.fetch_add(n, Ordering::AcqRel) + n <= ANON_BYTES
    }
}

/// A socket that ends with an error once its [`Gate`] is armed and used up.
pub struct Gated {
    inner: TcpStream,
    gate: Arc<Gate>,
}

impl AsyncRead for Gated {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &r
            && !self.gate.count(buf.filled().len() - before)
        {
            buf.set_filled(before);
            return Poll::Ready(Err(io::Error::other("a connection that hasn't signed in sent too much")));
        }
        r
    }
}

impl AsyncWrite for Gated {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, bufs: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

/// A listener whose connections carry a [`Gate`].
pub struct GatedListener(pub TcpListener);

impl axum::serve::Listener for GatedListener {
    type Io = Gated;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (inner, addr) = axum::serve::Listener::accept(&mut self.0).await;
        (Gated { inner, gate: Arc::new(Gate::default()) }, addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

/// What a handler learns about the connection: the client's address and its gate.
#[derive(Clone)]
pub struct Peer {
    pub addr: SocketAddr,
    pub gate: Arc<Gate>,
}

impl Connected<IncomingStream<'_, GatedListener>> for Peer {
    fn connect_info(stream: IncomingStream<'_, GatedListener>) -> Self {
        Peer { addr: *stream.remote_addr(), gate: stream.io().gate.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Armed, the socket fails after its budget; disarmed (signed in), it reads on.
    #[tokio::test]
    async fn budget_ends_the_connection_until_it_signs_in() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let mut l = GatedListener(l);
        let writer = tokio::spawn(async move {
            let mut c = TcpStream::connect(addr).await.unwrap();
            let _ = c.write_all(&vec![7u8; 3 * 1024 * 1024]).await;
            let _ = c.shutdown().await;
        });
        let (mut io, _) = axum::serve::Listener::accept(&mut l).await;
        let gate = io.gate.clone();
        gate.arm();
        let mut got = Vec::new();
        assert!(io.read_to_end(&mut got).await.is_err(), "read past the budget");
        assert!(got.len() <= ANON_BYTES, "kept {} bytes", got.len());
        writer.await.unwrap();

        let writer = tokio::spawn(async move {
            let mut c = TcpStream::connect(addr).await.unwrap();
            c.write_all(&vec![7u8; 3 * 1024 * 1024]).await.unwrap();
        });
        let (mut io, _) = axum::serve::Listener::accept(&mut l).await;
        io.gate.arm();
        io.gate.disarm();
        let mut got = Vec::new();
        io.read_to_end(&mut got).await.unwrap();
        assert_eq!(got.len(), 3 * 1024 * 1024);
        writer.await.unwrap();
    }
}

//! Minimal HTTP/1.1 GET for downloads (release checksums and binaries), over
//! the same rustls setup as the WebSocket: Mozilla roots, hybrid post-quantum
//! key exchange preferred. Plain `http://` is allowed for local servers.
//!
//! Integrity never depends on this transport: downloads are verified against
//! a signature by the pinned release key.

use std::sync::Arc;

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};

use crate::{Error, Result};

/// Largest download accepted.
pub const MAX_BODY: usize = 256 * 1024 * 1024;

struct Url {
    tls: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse(url: &str) -> Result<Url> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(Error::Transport(format!("unsupported URL: {url}")));
    };
    let (authority, path) = rest.split_once('/').map_or((rest, "/".to_owned()), |(a, p)| (a, format!("/{p}")));
    let default = if tls { 443 } else { 80 };
    // `host:port`, `[v6]:port`; a bare `[v6]` fails the port parse and keeps the default.
    let (host, port) = match authority.rsplit_once(':').map(|(h, p)| (h, p.parse::<u16>())) {
        Some((h, Ok(p))) => (h.to_owned(), p),
        _ => (authority.to_owned(), default),
    };
    Ok(Url { tls, host: host.trim_start_matches('[').trim_end_matches(']').to_owned(), port, path })
}

/// A request to send.
pub struct Req<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
}

/// A response: status and body (any status; callers decide what's an error).
pub struct Resp {
    pub status: u16,
    pub body: Vec<u8>,
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, u: &Url, r: &Req<'_>) -> Result<Resp> {
    let mut req = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: voleryd/{}\r\nAccept-Encoding: identity\r\nConnection: close\r\n",
        r.method,
        u.path,
        u.host,
        env!("CARGO_PKG_VERSION")
    );
    for (k, v) in r.headers {
        if k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
            return Err(Error::Transport("bad header".into()));
        }
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !r.body.is_empty() || r.method != "GET" {
        req.push_str(&format!("Content-Length: {}\r\n", r.body.len()));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.map_err(|e| Error::Transport(e.to_string()))?;
    s.write_all(r.body).await.map_err(|e| Error::Transport(e.to_string()))?;
    let mut raw = Vec::new();
    (&mut s).take((MAX_BODY + 64 * 1024) as u64).read_to_end(&mut raw).await.map_err(|e| Error::Transport(e.to_string()))?;
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| Error::Transport("bad HTTP response".into()))?;
    let head = String::from_utf8_lossy(&raw[..end]).to_string();
    let body = raw.split_off(end + 4);
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let chunked = head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    if !chunked {
        return Ok(Resp { status, body });
    }
    let mut out = Vec::new();
    let mut rest = &body[..];
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n").ok_or_else(|| Error::Transport("bad chunk".into()))?;
        let size = usize::from_str_radix(String::from_utf8_lossy(&rest[..line_end]).split(';').next().unwrap_or("").trim(), 16).map_err(|_| Error::Transport("bad chunk size".into()))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(Resp { status, body: out });
        }
        if rest.len() < size + 2 {
            return Err(Error::Transport("truncated chunk".into()));
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
}

/// Downloads `url` into memory (HTTP 200 only).
pub async fn get(url: &str) -> Result<Vec<u8>> {
    let r = request(&Req { method: "GET", url, headers: &[], body: &[] }, std::time::Duration::from_secs(300)).await?;
    if r.status != 200 {
        return Err(Error::Transport(format!("HTTP {} for {url}", r.status)));
    }
    Ok(r.body)
}

/// Sends a request and reads the whole response, within `timeout`.
pub async fn request(r: &Req<'_>, timeout: std::time::Duration) -> Result<Resp> {
    tokio::time::timeout(timeout, send(r)).await.map_err(|_| Error::Timeout)?
}

async fn send(r: &Req<'_>) -> Result<Resp> {
    let u = parse(r.url)?;
    let tcp = TcpStream::connect((u.host.as_str(), u.port)).await.map_err(|e| Error::Transport(format!("{}: {e}", u.host)))?;
    if !u.tls {
        return exchange(tcp, &u, r).await;
    }
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    // aws-lc-rs: hybrid X25519MLKEM768 key exchange preferred.
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Transport(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(u.host.clone()).map_err(|e| Error::Transport(e.to_string()))?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await.map_err(|e| Error::Transport(format!("TLS: {e}")))?;
    exchange(tls, &u, r).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urls() {
        let u = parse("http://127.0.0.1:7878/download/SHA256SUMS").unwrap();
        assert_eq!((u.tls, u.host.as_str(), u.port, u.path.as_str()), (false, "127.0.0.1", 7878, "/download/SHA256SUMS"));
        let u = parse("https://volery.example.com").unwrap();
        assert_eq!((u.tls, u.host.as_str(), u.port, u.path.as_str()), (true, "volery.example.com", 443, "/"));
        let u = parse("http://[::1]:5173/x").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("::1", 5173));
    }
}

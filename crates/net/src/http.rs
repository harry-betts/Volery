//! Minimal HTTP/1.1 GET for downloads (release checksums and binaries), over
//! the same rustls setup as the WebSocket: Mozilla roots, hybrid post-quantum
//! key exchange preferred. Plain `http://` is allowed for local servers.
//!
//! Integrity never depends on this transport: downloads are verified against
//! a signature by the pinned release key.

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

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
    if url.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err(Error::Transport("unsupported URL: it contains spaces or control characters".into()));
    }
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
    /// The `Location` header, for redirects.
    pub location: Option<String>,
}

/// Limits for [`request_with`].
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Largest response body read (longer ones are cut off).
    pub max_body: usize,
    /// Refuse hosts that resolve to loopback, private, link-local or other
    /// non-public addresses (for URLs a remote party chose, e.g. Web Push).
    pub public_only: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { max_body: MAX_BODY, public_only: false }
    }
}

/// True for addresses on the public internet (not loopback, private, link-local,
/// carrier-grade NAT, multicast, documentation or unspecified ranges).
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] & 0xfe) == 18)
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0xdb8)
                || (s[0] == 0x64 && s[1] == 0xff9b))
        }
    }
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, u: &Url, r: &Req<'_>, max_body: usize) -> Result<Resp> {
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
        if k.bytes().chain(v.bytes()).any(|b| b == b'\r' || b == b'\n') {
            return Err(Error::Transport(format!("invalid header {k:?}")));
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
    (&mut s).take((max_body + 64 * 1024) as u64).read_to_end(&mut raw).await.map_err(|e| Error::Transport(e.to_string()))?;
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| Error::Transport("bad HTTP response".into()))?;
    let head = String::from_utf8_lossy(&raw[..end]).to_string();
    let body = raw.split_off(end + 4);
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let location = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.trim().to_owned()));
    let chunked = head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    if !chunked {
        return Ok(Resp { status, body, location });
    }
    let mut out = Vec::new();
    let mut rest = &body[..];
    loop {
        let line_end = rest.windows(2).position(|w| w == b"\r\n").ok_or_else(|| Error::Transport("bad chunk".into()))?;
        let size = usize::from_str_radix(String::from_utf8_lossy(&rest[..line_end]).split(';').next().unwrap_or("").trim(), 16).map_err(|_| Error::Transport("bad chunk size".into()))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(Resp { status, body: out, location });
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

/// Like [`get`], following redirects (release hosts such as GitHub serve files
/// from another address). A redirect may not leave HTTPS.
pub async fn download(url: &str) -> Result<Vec<u8>> {
    let mut url = url.to_owned();
    for _ in 0..6 {
        let r = request(&Req { method: "GET", url: &url, headers: &[], body: &[] }, std::time::Duration::from_secs(300)).await?;
        match (r.status, r.location) {
            (200, _) => return Ok(r.body),
            (301 | 302 | 303 | 307 | 308, Some(to)) if to.starts_with("https://") || (url.starts_with("http://") && to.starts_with("http://")) => url = to,
            (status, _) => return Err(Error::Transport(format!("HTTP {status} for {url}"))),
        }
    }
    Err(Error::Transport(format!("too many redirects for {url}")))
}

/// Sends a request and reads the whole response, within `timeout`.
pub async fn request(r: &Req<'_>, timeout: std::time::Duration) -> Result<Resp> {
    request_with(r, timeout, Options::default()).await
}

/// [`request`] with explicit [`Options`].
pub async fn request_with(r: &Req<'_>, timeout: std::time::Duration, opts: Options) -> Result<Resp> {
    tokio::time::timeout(timeout, send(r, opts)).await.map_err(|_| Error::Timeout)?
}

async fn connect(u: &Url, public_only: bool) -> Result<TcpStream> {
    if !public_only {
        return TcpStream::connect((u.host.as_str(), u.port)).await.map_err(|e| Error::Transport(format!("{}: {e}", u.host)));
    }
    // Resolve once and connect to exactly what was checked (no DNS rebinding).
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((u.host.as_str(), u.port)).await.map_err(|e| Error::Transport(format!("{}: {e}", u.host)))?.collect();
    if addrs.is_empty() || addrs.iter().any(|a| !is_public(a.ip())) {
        return Err(Error::Transport(format!("{}: not a public address", u.host)));
    }
    let mut last = None;
    for a in addrs {
        match TcpStream::connect(a).await {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(Error::Transport(format!("{}: {}", u.host, last.map_or_else(|| "unreachable".into(), |e| e.to_string()))))
}

async fn send(r: &Req<'_>, opts: Options) -> Result<Resp> {
    let u = parse(r.url)?;
    let tcp = connect(&u, opts.public_only).await?;
    if !u.tls {
        return exchange(tcp, &u, r, opts.max_body).await;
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
    exchange(tls, &u, r, opts.max_body).await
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

    #[test]
    fn public_addresses() {
        for ip in ["8.8.8.8", "142.250.1.1", "2a00:1450:4001::200e"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["127.0.0.1", "10.0.0.5", "172.16.3.4", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1", "224.0.0.1"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn public_only_refuses_local_hosts() {
        let r = Req { method: "POST", url: "https://127.0.0.1:9/push", headers: &[], body: b"x" };
        let e = request_with(&r, std::time::Duration::from_secs(5), Options { max_body: 1024, public_only: true }).await.err().expect("refused");
        assert!(e.to_string().contains("not a public address"), "{e}");
    }
}

//! `volery-server` — the Volery coordination server.
//!
//! Configuration (environment):
//!
//! | Variable | Default | Meaning |
//! |---|---|---|
//! | `VOLERY_LISTEN` | `127.0.0.1:7878` | Address to listen on (put TLS in front, e.g. Caddy) |
//! | `VOLERY_DB` | `volery.db` | SQLite database path |
//! | `VOLERY_UI_DIR` | — | Serve the built web app from this directory |
//! | `VOLERY_DOWNLOADS_DIR` | — | Serve `voleryd` binaries and `install.sh` from here at `/download/` |
//! | `VOLERY_SIGNUP` | `first` | `first` (only the first account), `open`, or `token:<secret>` |
//! | `VOLERY_NAME` | `Volery` | Name shown to clients |
//! | `VOLERY_QUOTA_MB` | `0` | Stored megabytes allowed per account (0 = unlimited) |
//! | `VOLERY_METRICS_TOKEN` | — | Enables Prometheus metrics at `/metrics` for `Authorization: Bearer <token>` |
//! | `VOLERY_PUSH_CONTACT` | `mailto:push@volery.invalid` | VAPID contact for push services (`mailto:` or `https:`) |
//! | `VOLERY_RELEASE_PUBKEY` | — | Release signing public key (hex, from `volery-release keygen`); devices pin it |
//! | `RUST_LOG` | `info` | Log filter |

use std::{net::SocketAddr, path::PathBuf};

use axum::{Router, http::StatusCode, routing::get};
use tower_http::services::{ServeDir, ServeFile};

use volery_server::{
    db,
    state::{self, AppState, Config, Shared, Signup},
};

fn signup_from_env() -> Signup {
    match std::env::var("VOLERY_SIGNUP").unwrap_or_default().as_str() {
        "" | "first" => Signup::First,
        "open" => Signup::Open,
        s if s.starts_with("token:") && s.len() > 6 => Signup::Token(s[6..].to_owned()),
        other => {
            eprintln!("VOLERY_SIGNUP={other:?} not understood; use first, open or token:<secret>");
            std::process::exit(2);
        }
    }
}

fn app(st: Shared) -> Router {
    let mut r = volery_server::api(st);
    // Always routed, so a missing download is a 404 (and `curl -f … | sh` fails
    // clearly) rather than the web app's index.html.
    r = match std::env::var("VOLERY_DOWNLOADS_DIR") {
        Ok(dir) => r.nest_service("/download", ServeDir::new(dir)),
        Err(_) => r.nest_service("/download", get(no_downloads)),
    };
    if let Ok(dir) = std::env::var("VOLERY_UI_DIR") {
        let dir = PathBuf::from(dir);
        // SPA: unknown paths fall back to index.html.
        r = r.fallback_service(ServeDir::new(&dir).fallback(ServeFile::new(dir.join("index.html"))));
    }
    r
}

/// `/download/*` on a server without `VOLERY_DOWNLOADS_DIR`. The body is a shell
/// script too, so `curl … | sh` without `-f` still says what's wrong.
async fn no_downloads() -> (StatusCode, &'static str) {
    (StatusCode::NOT_FOUND, "echo 'error: this Volery server does not host voleryd downloads (VOLERY_DOWNLOADS_DIR is not set); install voleryd another way' >&2; exit 1\n")
}

/// Ctrl-C, or SIGTERM from systemd, Docker or Kubernetes.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("can't listen for SIGTERM: {e}");
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down");
}

#[tokio::main]
async fn main() -> state::anyhow_like::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    // `volery-server backup <file>`: a consistent copy while the server runs.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("backup") {
        let dest = args.get(1).ok_or("usage: volery-server backup <file>")?;
        let db_path = PathBuf::from(std::env::var("VOLERY_DB").unwrap_or_else(|_| "volery.db".into()));
        db::Db::open(&db_path)?.backup_to(std::path::Path::new(dest))?;
        println!("Backed up {} to {dest}. It's all ciphertext; keep it anyway.", db_path.display());
        return Ok(());
    }

    let listen: SocketAddr = std::env::var("VOLERY_LISTEN").unwrap_or_else(|_| "127.0.0.1:7878".into()).parse()?;
    let db_path = PathBuf::from(std::env::var("VOLERY_DB").unwrap_or_else(|_| "volery.db".into()));
    let quota_mb: u64 = std::env::var("VOLERY_QUOTA_MB").ok().map(|v| v.parse().expect("VOLERY_QUOTA_MB must be a number")).unwrap_or(0);
    let config = Config { name: std::env::var("VOLERY_NAME").unwrap_or_else(|_| "Volery".into()), signup: signup_from_env(), quota_bytes: quota_mb * 1024 * 1024, release_key: std::env::var("VOLERY_RELEASE_PUBKEY").ok().filter(|k| !k.is_empty()), push_contact: std::env::var("VOLERY_PUSH_CONTACT").unwrap_or_else(|_| "mailto:push@volery.invalid".into()), allow_insecure_push: false, metrics_token: std::env::var("VOLERY_METRICS_TOKEN").ok().filter(|t| t.len() >= 16) };
    tracing::info!(signup = config.signup.label(), db = %db_path.display(), "starting");

    let st = AppState::new(db::Db::open(&db_path)?, config)?;
    // Retention: delete sessions past their account's limit, hourly.
    let sweeper = st.clone();
    tokio::spawn(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            t.tick().await;
            let st = sweeper.clone();
            if let Ok(n) = tokio::task::spawn_blocking(move || st.sweep_retention()).await
                && n > 0
            {
                tracing::info!(sessions = n, "retention: deleted expired sessions");
            }
        }
    });
    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("listening on http://{listen}");
    let closing = st.clone();
    axum::serve(listener, app(st).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            // Clients get a close frame and reconnect to the next instance.
            closing.kick_all();
        })
        .await?;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    Ok(())
}

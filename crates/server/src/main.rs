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
//! | `VOLERY_TRUSTED_PROXY` | — | `1`: believe `X-Forwarded-For` from a proxy on a private address (Docker) |
//! | `RUST_LOG` | `info` | Log filter |
//!
//! Commands: `volery-server backup <file>`, `volery-server accounts`,
//! `volery-server delete-account <id>`, `volery-server health`.

use std::{net::SocketAddr, path::PathBuf};

use axum::Router;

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
    let path = |var: &str| std::env::var_os(var).map(PathBuf::from);
    volery_server::app(st, path("VOLERY_UI_DIR"), path("VOLERY_DOWNLOADS_DIR"))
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o600))?;
        }
        println!("Backed up {} to {dest}.", db_path.display());
        println!("Chats in it are end-to-end encrypted, but it also holds this server's notification key and any unused install codes. Keep it private.");
        return Ok(());
    }
    let existing = || -> state::anyhow_like::Result<db::Db> {
        let path = PathBuf::from(std::env::var("VOLERY_DB").unwrap_or_else(|_| "volery.db".into()));
        if !path.exists() {
            return Err(format!("there's no database at {}. Set VOLERY_DB to the server's database file.", path.display()).into());
        }
        Ok(db::Db::open(&path)?)
    };
    match args.first().map(String::as_str) {
        Some("accounts") => {
            let all = existing()?.account_summaries()?;
            if all.is_empty() {
                println!("No accounts yet.");
            }
            for (id, created, sessions, bytes) in all {
                let days = (db::now() - created).max(0) / 86_400;
                println!("{}  created {days} days ago  {sessions} chats  {:.1} MB", hex::encode(id), bytes as f64 / 1e6);
            }
            return Ok(());
        }
        Some("delete-account") => {
            let usage = "usage: volery-server delete-account <id>   (stop the server first; `volery-server accounts` lists the ids)";
            let id: [u8; 16] = args.get(1).and_then(|a| hex::decode(a).ok()).and_then(|b| b.try_into().ok()).ok_or(usage)?;
            if !existing()?.delete_account(&id)? {
                return Err("there's no account with that id".into());
            }
            println!("Deleted the account and everything stored for it. A running server drops its connections within a minute.");
            if existing()?.accounts()?.is_empty() && std::env::var("VOLERY_SIGNUP").map_or(true, |v| v == "first") {
                println!("warning: that was the last account, and VOLERY_SIGNUP is \"first\": the next person to open this server can create an account on it.");
            }
            return Ok(());
        }
        // For container health checks: asks the running server whether it's well.
        Some("health") => {
            use std::io::{Read, Write};
            let port = std::env::var("VOLERY_LISTEN").ok().and_then(|l| l.parse::<SocketAddr>().ok()).map_or(7878, |a| a.port());
            let limit = std::time::Duration::from_secs(5);
            let mut s = std::net::TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), limit)?;
            s.set_read_timeout(Some(limit))?;
            s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
            let mut answer = String::new();
            s.read_to_string(&mut answer)?;
            if answer.split_whitespace().nth(1) != Some("200") {
                return Err("the server isn't healthy".into());
            }
            println!("ok");
            return Ok(());
        }
        Some(other) => return Err(format!("unknown command {other:?}. Commands: backup, accounts, delete-account, health").into()),
        None => {}
    }
    volery_server::trust_private_proxy(matches!(std::env::var("VOLERY_TRUSTED_PROXY").as_deref(), Ok("1" | "true")));
    if let Ok(t) = std::env::var("VOLERY_METRICS_TOKEN")
        && !t.is_empty()
        && t.len() < 16
    {
        tracing::warn!("VOLERY_METRICS_TOKEN is shorter than 16 characters, so metrics stay off. Use a longer token.");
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
    // `delete-account` runs in another process: connections of a deleted account end within seconds.
    let watcher = st.clone();
    tokio::spawn(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            t.tick().await;
            let st = watcher.clone();
            let _ = tokio::task::spawn_blocking(move || st.drop_deleted_accounts()).await;
        }
    });
    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("listening on http://{listen}");
    let closing = st.clone();
    axum::serve(volery_server::gate::GatedListener(listener), app(st).into_make_service_with_connect_info::<volery_server::gate::Peer>())
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            // Clients get a close frame and reconnect to the next instance.
            closing.kick_all();
        })
        .await?;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    Ok(())
}

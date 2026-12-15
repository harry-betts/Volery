//! `voleryd` — the Volery device daemon.
//!
//! ```text
//! voleryd join <code> [--name NAME] [--no-run]   enrol this machine (code from the web app)
//! voleryd run                                    run (what the service unit starts)
//! voleryd status                                 show account, server and agents
//! voleryd agents                                 list detected agents
//! voleryd leave                                  forget this machine's keys
//! voleryd mock-agent                             scripted ACP agent for testing
//! ```
//!
//! Set `VOLERY_MOCK_AGENT=1` to offer the mock agent, `VOLERY_HOME` to change
//! the state directory, `RUST_LOG=debug` for verbose logs.

mod acp;
mod agent;
mod byok;
mod config;
mod fleet;
mod mock;
mod orchestrate;
mod rpc;
mod run;
mod sessiond;
mod terminal;
mod workspaces;

use std::time::Duration;

use config::{Paths, State};
use volery_core::{
    join::{self, DeviceHello, JoinCode},
    keys::Identity,
};
use volery_net::Connection;
use volery_protocol::{
    roster::{Role, SignedRoster},
    wire::{Request, Response},
};

fn usage() -> ! {
    eprintln!(
        "usage:\n  voleryd join <code> [--no-run]\n  voleryd run\n  voleryd status\n  voleryd agents\n  voleryd leave\n  voleryd update [--check]   (verified with the pinned release key)\n  voleryd mock-agent\n  voleryd fleet-mcp   (started by the daemon for orchestrator sessions)"
    );
    std::process::exit(2)
}

fn init_logs() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let paths = Paths::new(config::home());
    match args.first().map(String::as_str) {
        Some("mock-agent") => mock::main().await,
        Some("orchestrator-agent") => byok::main().await,
        // Pretend provider sign-in for the mock agent (tests and demos).
        Some("mock-login") => mock_login(args.get(1).map(String::as_str) == Some("--status")),
        Some("fleet-mcp") => fleet::mcp_main(&args[1..]).await,
        Some("join") => {
            init_logs();
            let code = args.get(1).unwrap_or_else(|| usage());
            if let Err(e) = join_cmd(&paths, code).await {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
            if !args.iter().any(|a| a == "--no-run") {
                run_cmd(paths).await;
            }
        }
        Some("sessiond") => {
            init_logs();
            sessiond::main().await
        }
        Some("run") => {
            init_logs();
            run_cmd(paths).await;
        }
        Some("status") => match (paths.state(), paths.identity()) {
            (Some(s), Some(id)) => {
                println!("server:       {}", s.server);
                println!("account:      {}", s.account);
                println!("device id:    {}", volery_core::id_hex(&id.id));
                println!("safety code:  {}", id.safety_code());
                println!("state dir:    {}", paths.dir.display());
                println!("agents:       {}", config::detect_agents(&paths).iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", "));
            }
            _ => println!("not joined (state dir {})", paths.dir.display()),
        },
        Some("update") => {
            if let Err(e) = update_cmd(&paths, args.iter().any(|a| a == "--check")).await {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Some("agents") => {
            for a in config::detect_agents(&paths) {
                println!("{:<12} {:<12} {}", a.id, a.name, a.command.join(" "));
            }
        }
        Some("leave") => {
            // End this machine's agent sessions first: nobody could watch or stop them afterwards.
            sessiond::shutdown_running().await;
            for f in ["identity.cbor", "state.json", "roster.cbor", "policy.json"] {
                let _ = std::fs::remove_file(paths.dir.join(f));
            }
            println!("Removed this machine's Volery keys. Also remove it in the web app (Device → Remove).");
        }
        _ => usage(),
    }
}

async fn run_cmd(paths: Paths) {
    let (mut d, ev_rx) = match run::Daemon::load(paths) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    d.fleet_mcp = Some(fleet::provider());
    fleet::serve_local(&d).await;
    d.run(ev_rx).await;
}

async fn join_cmd(paths: &Paths, code: &str) -> Result<(), String> {
    if paths.state().is_some() {
        return Err(format!("this machine already belongs to an account (state in {}). Run `voleryd leave` first.", paths.dir.display()));
    }
    let code = JoinCode::decode(code).map_err(|e| e.to_string())?;
    let me = Identity::generate().map_err(|e| e.to_string())?;
    let hello = DeviceHello { hostname: config::hostname(), os: config::os_name() };
    let req = join::enrol_request(&code, &me, &hello).map_err(|e| e.to_string())?;

    let (conn, _push) = Connection::connect(&code.server).await.map_err(|e| e.to_string())?;
    conn.request(Request::Enrol { token: code.token.clone(), endpoint: me.id, sig_pk: me.sig_pk(), kem_pk: me.kem_pk_bytes(), mac: req.mac, info_ct: req.info_ct })
        .await
        .map_err(|e| e.to_string())?;

    eprintln!();
    eprintln!("  Waiting for approval in your browser.");
    eprintln!("  Check the browser shows this machine as \"{}\" with safety code:", hello.hostname);
    eprintln!();
    eprintln!("      {}", me.safety_code());
    eprintln!();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(60 * 60);
    let (account, chain) = loop {
        if tokio::time::Instant::now() > deadline {
            return Err("timed out waiting for approval".into());
        }
        match conn.request(Request::EnrolStatus { token: code.token.clone() }).await {
            Ok(Response::EnrolStatus { account: Some(a), roster: Some(chain) }) => break (a, chain),
            Ok(_) => {}
            Err(e) => return Err(e.to_string()),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    };

    // Trust nothing the server says: the roster must chain to the account fingerprint from the code
    // and contain *our* keys.
    let roster = SignedRoster::verify_chain(&chain, Some(&code.account_fpr())).map_err(|e| format!("approval failed verification: {e}"))?;
    let entry = roster.entry(&me.id).ok_or("approved roster doesn't contain this device")?;
    if entry.role != Role::Device || entry.sig_pk != me.sig_pk() || entry.kem_pk != me.kem_pk_bytes() {
        return Err("approved roster has different keys for this device — refusing".into());
    }
    std::fs::create_dir_all(&paths.dir).map_err(|e| e.to_string())?;
    paths.save_identity(&me).map_err(|e| e.to_string())?;
    paths.save_roster_chain(&chain).map_err(|e| e.to_string())?;
    paths
        .save_state(&State { server: code.server.clone(), account: volery_core::id_hex(&account), account_fpr: ::hex::encode(code.account_fpr()), name: hello.hostname, release_key: code.release_key.as_ref().map(::hex::encode) })
        .map_err(|e| e.to_string())?;
    eprintln!("  Approved. This machine is now part of your Volery account.");
    Ok(())
}

/// Downloads the latest `voleryd` from the server and installs it, but only if
/// the release checksums are signed by the release key pinned at join time.
async fn update_cmd(paths: &config::Paths, check_only: bool) -> Result<(), String> {
    let state = paths.state().ok_or("not joined yet")?;
    let key = state.release_key.ok_or("no release key is pinned for this device (its server didn't publish one when it joined), so updates can't be verified. Reinstall from the web app instead.")?;
    let key = ::hex::decode(key).map_err(|e| e.to_string())?;
    let os = std::env::consts::OS.replace("macos", "darwin");
    let arch = std::env::consts::ARCH;
    let name = format!("voleryd-{os}-{arch}");
    let base = format!("{}/download", state.server.trim_end_matches('/'));
    let get = |f: String| {
        let url = format!("{base}/{f}");
        async move { volery_net::http::get(&url).await.map_err(|e| e.to_string()) }
    };
    let sums = get("SHA256SUMS".into()).await?;
    let sig = get("SHA256SUMS.sig".into()).await.map_err(|e| format!("release signature missing ({e})"))?;
    volery_core::release::verify_sums(&key, &sums, &String::from_utf8_lossy(&sig)).map_err(|e| format!("refusing update: {e}"))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let current = std::fs::read(&exe).map_err(|e| e.to_string())?;
    if volery_core::release::check_file(&sums, &name, &current).is_ok() {
        println!("voleryd is up to date (signed release).");
        return Ok(());
    }
    if check_only {
        println!("A signed update is available. Run: voleryd update");
        return Ok(());
    }
    let bin = get(name.clone()).await?;
    volery_core::release::check_file(&sums, &name, &bin).map_err(|e| format!("refusing update: {e}"))?;
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, &bin).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &exe).map_err(|e| e.to_string())?;
    println!("Installed the signed update to {}. Restart the service (running agents keep going in sessiond).", exe.display());
    Ok(())
}

/// `voleryd mock-login [--status]`: a stand-in for a provider's CLI sign-in:
/// prints a link, reads a pasted code, remembers being signed in.
fn mock_login(status: bool) {
    let marker = config::home().join("mock-signed-in");
    if status {
        std::process::exit(if marker.exists() { 0 } else { 1 });
    }
    println!("To sign in to the mock provider, open:\n\n  https://example.invalid/mock/login?device=demo\n");
    print!("Paste the code shown after signing in: ");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let mut code = String::new();
    let _ = std::io::stdin().read_line(&mut code);
    if code.trim().is_empty() {
        eprintln!("No code entered.");
        std::process::exit(1);
    }
    let _ = std::fs::write(&marker, "ok");
    println!("Signed in.");
}

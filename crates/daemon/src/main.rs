//! `voleryd` — the Volery device daemon.
//!
//! ```text
//! voleryd join <code> [--name NAME] [--no-run]   enrol this machine (code from the web app)
//! voleryd run                                    run (what the service unit starts)
//! voleryd status                                 show account, server and agents
//! voleryd agents                                 list detected agents
//! voleryd update [--check]                       install a signed update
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

const USAGE: &str = "\
Volery device daemon: runs AI agents on this machine for your Volery account.

usage:
  voleryd join <code> [--name NAME] [--no-run]
        Add this machine to your account. Get the code in the web app under
        Devices -> Add device. --name proposes a device name (you can change it
        when you approve); --no-run stops after joining instead of running.
  voleryd run              Run the daemon (what the service starts).
  voleryd status           Show the account, server and detected agents.
  voleryd agents           List the agents found on this machine.
  voleryd update [--check] Install a signed update from your server.
  voleryd leave            Forget this machine's keys.
  voleryd help             Show this help.

Environment: VOLERY_HOME (state folder), VOLERY_MOCK_AGENT=1 (a free test agent),
RUST_LOG=debug (verbose logs).
";

fn usage(code: i32) -> ! {
    if code == 0 {
        print!("{USAGE}");
    } else {
        eprint!("{USAGE}");
    }
    std::process::exit(code)
}

fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
}

/// `join`'s arguments: the code may come anywhere among the flags.
#[derive(Debug, PartialEq)]
struct JoinArgs {
    code: String,
    name: Option<String>,
    run: bool,
}

fn parse_join(args: &[String]) -> Result<JoinArgs, String> {
    let (mut code, mut name, mut run) = (None, None, true);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--no-run" => run = false,
            "--name" => name = Some(it.next().ok_or("--name needs a value, e.g. --name \"Build box\"")?.clone()),
            _ if a.starts_with("--name=") => name = Some(a["--name=".len()..].to_owned()),
            _ if a.starts_with('-') => return Err(format!("unknown option {a}")),
            _ if code.is_some() => return Err("give only one join code".into()),
            _ => code = Some(a.clone()),
        }
    }
    let name = name.map(|n| n.trim().to_owned());
    if name.as_ref().is_some_and(|n| n.is_empty() || n.chars().count() > 64) {
        return Err("--name must be 1 to 64 characters".into());
    }
    Ok(JoinArgs { code: code.ok_or("the join code is missing. Get one in the web app under Devices -> Add device.")?, name, run })
}

fn init_logs() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();
}

fn main() {
    // Agents installed per user live outside a service manager's PATH.
    config::augment_path();
    tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime").block_on(cli());
}

async fn cli() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let paths = Paths::new(config::home());
    let cmd = args.first().map(String::as_str);
    let user_facing = matches!(cmd, Some("join" | "run" | "status" | "agents" | "update" | "leave"));
    if matches!(cmd, Some("-h" | "--help" | "help")) || (user_facing && wants_help(&args[1..])) {
        usage(0);
    }
    match cmd {
        Some("mock-agent") => mock::main().await,
        Some("orchestrator-agent") => byok::main().await,
        // Pretend provider sign-in for the mock agent (tests and demos).
        Some("mock-login") => mock_login(args.get(1).map(String::as_str) == Some("--status")),
        Some("fleet-mcp") => fleet::mcp_main(&args[1..]).await,
        Some("join") => {
            let j = match parse_join(&args[1..]) {
                Ok(j) => j,
                Err(e) => {
                    eprintln!("error: {e}\nRun `voleryd help` to see the commands.");
                    std::process::exit(2);
                }
            };
            init_logs();
            if let Err(e) = join_cmd(&paths, &j.code, j.name.as_deref()).await {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
            if j.run {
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
            let agents = config::detect_agents(&paths);
            if agents.is_empty() {
                println!("No agents found. Install one (see docs/agents.md), then run `voleryd agents` again.");
            }
            for a in agents {
                println!("{:<16} {:<24} {}", a.id, a.name, a.command.join(" "));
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
        Some(other) => {
            eprintln!("error: unknown command {other:?}\nRun `voleryd help` to see the commands.");
            std::process::exit(2)
        }
        None => usage(2),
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

/// Plain words for the server's answers to a join attempt.
fn join_error(e: volery_net::Error) -> String {
    match &e {
        volery_net::Error::Server(w) if w.code == "conflict" => "this join code was already used by another device. In the web app, open Devices -> Add device to get a new one.".into(),
        volery_net::Error::Server(w) if w.code == "not_found" => "this join code has expired or is unknown. In the web app, open Devices -> Add device to get a new one.".into(),
        volery_net::Error::Transport(_) | volery_net::Error::Timeout => format!("couldn't reach the Volery server ({e}). Check this machine's network connection and try again."),
        _ => e.to_string(),
    }
}

/// The keys generated for a join that hasn't been approved yet, so running
/// `voleryd join` again with the same code (after Ctrl-C, a lost connection)
/// carries on instead of being refused as "another device".
#[derive(serde::Serialize, serde::Deserialize)]
struct PendingJoin {
    token: String,
    identity: String,
}

const PENDING_JOIN: &str = "join-pending.json";

fn pending_identity(paths: &Paths, token: &str) -> Option<Identity> {
    let p: PendingJoin = serde_json::from_slice(&std::fs::read(paths.dir.join(PENDING_JOIN)).ok()?).ok()?;
    if p.token != token {
        return None;
    }
    Identity::import(&::hex::decode(&p.identity).ok()?).ok()
}

async fn join_cmd(paths: &Paths, code: &str, name: Option<&str>) -> Result<(), String> {
    if paths.state().is_some() {
        return Err(format!("this machine already belongs to an account (state in {}). Run `voleryd leave` first.", paths.dir.display()));
    }
    let code = JoinCode::decode(code).map_err(|_| "that doesn't look like a join code. Copy the whole `voleryd join …` command from the web app (Devices -> Add device).".to_string())?;
    let me = match pending_identity(paths, &code.token) {
        Some(me) => me,
        None => {
            let me = Identity::generate().map_err(|e| e.to_string())?;
            let pending = PendingJoin { token: code.token.clone(), identity: ::hex::encode(me.export()) };
            paths.write_secret(PENDING_JOIN, &serde_json::to_vec(&pending).expect("json")).map_err(|e| format!("{}: {e}", paths.dir.display()))?;
            me
        }
    };
    let hello = DeviceHello { hostname: name.map(str::to_owned).unwrap_or_else(config::hostname), os: config::os_name() };
    let req = join::enrol_request(&code, &me, &hello).map_err(|e| e.to_string())?;

    let (mut conn, mut _push) = Connection::connect(&code.server).await.map_err(join_error)?;
    conn.request(Request::Enrol { token: code.token.clone(), endpoint: me.id, sig_pk: me.sig_pk(), kem_pk: me.kem_pk_bytes(), mac: req.mac, info_ct: req.info_ct })
        .await
        .map_err(join_error)?;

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
            Err(e @ volery_net::Error::Server(_)) => return Err(join_error(e)),
            // A dropped connection while waiting: try again.
            Err(e) => {
                tracing::warn!("waiting for approval: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
                match Connection::connect(&code.server).await {
                    Ok((c, p)) => (conn, _push) = (c, p),
                    Err(e) => tracing::warn!("reconnecting: {e}"),
                }
                continue;
            }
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
    let _ = std::fs::remove_file(paths.dir.join(PENDING_JOIN));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn join_arguments() {
        assert_eq!(parse_join(&args(&["v1.abc"])), Ok(JoinArgs { code: "v1.abc".into(), name: None, run: true }));
        assert_eq!(parse_join(&args(&["--no-run", "--name", "Build box", "v1.abc"])), Ok(JoinArgs { code: "v1.abc".into(), name: Some("Build box".into()), run: false }));
        assert_eq!(parse_join(&args(&["v1.abc", "--name=NAS"])).unwrap().name.as_deref(), Some("NAS"));
        assert!(parse_join(&args(&["--name"])).is_err());
        assert!(parse_join(&args(&["--no-run"])).unwrap_err().contains("join code is missing"));
        assert!(parse_join(&args(&["v1.a", "v1.b"])).is_err());
        assert!(parse_join(&args(&["v1.a", "--nmae", "x"])).unwrap_err().contains("unknown option"));
        assert!(parse_join(&args(&["v1.a", "--name", "  "])).is_err());
        assert!(wants_help(&args(&["--help"])) && wants_help(&args(&["v1.a", "-h"])) && !wants_help(&args(&["v1.a"])));
    }
}

//! `voleryd` — the Volery device daemon.
//!
//! ```text
//! voleryd join <code> [--name NAME] [--no-run]   enrol this machine (code from the web app)
//! voleryd run [--background]                     run (what the service starts)
//! voleryd stop                                   stop a voleryd started with --background
//! voleryd status                                 show account, server and agents
//! voleryd agents                                 list detected agents
//! voleryd update [--check]                       install a signed update
//! voleryd leave                                  forget this machine's keys
//! voleryd mock-agent                             scripted ACP agent for testing
//! ```
//!
//! Set `VOLERY_MOCK_AGENT=1` to offer the mock agent, `VOLERY_HOME` (or
//! `--home <dir>`) to change the state directory, `RUST_LOG=debug` for verbose logs.

mod acp;
mod activity;
mod agent;
mod byok;
mod config;
mod danger;
mod fleet;
mod ipc;
mod mock;
mod orchestrate;
mod procs;
mod pty;
mod replay;
mod rpc;
mod run;
mod allowlist;
mod schedules;
mod sessiond;
mod update;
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
  voleryd run --background Start it in the background (no window) and return.
  voleryd stop             Stop a voleryd started in the background.
  voleryd status           Show the account, server and detected agents.
  voleryd agents           List the agents found on this machine.
  voleryd update [--check] Install a signed update from your server. (A running
                           voleryd also updates itself; see Device settings.)
  voleryd version          Show which version this is.
  voleryd leave            Forget this machine's keys.
  voleryd help             Show this help.

Options: --home <dir> (state folder; or the VOLERY_HOME variable).
Environment: VOLERY_MOCK_AGENT=1 (a free test agent), RUST_LOG=debug (verbose logs).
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
    // `--home <dir>` anywhere: the state folder (a Windows logon task can't set
    // environment variables). Set before any thread starts.
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--home") {
        match args.get(i + 1) {
            // SAFETY: nothing else runs yet, so nothing reads the environment concurrently.
            Some(dir) => unsafe { std::env::set_var("VOLERY_HOME", dir) },
            None => {
                eprintln!("error: --home needs a folder");
                std::process::exit(2);
            }
        }
    }
    // Agents installed per user live outside a service manager's PATH.
    config::augment_path();
    // On a thread with a roomy stack: the daemon's main future is large, and
    // Windows gives the main thread only 1 MB (Linux and macOS 8 MB).
    let main = std::thread::Builder::new()
        .name("voleryd".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(8 * 1024 * 1024).build().expect("tokio runtime").block_on(cli()))
        .expect("main thread");
    if main.join().is_err() {
        std::process::exit(101);
    }
}

async fn cli() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--home") {
        args.drain(i..(i + 2).min(args.len()));
    }
    let paths = Paths::new(config::home());
    let cmd = args.first().map(String::as_str);
    let user_facing = matches!(cmd, Some("join" | "run" | "stop" | "status" | "agents" | "update" | "leave"));
    if matches!(cmd, Some("-h" | "--help" | "help")) || (user_facing && wants_help(&args[1..])) {
        usage(0);
    }
    match cmd {
        // Also how a downloaded update is checked before it's installed.
        Some("version" | "--version" | "-V") => println!("voleryd {}", update::VERSION),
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
        Some("run") if args.iter().any(|a| a == "--background") => background_cmd().await,
        Some("run") => {
            init_logs();
            run_cmd(paths).await;
        }
        Some("stop") => stop_cmd().await,
        // Started by `run --background`: keeps `voleryd run` going, like a service manager.
        Some("supervise") => supervise_cmd().await,
        Some("status") => match (paths.state(), paths.identity()) {
            (Some(s), Some(id)) => {
                println!("server:       {}", s.server);
                println!("account:      {}", s.account);
                println!("device id:    {}", volery_core::id_hex(&id.id));
                println!("safety code:  {}", id.safety_code());
                println!("state dir:    {}", paths.dir.display());
                println!("agents:       {}", config::detect_agents(&paths).iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", "));
            }
            _ => println!("This machine hasn't joined a Volery account (state folder {}). Run `voleryd join <code>`; get the code in the web app under Devices -> Add device.", paths.dir.display()),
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
        Some("leave") => leave_cmd(&paths).await,
        Some(other) => {
            eprintln!("error: unknown command {other:?}\nRun `voleryd help` to see the commands.");
            std::process::exit(2)
        }
        None => usage(2),
    }
}

async fn run_cmd(paths: Paths) {
    update::guard(&paths.dir, paths.state().map(|s| s.server));
    let (mut d, ev_rx) = match run::Daemon::load(paths) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    // For `voleryd stop`.
    let _ = std::fs::write(config::home().join(PID_FILE), std::process::id().to_string());
    d.fleet_mcp = Some(fleet::provider());
    fleet::serve_local(&d).await;
    d.run(ev_rx).await;
}

const PID_FILE: &str = "voleryd.pid";
const SUPERVISOR_PID_FILE: &str = "voleryd-supervisor.pid";

/// `voleryd run --background`: starts a detached supervisor (no console
/// window on Windows) that runs `voleryd run` and restarts it if it stops
/// while this machine is still joined, and returns. Its log is in the state folder.
async fn background_cmd() {
    let home = config::home();
    if daemon_running().await {
        println!("voleryd is already running for {}.", home.display());
        return;
    }
    if Paths::new(home.clone()).state().is_none() {
        eprintln!("error: this machine hasn't joined a Volery account yet (state folder {}). Run `voleryd join <code>` first.", home.display());
        std::process::exit(1);
    }
    let _ = std::fs::create_dir_all(&home);
    let log_path = home.join("voleryd.log");
    let (exe, log) = match (std::env::current_exe(), std::fs::OpenOptions::new().create(true).append(true).open(&log_path)) {
        (Ok(e), Ok(l)) => (e, l),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("error: couldn't start voleryd: {e}");
            std::process::exit(1);
        }
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("supervise").env("VOLERY_HOME", &home).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(log);
    procs::detach(&mut cmd);
    if let Err(e) = cmd.spawn() {
        eprintln!("error: couldn't start voleryd: {e}");
        std::process::exit(1);
    }
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if daemon_running().await {
            println!("voleryd is running in the background. Its log is {}.", log_path.display());
            return;
        }
    }
    eprintln!("error: voleryd didn't start. See its log: {}", log_path.display());
    std::process::exit(1);
}

/// `voleryd supervise`: runs `voleryd run` and starts it again (after 5 s,
/// doubling up to a minute) whenever it stops while this machine still has
/// its account; a removed device deletes its keys before exiting, which ends this.
async fn supervise_cmd() {
    let home = config::home();
    let _ = std::fs::write(home.join(SUPERVISOR_PID_FILE), std::process::id().to_string());
    let Ok(exe) = std::env::current_exe() else { return };
    let mut wait = Duration::from_secs(5);
    loop {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(home.join("voleryd.log"));
        let mut cmd = tokio::process::Command::new(&exe);
        cmd.arg("run").env("VOLERY_HOME", &home).env("VOLERY_SUPERVISED", "1").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
        if let Ok(l) = log {
            cmd.stderr(l);
        }
        let started = std::time::Instant::now();
        let status = match cmd.spawn() {
            Ok(mut child) => child.wait().await.ok(),
            Err(e) => {
                eprintln!("voleryd supervise: couldn't start voleryd: {e}");
                None
            }
        };
        if Paths::new(home.clone()).state().is_none() {
            break;
        }
        // A run that lasted a while was healthy: start again soon.
        if started.elapsed() > Duration::from_secs(600) {
            wait = Duration::from_secs(5);
        }
        eprintln!("voleryd stopped ({}); starting it again in {}s", status.map(|s| s.to_string()).unwrap_or_else(|| "didn't start".into()), wait.as_secs());
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(60));
    }
    let _ = std::fs::remove_file(home.join(SUPERVISOR_PID_FILE));
}

/// `voleryd stop`: stops the voleryd serving this state folder (not sessiond,
/// so open chats keep running and are picked up again on the next start).
async fn stop_cmd() {
    if !daemon_running().await {
        println!("voleryd isn't running for {}.", config::home().display());
        return;
    }
    if stop_daemon().await {
        println!("Stopped voleryd.");
    } else {
        eprintln!("error: couldn't stop voleryd. Its process id is in {}.", config::home().join(PID_FILE).display());
        std::process::exit(1);
    }
}

/// Stops the `voleryd run` recorded in the pid file, if it's really ours
/// (its supervisor first, so it isn't started again).
async fn stop_daemon() -> bool {
    let sup = std::fs::read_to_string(config::home().join(SUPERVISOR_PID_FILE)).ok().and_then(|p| p.trim().parse::<i32>().ok()).filter(|p| *p > 1);
    if let Some(sup) = sup.filter(|p| procs::is_voleryd(*p, "supervise")) {
        procs::stop(sup, true);
    }
    let _ = std::fs::remove_file(config::home().join(SUPERVISOR_PID_FILE));
    let pid = std::fs::read_to_string(config::home().join(PID_FILE)).ok().and_then(|p| p.trim().parse::<i32>().ok()).filter(|p| *p > 1);
    let Some(pid) = pid.filter(|p| procs::is_voleryd(*p, "run") || procs::is_voleryd(*p, "join")) else { return false };
    for (force, wait) in [(false, 50), (true, 20)] {
        procs::stop(pid, force);
        for _ in 0..wait {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !daemon_running().await {
                let _ = std::fs::remove_file(config::home().join(PID_FILE));
                return true;
            }
        }
    }
    false
}

/// `voleryd leave`: ends this machine's agent sessions (nobody could watch or
/// stop them afterwards) and forgets its account keys.
async fn leave_cmd(paths: &Paths) {
    // A running `voleryd run` would start sessiond again and keep serving with
    // the keys it holds in memory: stop it first.
    let mut stopped_service = false;
    if daemon_running().await {
        stop_service().await;
        for _ in 0..50 {
            if !daemon_running().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if daemon_running().await {
            let how = if cfg!(windows) { "voleryd stop" } else { "systemctl --user stop voleryd" };
            eprintln!("error: voleryd is still running on this machine. Stop it first ({how}, or Ctrl-C where `voleryd run` runs), then run `voleryd leave` again.");
            std::process::exit(1);
        }
        stopped_service = true;
    }
    if !sessiond::shutdown_running().await {
        eprintln!(
            "error: couldn't stop voleryd's session supervisor, so agents may still be running. Its process id is in {}. Stop that process, then run `voleryd leave` again.",
            paths.dir.join("sessiond.pid").display()
        );
        std::process::exit(1);
    }
    paths.forget_account();
    println!("Ended this machine's sessions and removed its Volery keys. Also remove it in the web app (Device → Remove).");
    if stopped_service {
        if cfg!(windows) {
            println!("voleryd is stopped. To keep it from starting at sign-in, run in PowerShell: Unregister-ScheduledTask -TaskName Volery -Confirm:$false");
        } else if cfg!(target_os = "macos") {
            println!("The voleryd service is stopped. To keep it from starting at login, delete ~/Library/LaunchAgents/dev.volery.voleryd.plist.");
        } else {
            println!("The voleryd service is stopped. To keep it from starting again: systemctl --user disable voleryd");
        }
    }
}

/// Whether a `voleryd run` serves this state folder (it listens on the fleet socket).
async fn daemon_running() -> bool {
    ipc::connect(&fleet::socket_path()).await.is_ok()
}

/// Asks the service manager to stop the voleryd service (installed by
/// deploy/install.sh), if that service uses this state folder.
async fn stop_service() {
    if cfg!(windows) {
        // A logon task starts `voleryd run --background`, which detaches: stop that process.
        stop_daemon().await;
        return;
    }
    let home = config::home();
    let quiet = |c: &mut std::process::Command| {
        let _ = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    };
    if cfg!(target_os = "macos") {
        let Some(user) = std::env::var_os("HOME") else { return };
        let plist = std::path::Path::new(&user).join("Library/LaunchAgents/dev.volery.voleryd.plist");
        let text = std::fs::read_to_string(&plist).unwrap_or_default();
        let ours = format!("<string>{}</string>", home.display().to_string().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
        if text.contains(&ours) {
            quiet(std::process::Command::new("launchctl").arg("unload").arg(plist));
        }
    } else {
        let env = std::process::Command::new("systemctl").args(["--user", "show", "voleryd.service", "--property=Environment", "--value"]).stderr(std::process::Stdio::null()).output();
        let env = env.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        if service_uses_home(&env, &home.display().to_string()) {
            quiet(std::process::Command::new("systemctl").args(["--user", "stop", "voleryd.service"]));
        }
    }
}

/// Whether a systemd unit's `Environment` (as `systemctl show` prints it) sets `VOLERY_HOME` to `home`.
fn service_uses_home(env: &str, home: &str) -> bool {
    let home = home.trim_end_matches('/');
    env.split_whitespace().any(|kv| kv.trim_matches('"').strip_prefix("VOLERY_HOME=").is_some_and(|v| v.trim_end_matches('/') == home))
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
            return Err("nobody approved this machine within an hour. Get a new code in the web app (Devices -> Add device) and run `voleryd join` again.".into());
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
    let roster = SignedRoster::verify_chain(&chain, Some(&code.account_fpr())).map_err(|e| format!("the approval didn't pass verification, so this machine didn't join ({e}). Get a new code in the web app (Devices -> Add device) and run `voleryd join` again."))?;
    let entry = roster.entry(&me.id).ok_or("the approval doesn't include this machine, so it didn't join. Get a new code in the web app (Devices -> Add device) and run `voleryd join` again.")?;
    if entry.role != Role::Device || entry.sig_pk != me.sig_pk() || entry.kem_pk != me.kem_pk_bytes() {
        return Err("the approval names different keys than the ones this machine made, so it didn't join. Get a new code in the web app (Devices -> Add device) and run `voleryd join` again.".into());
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
    let state = paths.state().ok_or("this machine hasn't joined a Volery account yet. Run `voleryd join <code>` first.")?;
    let key = state.release_key.ok_or("no release key is pinned for this device (its server didn't publish one when it joined), so updates can't be verified. Reinstall from the web app instead.")?;
    let key = ::hex::decode(key).map_err(|e| e.to_string())?;
    let os = std::env::consts::OS.replace("macos", "darwin");
    let arch = std::env::consts::ARCH;
    let name = format!("voleryd-{os}-{arch}{}", std::env::consts::EXE_SUFFIX);
    let base = format!("{}/download", state.server.trim_end_matches('/'));
    let get = |f: String| {
        let url = format!("{base}/{f}");
        async move { volery_net::http::get(&url).await.map_err(|e| e.to_string()) }
    };
    let sums = get("SHA256SUMS".into()).await?;
    let sig = get("SHA256SUMS.sig".into()).await.map_err(|e| format!("couldn't get the update's signature from the server ({e})"))?;
    volery_core::release::verify_sums(&key, &sums, &String::from_utf8_lossy(&sig)).map_err(|e| format!("the update didn't pass verification, so it wasn't installed: {e}"))?;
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
    volery_core::release::check_file(&sums, &name, &bin).map_err(|e| format!("the update didn't pass verification, so it wasn't installed: {e}"))?;
    let tmp = exe.with_extension("new");
    std::fs::write(&tmp, &bin).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    // Signed isn't enough: an older release is signed too, with whatever was wrong with it.
    let runnable = if cfg!(windows) { exe.with_extension("new.exe") } else { tmp.clone() };
    if runnable != tmp {
        std::fs::copy(&tmp, &runnable).map_err(|e| e.to_string())?;
    }
    let offered = update::version_of(&runnable);
    if runnable != tmp {
        let _ = std::fs::remove_file(&runnable);
    }
    // `voleryd help` says "voleryd 1.2.3".
    match offered.map(|v| v.strip_prefix("voleryd ").map(str::to_owned).unwrap_or(v)) {
        Ok(v) if update::newer(update::VERSION, &v) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("your server offers voleryd {v}, which is older than the {} on this device, so it wasn't installed. Update your server, then try again.", update::VERSION));
        }
        Ok(_) => {}
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("the update doesn't run on this machine, so it wasn't installed: {e}"));
        }
    }
    // Windows won't replace a running program's file, but lets it be renamed.
    #[cfg(windows)]
    {
        let old = exe.with_extension("old.exe");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&exe, &old).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &exe).map_err(|e| e.to_string())?;
    println!("Installed the signed update to {}.", exe.display());
    // The installer restarts the service and sessiond itself, and says so.
    if std::env::var_os("VOLERY_INSTALLER").is_none() {
        println!("{}", after_update_note(&paths.dir));
    }
    Ok(())
}

/// What to restart after `voleryd update`. Restarting the service restarts only
/// `voleryd`: agents run in sessiond, which outlives it (so open chats keep
/// going) and keeps running the previous version until it restarts too.
fn after_update_note(dir: &std::path::Path) -> String {
    if cfg!(windows) {
        let pid_file = dir.join("sessiond.pid");
        let full = format!("voleryd stop; Stop-Process -Id (Get-Content '{}'); voleryd run --background", pid_file.display());
        return match (sessiond::running_pid().is_some(), sessiond::has_open_sessions()) {
            (false, _) => "Restart voleryd to use it: voleryd stop; voleryd run --background".into(),
            (true, true) => "Restart voleryd to use it: voleryd stop; voleryd run --background\nOpen chats switch to it by themselves once no agent is replying.".into(),
            (true, false) => format!("Restart voleryd and its agent supervisor (sessiond) to use it; no chats are open, so nothing is interrupted (in PowerShell): {full}"),
        };
    }
    let (restart, stop, start) = if cfg!(target_os = "macos") {
        let plist = "~/Library/LaunchAgents/dev.volery.voleryd.plist";
        (format!("launchctl unload {plist} && launchctl load {plist}"), format!("launchctl unload {plist}"), format!("launchctl load {plist}"))
    } else {
        ("systemctl --user restart voleryd".to_owned(), "systemctl --user stop voleryd".to_owned(), "systemctl --user start voleryd".to_owned())
    };
    let pid_file = dir.join("sessiond.pid");
    // Stop voleryd first, or it would start a new sessiond from the old binary.
    let full = format!("{stop} && kill $(cat '{}') && {start}", pid_file.display());
    if sessiond::running_pid().is_none() {
        return format!("Restart the service to use it: {restart}");
    }
    if sessiond::has_open_sessions() {
        format!(
            "Restart the service to use it: {restart}\n\
             Open chats switch to it by themselves once no agent is replying."
        )
    } else {
        format!("Restart the service and its agent supervisor (sessiond) to use it; no chats are open, so nothing is interrupted: {full}")
    }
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

    #[test]
    fn leave_stops_only_the_service_for_this_state_folder() {
        let env = "PATH=/usr/bin:/bin VOLERY_HOME=/home/me/.local/share/volery RUST_LOG=info";
        assert!(service_uses_home(env, "/home/me/.local/share/volery"));
        assert!(service_uses_home(env, "/home/me/.local/share/volery/"));
        assert!(!service_uses_home(env, "/tmp/scratch/nas"));
        assert!(!service_uses_home("", "/home/me/.local/share/volery"));
    }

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

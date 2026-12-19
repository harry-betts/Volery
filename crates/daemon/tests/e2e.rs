//! Whole-system test: real server, real `voleryd` processes running the mock
//! agent, and a simulated browser client using the same core crates as the
//! web app.
//!
//! Covers: `voleryd join` approval, device status slots, an encrypted chat
//! turn stored as compacted records, asking for and granting permission,
//! auto-approval by policy, Stop while an approval is open, queued messages,
//! a policy update, restarting `voleryd` while the agent keeps running in
//! `sessiond`, `sessiond` crashing mid-turn (sessions resume with their
//! settings), an RPC request, a multi-device task driven through
//! `voleryd fleet-mcp`, and removing a device (its sessions end).
//!
//! Runs on Linux, macOS and Windows. When a wait times out, the devices' logs
//! are printed with the failure.

use std::{
    collections::HashMap,
    process::Stdio,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::{
    process::{Child, Command},
    sync::mpsc::UnboundedReceiver,
};
use volery_core::{
    account::{self, NewAccount, create_account, next_roster},
    join::{self, JoinCode},
    session::{self, Received, Session, Unwrapper},
};
use volery_net::Connection;
use volery_protocol::{
    Id, Kind, Payload, Recipients,
    payload::{Decision, DevicePolicy, PermissionDefault, Scope, TaskDevice, TaskGrantBody, TaskSpec},
    roster::{Role, Roster, SignedRoster},
    wire::{Push, Request, Response},
};
use volery_server::state::{AppState, Config, Signup};

/// The `voleryd` under test; `VOLERY_E2E_BIN` overrides it (e.g. a copy, when
/// several checkouts share one cargo build directory).
fn voleryd_bin() -> String {
    std::env::var("VOLERY_E2E_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_voleryd").into())
}

/// Device logs, printed when a wait times out (the only way to see what a
/// device did on a CI machine).
static LOGS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

fn device_logs() -> String {
    let mut out = String::new();
    for home in LOGS.lock().unwrap().iter() {
        for f in ["install.log", "voleryd.log", "sessiond.log"] {
            let text = std::fs::read_to_string(home.join(f)).unwrap_or_default();
            let tail: Vec<&str> = text.lines().rev().take(40).collect();
            out.push_str(&format!("\n--- {} (last {} lines) ---\n", home.join(f).display(), tail.len()));
            out.extend(tail.into_iter().rev().map(|l| format!("{l}\n")));
        }
    }
    out
}

/// Ends a process: `kill` (`-9` when `force`), or `taskkill /F` on Windows.
fn kill_pid(pid: &str, force: bool) -> bool {
    let mut c = std::process::Command::new(if cfg!(windows) { "taskkill" } else { "kill" });
    if cfg!(windows) {
        c.args(["/F", "/PID", pid]);
    } else if force {
        c.args(["-9", pid]);
    } else {
        c.arg(pid);
    }
    c.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Whether process `pid` still exists.
fn alive(pid: &str) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    } else {
        std::process::Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }
}

/// How many of `parent`'s child processes have `needle` in their command line.
fn children_matching(parent: &str, needle: &str) -> usize {
    let out = if cfg!(windows) {
        let ps = format!("@(Get-CimInstance Win32_Process -Filter 'ParentProcessId={parent}' | Where-Object {{ $_.CommandLine -like '*{needle}*' }}).Count");
        std::process::Command::new("powershell").args(["-NoProfile", "-Command", &ps]).output().unwrap()
    } else {
        std::process::Command::new("pgrep").args(["-P", parent, "-f", needle]).output().unwrap()
    };
    let text = String::from_utf8_lossy(&out.stdout);
    if cfg!(windows) { text.trim().parse().unwrap_or(0) } else { text.lines().count() }
}

fn tmp(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("volery-e2e-{name}-{}", volery_core::id_hex(&volery_core::new_id().unwrap())));
    std::fs::create_dir_all(&p).unwrap();
    p
}

async fn start_server() -> String {
    start_server_with(None).await
}

/// A server; with `downloads`, it also serves that folder at `/download/` (the installer's source).
async fn start_server_with(downloads: Option<std::path::PathBuf>) -> String {
    let st = AppState::new(volery_server::db::Db::open(&tmp("db").join("v.db")).unwrap(), Config { allow_insecure_push: true, ..Config::new("e2e", Signup::First) }).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = match downloads {
        Some(d) => volery_server::app(st, None, Some(d)),
        None => volery_server::api(st),
    };
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// A simulated browser client.
struct Browser {
    acct: NewAccount,
    conn: Connection,
    rx: UnboundedReceiver<Push>,
    roster: Roster,
    signed: SignedRoster,
    sessions: HashMap<Id, Session>,
    /// Payloads received, in order, with their session (None = direct) and sender.
    log: Vec<(Option<Id>, Id, Payload)>,
}

impl Browser {
    async fn new(server: &str) -> Self {
        let acct = create_account("e2e browser").unwrap();
        let (conn, rx) = Connection::connect(server).await.unwrap();
        conn.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None })
            .await
            .unwrap();
        conn.authenticate(acct.keyring.account, &acct.identity).await.unwrap();
        let (roster, signed) = (acct.roster.clone(), acct.signed.clone());
        Self { acct, conn, rx, roster, signed, sessions: HashMap::new(), log: vec![] }
    }

    async fn publish(&mut self, edit: impl FnOnce(&mut Roster)) {
        let (r, s) = next_roster(self.acct.identity.id, &self.acct.identity.sig, &self.signed, &self.roster, edit).unwrap();
        self.conn.request(Request::PublishRoster { roster: s.clone() }).await.unwrap();
        self.roster = r;
        self.signed = s;
    }

    /// Enrols a new `voleryd` process (mock agent enabled) and approves it.
    async fn add_device(&mut self, server: &str, name: &str) -> (Id, Child, std::path::PathBuf) {
        let (token, code) = self.join_code(server).await;
        let home = tmp(name);
        LOGS.lock().unwrap().push(home.clone());
        let child = Command::new(voleryd_bin())
            .args(["join", &code.encode()])
            .env("VOLERY_HOME", &home)
            .env("VOLERY_MOCK_AGENT", "1")
            .env("RUST_LOG", "debug")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(home.join("voleryd.log")).unwrap())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        eprintln!("{name} home: {}", home.display());
        let endpoint = self.approve(&token, &code, name).await;
        (endpoint, child, home)
    }

    /// A one-time join code, as Devices → Add device makes.
    async fn join_code(&mut self, server: &str) -> (String, JoinCode) {
        let token = match self.conn.request(Request::CreateEnrolToken).await.unwrap() {
            Response::EnrolToken { token, .. } => token,
            r => panic!("{r:?}"),
        };
        let code = JoinCode::new(server, &token, self.fpr()).unwrap();
        (token, code)
    }

    /// Waits for the device using `token` to ask to join, checks its pairing
    /// proof and adds it to the account, like "Codes match, add device".
    async fn approve(&mut self, token: &str, code: &JoinCode, name: &str) -> Id {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            let left = deadline.checked_duration_since(Instant::now()).unwrap_or_default();
            let p = tokio::time::timeout(left, self.rx.recv()).await.unwrap_or_else(|_| panic!("no join request; device logs: {}", device_logs())).unwrap();
            if let Push::EnrolPending { token: t, endpoint, sig_pk, kem_pk, mac, info_ct } = p
                && t == token
            {
                join::verify_enrolment(code, &endpoint, &sig_pk, &kem_pk, &mac, &info_ct).expect("pairing MAC verifies");
                let e = account::entry_for(&self.acct.keyring, Role::Device, endpoint, sig_pk, kem_pk, name).unwrap();
                self.publish(|r| r.entries.push(e)).await;
                return endpoint;
            }
        }
    }


    /// An encrypted RPC to a device; returns its result or error.
    async fn rpc(&mut self, device: Id, method: &str, params: Value) -> Result<Value, String> {
        let id = volery_core::id_hex(&volery_core::new_id().unwrap());
        let req = session::seal_direct(
            self.acct.keyring.account,
            &self.acct.identity,
            Recipients { endpoints: vec![device], clients: false },
            Kind::Rpc,
            &session::endpoint_targets(&self.roster, &[device]).unwrap(),
            &Payload::RpcRequest { id: id.clone(), method: method.into(), params },
        )
        .unwrap();
        self.conn.request(Request::Send { env: req }).await.unwrap();
        let (_, _, reply) = self.until(20, |(s, f, p)| s.is_none() && *f == device && matches!(p, Payload::RpcReply { id: i, .. } if *i == id)).await;
        match reply {
            Payload::RpcReply { result: Some(r), error: None, .. } => Ok(r),
            Payload::RpcReply { error, .. } => Err(error.unwrap_or_default()),
            _ => unreachable!(),
        }
    }

    fn fpr(&self) -> [u8; 32] {
        self.acct.signed.digest()
    }

    async fn set_policy(&mut self, device: Id, policy: DevicePolicy) {
        let env = session::seal_slot(
            self.acct.keyring.account,
            &self.acct.identity,
            Recipients { endpoints: vec![device], clients: true },
            &format!("policy:{}", volery_core::id_hex(&device)),
            &session::targets(&self.roster, &[device]).unwrap(),
            &Payload::PolicyUpdate { policy },
        )
        .unwrap();
        self.conn.request(Request::Send { env }).await.unwrap();
    }

    fn ingest(&mut self, env: volery_protocol::Envelope) {
        let from = env.header.from;
        match env.header.session {
            None => {
                let unwrap = Unwrapper::Account(self.acct.keyring.all_akks().collect());
                if let Ok((_, p)) = session::open_direct(&env, &unwrap, &self.roster) {
                    self.log.push((None, from, p));
                }
            }
            Some(sid) => {
                let unwrap = Unwrapper::Account(self.acct.keyring.all_akks().collect());
                if let Some(s) = self.sessions.get_mut(&sid) {
                    match s.receive(&env, &unwrap, &self.roster) {
                        Ok(Received::New(p)) => self.log.push((Some(sid), from, p)),
                        Ok(Received::Duplicate) => {}
                        Err(e) => panic!("client rejected envelope in session: {e}"),
                    }
                } else if env.header.kind == Kind::Open {
                    let to_dev = env.header.to.endpoints.first().copied();
                    let (s, p) = Session::join(&env, &unwrap, &self.roster, Recipients { endpoints: to_dev.into_iter().collect(), clients: true }).unwrap();
                    self.sessions.insert(sid, s);
                    self.log.push((Some(sid), from, p));
                }
            }
        }
    }

    /// Pumps pushes until `pred` matches a newly logged payload; returns it.
    async fn until(&mut self, secs: u64, mut pred: impl FnMut(&(Option<Id>, Id, Payload)) -> bool) -> (Option<Id>, Id, Payload) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        let mut checked = self.log.len();
        loop {
            while checked < self.log.len() {
                if pred(&self.log[checked]) {
                    return self.log[checked].clone();
                }
                checked += 1;
            }
            let left = deadline.checked_duration_since(Instant::now()).unwrap_or_default();
            match tokio::time::timeout(left, self.rx.recv()).await {
                Ok(Some(Push::Deliver { env, .. })) => self.ingest(env),
                Ok(Some(Push::Roster { .. } | Push::Presence { .. } | Push::EnrolPending { .. })) => {}
                Ok(None) => panic!("connection closed"),
                Err(_) => panic!(
                    "timed out waiting; device logs: {}\nlast payloads: {:#?}",
                    device_logs(),
                    self.log[self.log.len().saturating_sub(12)..].iter().map(|(s, _, p)| format!("{} {}", s.map(|s| volery_core::id_hex(&s)[..6].to_owned()).unwrap_or_default(), format!("{p:?}").chars().take(110).collect::<String>())).collect::<Vec<_>>()
                ),
            }
        }
    }

    async fn open(&mut self, device: Id, agent: &str, prompt: &str, task: Option<TaskSpec>) -> Id {
        self.open_with(device, agent, prompt, task, None).await
    }

    async fn open_with(&mut self, device: Id, agent: &str, prompt: &str, task: Option<TaskSpec>, start: Option<volery_protocol::payload::StartChoices>) -> Id {
        self.open_payload(device, Payload::SessionOpen { agent: agent.into(), cwd: "".into(), title: None, prompt: prompt.into(), origin: None, task, workspace: None, start, read_only: None, schedule: None }).await
    }

    async fn open_payload(&mut self, device: Id, p: Payload) -> Id {
        let sid = volery_core::new_id().unwrap();
        let mut s = Session::create(self.acct.keyring.account, sid, Recipients::endpoint_and_clients(device)).unwrap();
        let env = s.seal_open(&self.acct.identity, &p, &session::targets(&self.roster, &[device]).unwrap()).unwrap();
        self.conn.request(Request::Send { env }).await.unwrap();
        self.sessions.insert(sid, s);
        sid
    }

    async fn say(&mut self, sid: Id, p: Payload) {
        let env = self.sessions.get_mut(&sid).unwrap().seal(&self.acct.identity, &p).unwrap();
        self.conn.request(Request::Send { env }).await.unwrap();
    }

    /// Like [`say`](Self::say), as a live event (how browsers send keystrokes).
    async fn say_live(&mut self, sid: Id, p: Payload) {
        let env = self.sessions.get_mut(&sid).unwrap().seal_live(&self.acct.identity, &p).unwrap();
        self.conn.request(Request::Send { env }).await.unwrap();
    }

    fn text_of(&self, sid: Id) -> String {
        let mut t = String::new();
        for (s, _, p) in &self.log {
            if *s == Some(sid)
            {
                // The durable records, not the live stream.
                match p {
                    Payload::AgentMessage { text, .. } => t.push_str(text),
                    Payload::ToolCall { output, .. } => t.push_str(output),
                    _ => {}
                }
            }
        }
        t
    }
}

fn is_turn_end(sid: Id) -> impl FnMut(&(Option<Id>, Id, Payload)) -> bool {
    move |(s, _, p)| *s == Some(sid) && matches!(p, Payload::TurnEnd { .. })
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_chat_permissions_policy_and_orchestration() {
    let server = start_server().await;
    let mut b = Browser::new(&server).await;

    // ---- enrol two devices ----------------------------------------------
    let (nas, nas_proc, nas_home) = b.add_device(&server, "nas").await;
    let _g1 = SessiondGuard(nas_home.clone());
    let (_, _, info) = b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { .. })).await;
    match info {
        Payload::DeviceInfo { agents, .. } => assert!(agents.iter().any(|a| a.id == "mock"), "mock agent offered: {agents:?}"),
        _ => unreachable!(),
    }

    // ---- this browser asks for notifications (end-to-end encrypted Web Push) ----
    let (push_url, pushes) = fake_push_service().await;
    let (ua_private, p256dh, auth) = volery_push::test_subscription_keys().unwrap();
    b.conn.request(Request::RegisterPush { endpoint: push_url.clone() }).await.unwrap();
    let sub = session::seal_slot(
        b.acct.keyring.account,
        &b.acct.identity,
        Recipients { endpoints: vec![nas], clients: false },
        "push",
        &session::endpoint_targets(&b.roster, &[nas]).unwrap(),
        &Payload::PushSubscription { endpoint: push_url.clone(), p256dh, auth: auth.clone() },
    )
    .unwrap();
    b.conn.request(Request::Send { env: sub }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    // ---- chat + permission prompt + approval ----------------------------
    let sid = b.open(nas, "mock", "please run the cleanup", None).await;
    let (_, _, req) = b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, summary, orchestrated, .. } = req else { unreachable!() };
    assert!(summary.contains("docker image prune"), "{summary}");
    assert!(!orchestrated);
    // The approval also arrived as a notification only this browser can read.
    let deadline = Instant::now() + Duration::from_secs(10);
    let (headers, body) = loop {
        if let Some(p) = pushes.lock().unwrap().first().cloned() {
            break p;
        }
        assert!(Instant::now() < deadline, "no push notification");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(headers.contains("authorization=vapid t=") && headers.contains("content-encoding=aes128gcm") && headers.contains("urgency=high"), "{headers}");
    use base64::Engine;
    let auth_raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&auth).unwrap();
    let note: Value = serde_json::from_slice(&volery_push::decrypt(&ua_private, &auth_raw, &body).unwrap()).unwrap();
    assert!(note["title"].as_str().unwrap().contains("needs your approval") && note["body"].as_str().unwrap().contains("docker image prune"), "{note}");
    assert!(!String::from_utf8_lossy(&body).contains("docker"), "the push service only sees ciphertext");

    b.say(sid, Payload::PermissionResponse { request_id: request_id.clone(), decision: Decision::Allow, scope: Scope::Once }).await;
    b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionResolved { request_id: r, decision: Decision::Allow, .. } if *r == request_id)).await;
    b.until(20, is_turn_end(sid)).await;
    assert!(b.text_of(sid).contains("318 GB"), "agent output: {}", b.text_of(sid));

    // ---- read-only tool is auto-approved by default policy (no approval noise) ----
    let before = b.log.len();
    b.say(sid, Payload::Prompt { text: "check the disk".into(), images: vec![] }).await;
    b.until(20, is_turn_end(sid)).await;
    assert!(
        !b.log[before..].iter().any(|(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionRequest { .. })),
        "policy-allowed reads must not create approval entries"
    );
    assert!(b.text_of(sid).contains("You said: \"check the disk\""));

    // ---- Stop while an approval is open: the question goes away -------------
    b.say(sid, Payload::Prompt { text: "run the cleanup again".into(), images: vec![] }).await;
    let (_, _, req) = b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, .. } = req else { unreachable!() };
    b.say(sid, Payload::Cancel).await;
    b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionResolved { request_id: r, decision: Decision::Deny, reason } if *r == request_id && reason.contains("no longer needed"))).await;
    b.until(20, is_turn_end(sid)).await;
    b.until(10, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::PendingApprovals { approvals } if approvals.is_empty())).await;

    // ---- a message sent while the agent works waits its turn; the chat stays busy ----
    b.say(sid, Payload::Prompt { text: "slow first".into(), images: vec![] }).await;
    b.say(sid, Payload::Prompt { text: "then second".into(), images: vec![] }).await;
    let (_, _, _) = b.until(30, is_turn_end(sid)).await;
    let first_end = b.log.len();
    b.until(30, is_turn_end(sid)).await;
    let h = volery_core::id_hex(&sid);
    assert!(
        !b.log[first_end..].iter().any(|(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::LiveSessions { sessions } if sessions.iter().any(|x| x.id == h && x.state == "idle"))),
        "the chat isn't shown idle while a queued message runs"
    );
    assert!(b.text_of(sid).contains("You said: \"then second\""));

    // ---- "allow for this session" covers that exact command only ----------
    b.say(sid, Payload::Prompt { text: "run it once more".into(), images: vec![] }).await;
    let (_, _, req) = b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, .. } = req else { unreachable!() };
    b.say(sid, Payload::PermissionResponse { request_id, decision: Decision::Allow, scope: Scope::Session }).await;
    b.until(20, is_turn_end(sid)).await;
    let before = b.log.len();
    b.say(sid, Payload::Prompt { text: "and run that again".into(), images: vec![] }).await;
    b.until(20, is_turn_end(sid)).await;
    assert!(
        !b.log[before..].iter().any(|(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionRequest { .. })),
        "the same command was approved for the session"
    );

    // ---- policy update: deny everything without asking ------------------
    let policy = DevicePolicy { auto_allow_kinds: vec![], default_permission: PermissionDefault::Deny, ..Default::default() };
    b.set_policy(nas, policy).await;
    b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { policy, .. } if policy.default_permission == PermissionDefault::Deny)).await;
    b.say(sid, Payload::Prompt { text: "run it again".into(), images: vec![] }).await;
    let (_, _, r) = b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionResolved { .. } )).await;
    assert!(matches!(&r, Payload::PermissionResolved { decision: Decision::Deny, .. }), "{r:?}");
    b.until(20, is_turn_end(sid)).await;

    // ---- a read-only chat: changes are denied even where the policy allows everything ----
    let anything = DevicePolicy { auto_allow_kinds: vec!["read".into(), "execute".into(), "edit".into()], default_permission: PermissionDefault::Allow, ..Default::default() };
    b.set_policy(nas, anything).await;
    b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { policy, .. } if policy.default_permission == PermissionDefault::Allow)).await;
    let ro = b
        .open_payload(nas, Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "clean up the disk".into(), origin: None, task: None, workspace: None, start: None, read_only: Some(true), schedule: None })
        .await;
    let (_, _, r) = b.until(30, |(s, _, p)| *s == Some(ro) && matches!(p, Payload::PermissionResolved { .. })).await;
    assert!(matches!(&r, Payload::PermissionResolved { decision: Decision::Deny, reason, .. } if reason.contains("read-only")), "{r:?}");
    b.until(20, is_turn_end(ro)).await;
    b.say(ro, Payload::SessionClose).await;

    // ---- a scheduled check runs read-only and records what it found -------
    let saved = b
        .rpc(nas, "schedule.save", json!({ "schedule": { "id": "", "name": "Daily check", "agent": "mock", "prompt": "Check the disks. Pretend a problem.", "at": "03:00", "only_problems": true, "enabled": true } }))
        .await
        .unwrap();
    let check_id = saved["schedule"]["id"].as_str().unwrap().to_owned();
    b.rpc(nas, "schedule.run", json!({ "id": check_id })).await.unwrap();
    // It opens a read-only chat (possibly before the reply to "run").
    let opened = |(_, f, p): &(Option<Id>, Id, Payload)| *f == nas && matches!(p, Payload::SessionOpen { schedule: Some(n), read_only: Some(true), .. } if n == "Daily check");
    if !b.log.iter().any(opened) {
        b.until(30, opened).await;
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let result = loop {
        let list = b.rpc(nas, "schedule.list", Value::Null).await.unwrap();
        let s = list["schedules"].as_array().unwrap().iter().find(|s| s["id"] == check_id.as_str()).cloned().unwrap();
        if s["last_result"].is_string() {
            break s;
        }
        assert!(Instant::now() < deadline, "the check never finished: {s}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    assert_eq!(result["last_result"], "problem", "{result}");
    assert!(result["last_summary"].as_str().unwrap().contains("91% full"), "{result}");
    // The device's health names it (that report may have come in while we were asking).
    let reports_it = |(s, f, p): &(Option<Id>, Id, Payload)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { health: Some(h), .. } if h.checks.iter().any(|c| c.name == "Daily check"));
    if !b.log.iter().any(reports_it) {
        b.until(30, reports_it).await;
    }
    b.rpc(nas, "schedule.remove", json!({ "id": check_id })).await.unwrap();

    // ---- a check whose agent is gone is recorded as not run, not left looking fine ----
    let saved = b
        .rpc(nas, "schedule.save", json!({ "schedule": { "id": "", "name": "Orphan", "agent": "not-installed", "prompt": "Check.", "at": "03:00" } }))
        .await
        .unwrap();
    let orphan = saved["schedule"]["id"].as_str().unwrap().to_owned();
    assert!(b.rpc(nas, "schedule.run", json!({ "id": orphan })).await.is_err());
    let list = b.rpc(nas, "schedule.list", Value::Null).await.unwrap();
    let s = list["schedules"].as_array().unwrap().iter().find(|s| s["id"] == orphan.as_str()).cloned().unwrap();
    assert_eq!(s["last_result"], "failed", "{s}");
    assert_eq!(s["history"].as_array().map(Vec::len), Some(1), "{s}");
    b.rpc(nas, "schedule.remove", json!({ "id": orphan })).await.unwrap();

    // ---- read-only wins over a chosen mode, at the start and afterwards ----
    let start = volery_protocol::payload::StartChoices { mode: Some("default".into()), config: vec![] };
    let ro = b
        .open_payload(nas, Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hello read-only".into(), origin: None, task: None, workspace: None, start: Some(start), read_only: Some(true), schedule: None })
        .await;
    b.until(20, is_turn_end(ro)).await;
    let mode_of = |b: &Browser| b.log.iter().rev().find_map(|(s, _, p)| match p { Payload::SessionControls { modes: Some(m), .. } if *s == Some(ro) => m["currentModeId"].as_str().map(str::to_owned), _ => None });
    assert_eq!(mode_of(&b).as_deref(), Some("plan"));
    b.say(ro, Payload::SetMode { mode_id: "default".into() }).await;
    let before = b.log.len();
    b.say(ro, Payload::Prompt { text: "and now".into(), images: vec![] }).await;
    b.until(20, is_turn_end(ro)).await;
    assert_eq!(mode_of(&b).as_deref(), Some("plan"));
    assert!(!b.log[before..].iter().any(|(s, _, p)| *s == Some(ro) && matches!(p, Payload::SessionControls { modes: Some(m), .. } if m["currentModeId"] == "default")));
    b.say(ro, Payload::SessionClose).await;
    b.until(20, |(s, _, p)| *s == Some(ro) && matches!(p, Payload::SessionEnd { .. })).await;

    // ---- restart voleryd: the agent keeps running in sessiond -------------
    b.set_policy(nas, DevicePolicy::default()).await;
    b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { policy, .. } if policy.default_permission != PermissionDefault::Deny)).await;
    drop(nas_proc);
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.say(sid, Payload::Prompt { text: "are you still there".into(), images: vec![] }).await;
    let _nas_proc = run_device(&nas_home);
    b.until(30, is_turn_end(sid)).await;
    assert!(b.text_of(sid).contains("You said: \"are you still there\""), "same agent session continued: {}", b.text_of(sid));
    assert!(
        !b.log.iter().any(|(s, _, p)| *s == Some(sid) && matches!(p, Payload::SessionEnd { .. })),
        "the session survived the daemon restart"
    );

    // ---- a second chat shares the same agent process ----------------------
    let sid2 = b.open(nas, "mock", "hello from a second chat", None).await;
    b.until(20, is_turn_end(sid2)).await;
    assert!(b.text_of(sid2).contains("hello from a second chat"), "{}", b.text_of(sid2));
    let pid = std::fs::read_to_string(nas_home.join("sessiond.pid")).unwrap();
    assert_eq!(children_matching(pid.trim(), "mock-agent"), 1, "both chats use one agent process");

    // ---- agent controls: modes, model, slash commands, images -------------
    // Sent when the session started (already in the log by now).
    let ctl = b.log.iter().rev().find(|(s, _, p)| *s == Some(sid2) && matches!(p, Payload::SessionControls { commands: Some(_), .. })).map(|x| x.2.clone()).expect("controls record");
    match ctl {
        Payload::SessionControls { modes: Some(m), config_options: Some(o), commands: Some(c) } => {
            assert_eq!(m["currentModeId"], "default");
            assert_eq!(o[0]["id"], "model");
            assert!(c.to_string().contains("review"));
        }
        p => panic!("{p:?}"),
    }
    b.say(sid2, Payload::SetMode { mode_id: "plan".into() }).await;
    b.say(sid2, Payload::SetConfigOption { config_id: "model".into(), value: serde_json::json!("mock-large") }).await;
    b.until(10, |(s, _, p)| *s == Some(sid2) && matches!(p, Payload::SessionControls { config_options: Some(o), modes: Some(m), .. } if o[0]["currentValue"] == "mock-large" && m["currentModeId"] == "plan")).await;
    let png = volery_protocol::payload::Attachment { mime_type: "image/png".into(), data: "iVBORw0KGgo=".into(), name: Some("x.png".into()) };
    b.say(sid2, Payload::Prompt { text: "what is in this picture".into(), images: vec![png] }).await;
    b.until(20, is_turn_end(sid2)).await;
    let t = b.text_of(sid2);
    assert!(t.contains("[1 image(s) attached]") && t.contains("[mode: plan, model: mock-large]"), "{t}");

    // ---- sessiond crashes mid-turn: the turn ends as interrupted, the chat
    // resumes with the settings chosen in it, and nothing sent meanwhile is lost ----
    b.say(sid2, Payload::Prompt { text: "slow job".into(), images: vec![] }).await;
    b.until(20, |(s, _, p)| *s == Some(sid2) && matches!(p, Payload::AgentUpdate { .. })).await;
    let pid = std::fs::read_to_string(nas_home.join("sessiond.pid")).unwrap();
    let pid = pid.trim();
    assert!(kill_pid(pid, true), "couldn't kill sessiond (pid {pid}, alive: {})", alive(pid));
    b.until(30, |(s, _, p)| *s == Some(sid2) && matches!(p, Payload::TurnEnd { stop_reason } if stop_reason == "cancelled")).await;
    let before = b.log.len();
    b.say(sid2, Payload::Prompt { text: "are you back".into(), images: vec![] }).await;
    b.until(30, is_turn_end(sid2)).await;
    let reply: String = b.log[before..].iter().filter_map(|(s, _, p)| match p { Payload::AgentMessage { text, .. } if *s == Some(sid2) => Some(text.clone()), _ => None }).collect();
    assert!(reply.contains("are you back") && reply.contains("[mode: plan, model: mock-large]"), "resumed with its settings: {reply}");

    // ---- after an update, sessiond moves to the new version by itself: not while
    // an agent is mid-reply, and straight after. Open chats carry on. ----
    b.say(sid2, Payload::Prompt { text: "run the cleanup".into(), images: vec![] }).await;
    let (_, _, req) = b.until(20, |(s, _, p)| *s == Some(sid2) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, .. } = req else { unreachable!() };
    let sessiond_pid = || std::fs::read_to_string(nas_home.join("sessiond.pid")).unwrap_or_default();
    let old = sessiond_pid();
    std::fs::write(nas_home.join("sessiond.version"), "0.0.0").unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(sessiond_pid(), old, "no restart while the agent is in the middle of a reply");
    b.say(sid2, Payload::PermissionResponse { request_id, decision: Decision::Allow, scope: Scope::Once }).await;
    b.until(30, is_turn_end(sid2)).await;
    let deadline = Instant::now() + Duration::from_secs(40);
    while sessiond_pid() == old || sessiond_pid().is_empty() {
        assert!(Instant::now() < deadline, "sessiond wasn't restarted once the chats were idle; {}", device_logs());
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let before = b.log.len();
    b.say(sid2, Payload::Prompt { text: "still with me".into(), images: vec![] }).await;
    b.until(30, is_turn_end(sid2)).await;
    let reply: String = b.log[before..].iter().filter_map(|(s, _, p)| match p { Payload::AgentMessage { text, .. } if *s == Some(sid2) => Some(text.clone()), _ => None }).collect();
    assert!(reply.contains("still with me") && reply.contains("[mode: plan, model: mock-large]"), "the chat carried on after the update: {reply}");

    // ---- a new chat in its own workspace: what's sent while the worktree is
    // still being checked out (a first message with images, Stop) isn't lost ----
    {
        let repo = tmp("repo");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&repo).output().unwrap().status.success(), "git {args:?}");
        git(&["init", "-q"]);
        std::fs::write(repo.join("README"), "hi\n").unwrap();
        git(&["add", "README"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-qm", "init"]);
        let repo_s = repo.canonicalize().unwrap().display().to_string();
        b.set_policy(nas, DevicePolicy { allowed_cwds: vec![repo_s.clone()], ..Default::default() }).await;
        b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { policy, .. } if policy.allowed_cwds.len() == 1)).await;
        let open = |branch: &str| Payload::SessionOpen {
            agent: "mock".into(),
            cwd: repo_s.clone(),
            title: None,
            prompt: String::new(),
            origin: None,
            task: None,
            workspace: Some(volery_protocol::payload::WorkspaceRequest { id: String::new(), branch: branch.into(), base: None }),
            start: None,
            read_only: None,
            schedule: None,
        };
        let wsid = b.open_payload(nas, open("e2e-images")).await;
        let png = volery_protocol::payload::Attachment { mime_type: "image/png".into(), data: "iVBORw0KGgo=".into(), name: Some("x.png".into()) };
        b.say(wsid, Payload::Prompt { text: "look at this".into(), images: vec![png] }).await;
        b.until(30, is_turn_end(wsid)).await;
        let t = b.text_of(wsid);
        assert!(t.contains("look at this") && t.contains("[1 image(s) attached]"), "{t}");

        // Stop before the first turn ran: the turn ends (the chat isn't left working).
        let csid = b.open_payload(nas, open("e2e-stop")).await;
        b.say(csid, Payload::Prompt { text: "slow job".into(), images: vec![] }).await;
        b.say(csid, Payload::Cancel).await;
        b.until(30, |(s, _, p)| *s == Some(csid) && matches!(p, Payload::TurnEnd { stop_reason } if stop_reason == "cancelled")).await;
        for id in [wsid, csid] {
            b.say(id, Payload::SessionClose).await;
            b.until(15, |(s, _, p)| *s == Some(id) && matches!(p, Payload::SessionEnd { .. })).await;
        }
        b.set_policy(nas, DevicePolicy::default()).await;
        b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { policy, .. } if policy.allowed_cwds.is_empty())).await;
    }

    // ---- an interactive terminal on the device --------------------------------
    {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        let tid = b.open(nas, "terminal", "", None).await;
        b.say(tid, Payload::TerminalResize { cols: 120, rows: 40, attach: false }).await;
        // Same text in sh and PowerShell; Enter is \r in a Windows console.
        let enter = if cfg!(windows) { "\r" } else { "\n" };
        b.say_live(tid, Payload::TerminalInput { data: b64.encode(format!("echo volery-$((40+2)){enter}")) }).await;
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut seen = String::new();
        while !seen.contains("volery-42") {
            assert!(Instant::now() < deadline, "terminal output: {seen:?}");
            let (_, _, p) = b.until(15, |(s, _, p)| *s == Some(tid) && matches!(p, Payload::AgentUpdate { .. })).await;
            if let Payload::AgentUpdate { updates } = p {
                for u in updates {
                    if let Some(d) = u["data"].as_str() {
                        seen.push_str(&String::from_utf8_lossy(&b64.decode(d).unwrap()));
                    }
                }
            }
        }
        // A browser that opens the terminal again gets the screen as it is, not a blank one.
        b.say(tid, Payload::TerminalResize { cols: 120, rows: 40, attach: true }).await;
        let mut replay = String::new();
        let deadline = Instant::now() + Duration::from_secs(15);
        while replay.is_empty() {
            assert!(Instant::now() < deadline, "no replay when attaching");
            let (_, _, p) = b.until(15, |(s, _, p)| *s == Some(tid) && matches!(p, Payload::AgentUpdate { .. })).await;
            if let Payload::AgentUpdate { updates } = p {
                for u in updates {
                    if u["sessionUpdate"] == "terminal_replay" {
                        replay = String::from_utf8_lossy(&b64.decode(u["data"].as_str().unwrap()).unwrap()).into_owned();
                    }
                }
            }
        }
        assert!(replay.contains("volery-42"), "{replay:?}");
        b.say(tid, Payload::SessionClose).await;
        b.until(15, |(s, _, p)| *s == Some(tid) && matches!(p, Payload::SessionEnd { .. })).await;
    }

    // ---- signing an agent in from the web app (mock provider) ---------------
    {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        let mock_signed_in = |p: &Payload| matches!(p, Payload::DeviceInfo { agents, .. } if agents.iter().any(|a| a.id == "mock" && a.can_sign_in && a.signed_in == Some(true)));
        let tid = b.open(nas, "terminal", "login:mock", None).await;
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut seen = String::new();
        while !seen.contains("Paste the code") {
            assert!(Instant::now() < deadline, "sign-in output: {seen:?}");
            if let (_, _, Payload::AgentUpdate { updates }) = b.until(15, |(s, _, p)| *s == Some(tid) && matches!(p, Payload::AgentUpdate { .. })).await {
                for u in updates {
                    if let Some(d) = u["data"].as_str() {
                        seen.push_str(&String::from_utf8_lossy(&b64.decode(d).unwrap()));
                    }
                }
            }
        }
        assert!(seen.contains("https://example.invalid/mock/login"), "{seen}");
        b.say(tid, Payload::TerminalInput { data: b64.encode("CODE-123\r") }).await;
        b.until(15, |(s, _, p)| *s == Some(tid) && matches!(p, Payload::SessionEnd { .. })).await;
        b.until(30, |(s, f, p)| s.is_none() && *f == nas && mock_signed_in(p)).await;
    }

    // ---- choosing the model and mode before the first message ------------------
    b.rpc(nas, "agents.probe", serde_json::json!({ "agent": "mock" })).await.expect("probe starts");
    // Models and modes are learned from any session of the agent (earlier chats
    // here already taught the device), or from the probe.
    let knows = |p: &Payload| matches!(p, Payload::DeviceInfo { agents, .. } if agents.iter().any(|a| a.id == "mock" && a.models.iter().any(|m| m.id == "mock-large") && a.modes.iter().any(|m| m.id == "plan") && a.model_option.as_deref() == Some("model") && a.default_model.as_deref() == Some("mock-small") && a.options.iter().any(|o| o.id == "effort" && o.default.as_deref() == Some("medium"))));
    let latest_known = b.log.iter().rev().find(|(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { .. })).is_some_and(|(_, _, p)| knows(p));
    if !latest_known {
        b.until(30, |(s, f, p)| s.is_none() && *f == nas && knows(p)).await;
    }
    let start = volery_protocol::payload::StartChoices { mode: Some("plan".into()), config: vec![("model".into(), serde_json::json!("mock-large")), ("effort".into(), serde_json::json!("high"))] };
    let sid3 = b.open_with(nas, "mock", "first message", None, Some(start)).await;
    b.until(20, is_turn_end(sid3)).await;
    assert!(b.text_of(sid3).contains("[mode: plan, model: mock-large] [effort: high]"), "{}", b.text_of(sid3));
    // Changing the mode keeps the picked model, though the agent puts its own
    // default back on a mode change (as Claude Code does), and the next message
    // runs with both.
    b.say(sid3, Payload::SetMode { mode_id: "default".into() }).await;
    let before = b.log.len();
    b.say(sid3, Payload::Prompt { text: "after the mode change".into(), images: vec![] }).await;
    b.until(20, is_turn_end(sid3)).await;
    let reply: String = b.log[before..].iter().filter_map(|(s, _, p)| match p { Payload::AgentMessage { text, .. } if *s == Some(sid3) => Some(text.clone()), _ => None }).collect();
    assert!(reply.contains("[mode: default, model: mock-large]"), "{reply}");

    // ---- paging the stored history --------------------------------------
    match b.conn.request(Request::GetRecords { session: sid, before: None, limit: 500 }).await.unwrap() {
        Response::Records { records, count, .. } => {
            assert_eq!(records.len() as u64, count);
            assert!(records.windows(2).all(|w| w[1].0 == w[0].0 + 1), "contiguous indexes");
            assert!(records.iter().all(|(_, e)| e.header.kind != Kind::Live), "live updates aren't stored");
        }
        r => panic!("{r:?}"),
    }

    // ---- RPC: ask the device which agents it has -------------------------
    let req = session::seal_direct(
        b.acct.keyring.account,
        &b.acct.identity,
        Recipients { endpoints: vec![nas], clients: false },
        Kind::Rpc,
        &session::endpoint_targets(&b.roster, &[nas]).unwrap(),
        &Payload::RpcRequest { id: "r1".into(), method: "agents.list".into(), params: Value::Null },
    )
    .unwrap();
    b.conn.request(Request::Send { env: req }).await.unwrap();
    let (_, _, reply) = b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::RpcReply { .. })).await;
    match reply {
        Payload::RpcReply { id, result: Some(r), error: None } => {
            assert_eq!(id, "r1");
            assert!(r.to_string().contains("mock"), "{r}");
        }
        p => panic!("{p:?}"),
    }

    // ---- orchestration: homelab coordinates the NAS ---------------------
    let (homelab, _hl_proc, hl_home) = b.add_device(&server, "homelab").await;
    let _g2 = SessiondGuard(hl_home.clone());
    b.until(20, |(s, f, p)| s.is_none() && *f == homelab && matches!(p, Payload::DeviceInfo { .. })).await;
    // Restore a policy that asks, so the orchestrated child needs our approval.
    b.set_policy(nas, DevicePolicy::default()).await;
    b.publish(|r| r.entries.iter_mut().find(|e| e.id == homelab).unwrap().orchestrator_host = true).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let grant = volery_core::grant::sign(
        &b.acct.identity,
        &TaskGrantBody { task_id: "t1".into(), host: volery_core::id_hex(&homelab), devices: vec![volery_core::id_hex(&nas)], expires_at: volery_core::now_ms() / 1000 + 600, read_only: None },
    )
    .unwrap();
    let task = TaskSpec {
        task_id: "t1".into(),
        devices: vec![TaskDevice { id: volery_core::id_hex(&nas), name: "NAS".into(), notes: "pool at /mnt/tank".into(), agents: vec!["mock".into()] }],
        max_sessions: 3,
        max_minutes: 10,
        grant: Some(grant),
        read_only: None,
        agent: Some("mock".into()),
        start: Some(volery_protocol::payload::StartChoices { mode: None, config: vec![("model".into(), serde_json::json!("mock-large"))] }),
    };
    // The mock orchestrator really uses the fleet tools: it starts the task on the NAS.
    let osid = b.open(homelab, "mock", "run the docker cleanup", Some(task)).await;
    let (child, _, open) = b.until(30, |(s, f, p)| *f == homelab && *s != Some(osid) && matches!(p, Payload::SessionOpen { .. })).await;
    // The settings picked for the task reach its chats.
    assert!(matches!(&open, Payload::SessionOpen { start: Some(s), .. } if s.config.iter().any(|(k, v)| k == "model" && v == "mock-large")), "child chat inherits the task's settings: {open:?}");
    let child = child.unwrap();
    match open {
        Payload::SessionOpen { origin: Some(o), .. } => assert!(o.grant.is_some(), "child carries the signed grant"),
        p => panic!("{p:?}"),
    }
    // Its risky step needs *our* approval.
    let (_, _, req) = b.until(30, |(s, _, p)| *s == Some(child) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, orchestrated, .. } = req else { unreachable!() };
    assert!(orchestrated);
    b.say(child, Payload::PermissionResponse { request_id, decision: Decision::Allow, scope: Scope::Once }).await;
    b.until(60, is_turn_end(osid)).await;
    assert!(b.text_of(osid).contains("318 GB"), "orchestrator reported the result: {}", b.text_of(osid));

    // An everyday command in a task's chat doesn't wait for anyone.
    for done in [osid, child] {
        b.say(done, Payload::SessionClose).await;
        b.until(30, |(s, _, p)| *s == Some(done) && matches!(p, Payload::SessionEnd { .. })).await;
    }
    let grant = volery_core::grant::sign(
        &b.acct.identity,
        &TaskGrantBody { task_id: "t5".into(), host: volery_core::id_hex(&homelab), devices: vec![volery_core::id_hex(&nas)], expires_at: volery_core::now_ms() / 1000 + 600, read_only: None },
    )
    .unwrap();
    let task = TaskSpec {
        task_id: "t5".into(),
        devices: vec![TaskDevice { id: volery_core::id_hex(&nas), name: "NAS".into(), notes: String::new(), agents: vec!["mock".into()] }],
        max_sessions: 2,
        max_minutes: 10,
        grant: Some(grant),
        read_only: None,
        agent: None,
        start: None,
    };
    let osid5 = b.open(homelab, "mock", "check the uptime", Some(task)).await;
    let (quiet, _, _) = b.until(30, |(s, f, p)| *f == homelab && *s != Some(osid5) && matches!(p, Payload::SessionOpen { origin: Some(o), .. } if o.task_id == "t5")).await;
    let quiet = quiet.unwrap();
    // No approval from us: it finishes by itself.
    b.until(60, is_turn_end(osid5)).await;
    assert!(b.text_of(quiet).contains("up for 41 days"), "the device's chat ran the command: {}", b.text_of(quiet));
    assert!(!b.log.iter().any(|(s, _, p)| *s == Some(quiet) && matches!(p, Payload::PermissionRequest { .. })), "nothing asked");
    for done in [osid5, quiet] {
        b.say(done, Payload::SessionClose).await;
        b.until(30, |(s, _, p)| *s == Some(done) && matches!(p, Payload::SessionEnd { .. })).await;
    }

    // ---- the built-in orchestrator, with "your own key" (a fake provider) ----
    let (api, seen) = fake_anthropic().await;
    let cfg = b
        .rpc(homelab, "orchestrator.set", serde_json::json!({"provider": "anthropic", "model": "claude-opus-5-5", "apiKey": "test-key", "baseUrl": api, "effort": "high"}))
        .await
        .expect("admin browser can configure the orchestrator");
    assert_eq!((cfg["configured"].clone(), cfg["hasKey"].clone()), (Value::Bool(true), Value::Bool(true)));
    assert!(!cfg.to_string().contains("test-key"), "the key never comes back: {cfg}");
    b.until(20, |(s, f, p)| s.is_none() && *f == homelab && matches!(p, Payload::DeviceInfo { agents, .. } if agents.iter().any(|a| a.id == "volery-orchestrator"))).await;
    let grant = volery_core::grant::sign(
        &b.acct.identity,
        &TaskGrantBody { task_id: "t3".into(), host: volery_core::id_hex(&homelab), devices: vec![volery_core::id_hex(&nas)], expires_at: volery_core::now_ms() / 1000 + 600, read_only: None },
    )
    .unwrap();
    let task = TaskSpec {
        task_id: "t3".into(),
        devices: vec![TaskDevice { id: volery_core::id_hex(&nas), name: "NAS".into(), notes: String::new(), agents: vec!["mock".into()] }],
        max_sessions: 2,
        max_minutes: 10,
        grant: Some(grant),
        read_only: None,
        agent: None,
        start: None,
    };
    let osid2 = b.open(homelab, "volery-orchestrator", "check the disks on my NAS", Some(task)).await;
    b.until(60, is_turn_end(osid2)).await;
    let report = b.text_of(osid2);
    assert!(report.contains("NAS checked") && report.contains("\"status\": \"finished\""), "orchestrator report: {report}");
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls.len(), 4, "list, start, wait, report: {calls:#?}");
    assert!(calls.iter().all(|c| c.contains("key=test-key") && c.contains("version=2026-10-21") && c.contains("beta=server-side-fallback-2026-07-01")), "{calls:#?}");

    // The orchestrating device can be one of the task's devices: it gets a chat
    // of its own like the others, and reports back to the orchestrator.
    // (The earlier tasks end first: the device only runs a few chats at once.)
    for done in [osid2] {
        b.say(done, Payload::SessionClose).await;
        b.until(30, |(s, _, p)| *s == Some(done) && matches!(p, Payload::SessionEnd { .. })).await;
    }
    let hl = volery_core::id_hex(&homelab);
    let grant = volery_core::grant::sign(
        &b.acct.identity,
        &TaskGrantBody { task_id: "t4".into(), host: hl.clone(), devices: vec![hl.clone()], expires_at: volery_core::now_ms() / 1000 + 600, read_only: None },
    )
    .unwrap();
    let task = TaskSpec {
        task_id: "t4".into(),
        devices: vec![TaskDevice { id: hl, name: "homelab".into(), notes: String::new(), agents: vec!["mock".into()] }],
        max_sessions: 2,
        max_minutes: 10,
        grant: Some(grant),
        read_only: None,
        agent: None,
        start: None,
    };
    let osid3 = b.open(homelab, "mock", "run the docker cleanup", Some(task)).await;
    let (own, _, _) = b.until(30, |(s, f, p)| *f == homelab && *s != Some(osid3) && matches!(p, Payload::SessionOpen { origin: Some(o), .. } if o.task_id == "t4")).await;
    let own = own.unwrap();
    let (_, _, req) = b.until(30, |(s, _, p)| *s == Some(own) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, orchestrated, .. } = req else { unreachable!() };
    assert!(orchestrated, "it follows the rules for the orchestrator's chats");
    b.say(own, Payload::PermissionResponse { request_id, decision: Decision::Allow, scope: Scope::Once }).await;
    b.until(60, is_turn_end(osid3)).await;
    let report = b.text_of(osid3);
    assert!(report.contains("1 device session(s) finished") && report.contains("318 GB"), "orchestrator report: {report}");

    // A terminal opens even with the device at its chat limit: it's how a person fixes a busy machine.
    if !cfg!(windows) {
        b.set_policy(homelab, DevicePolicy { max_sessions: 1, ..Default::default() }).await;
        b.until(20, |(s, f, p)| s.is_none() && *f == homelab && matches!(p, Payload::DeviceInfo { policy, .. } if policy.max_sessions == 1)).await;
        let chat = b.open(homelab, "mock", "hello", None).await;
        let (_, _, e) = b.until(20, |(s, _, p)| *s == Some(chat) && matches!(p, Payload::Error { .. })).await;
        assert!(matches!(e, Payload::Error { message } if message.contains("at most 1")), "the device is at its limit");
        let term = b.open(homelab, "terminal", "", None).await;
        let (_, _, first) = b.until(20, |(s, f, p)| *s == Some(term) && *f == homelab && matches!(p, Payload::AgentUpdate { .. } | Payload::TerminalSnapshot { .. } | Payload::Error { .. })).await;
        assert!(!matches!(first, Payload::Error { .. }), "the terminal wasn't refused: {first:?}");
        b.say(term, Payload::SessionClose).await;
        b.set_policy(homelab, DevicePolicy::default()).await;
        b.until(20, |(s, f, p)| s.is_none() && *f == homelab && matches!(p, Payload::DeviceInfo { policy, .. } if policy.max_sessions == DevicePolicy::default().max_sessions)).await;
    }

    // A task without a grant is refused by the host.
    let bad = TaskSpec { task_id: "t2".into(), devices: vec![], max_sessions: 1, max_minutes: 1, grant: None, read_only: None, agent: None, start: None };
    let bsid = b.open(homelab, "mock", "x", Some(bad)).await;
    let (_, _, e) = b.until(20, |(s, _, p)| *s == Some(bsid) && matches!(p, Payload::Error { .. })).await;
    assert!(matches!(e, Payload::Error { message } if message.contains("grant")));

    // ---- removing a device ends its sessions: nothing runs unsupervised ------
    let hl_sessiond = std::fs::read_to_string(hl_home.join("sessiond.pid")).unwrap();
    b.publish(|r| r.entries.iter_mut().find(|e| e.id == homelab).unwrap().revoked = true).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while hl_home.join("identity.cbor").exists() || alive(hl_sessiond.trim()) {
        assert!(Instant::now() < deadline, "the removed device stopped its sessions and forgot its keys");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(!hl_home.join("sessiond.json").exists(), "nothing is resumed later");
}

/// A stand-in push service: records each notification's headers and body.
async fn fake_push_service() -> (String, std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>) {
    use axum::{body::Bytes, http::HeaderMap, routing::post};
    let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = got.clone();
    let app = axum::Router::new().route(
        "/push/sub1",
        post(move |headers: HeaderMap, body: Bytes| {
            let log = log.clone();
            async move {
                let h = ["authorization", "content-encoding", "ttl", "urgency"].iter().map(|k| format!("{k}={}", headers.get(*k).and_then(|v| v.to_str().ok()).unwrap_or(""))).collect::<Vec<_>>().join(" ");
                log.lock().unwrap().push((h, body.to_vec()));
                axum::http::StatusCode::CREATED
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/push/sub1"), got)
}

/// A stand-in for the Anthropic Messages API that scripts an orchestration:
/// list devices → start a session on the first → wait for it → report.
/// Records each request's auth headers. Nothing leaves this machine.
async fn fake_anthropic() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::{body::Bytes, http::HeaderMap, routing::post};
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    let app = axum::Router::new().route(
        "/v1/messages",
        post(move |headers: HeaderMap, body: Bytes| {
            let log = log.clone();
            async move {
                let h = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
                log.lock().unwrap().push(format!("key={} version={} beta={}", h("x-api-key"), h("anthropic-version"), h("anthropic-beta")));
                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let msgs = req["messages"].as_array().cloned().unwrap_or_default();
                let last_result = msgs.last().and_then(|m| m["content"].as_array()).and_then(|c| c.iter().find(|b| b["type"] == "tool_result")).and_then(|b| b["content"].as_str()).unwrap_or("").to_owned();
                let step = msgs.iter().filter(|m| m["role"] == "assistant").count();
                let tool = |name: &str, input: Value| serde_json::json!({"content": [{"type": "text", "text": "On it."}, {"type": "tool_use", "id": format!("toolu_{step}"), "name": name, "input": input}], "stop_reason": "tool_use", "usage": {"input_tokens": 100, "output_tokens": 20}});
                let resp = match step {
                    0 => tool("fleet_list_devices", serde_json::json!({})),
                    1 => {
                        let id = last_result.split("(id ").nth(1).and_then(|r| r.split(')').next()).unwrap_or("").to_owned();
                        tool("fleet_start_session", serde_json::json!({"device": id, "prompt": "check the disk", "agent": "mock"}))
                    }
                    2 => {
                        let sid = last_result.split_whitespace().nth(2).unwrap_or("").to_owned();
                        tool("fleet_wait", serde_json::json!({"sessions": [sid], "timeout_secs": 60}))
                    }
                    _ => serde_json::json!({"content": [{"type": "text", "text": format!("NAS checked: {}", last_result.chars().take(300).collect::<String>())}], "stop_reason": "end_turn", "usage": {"input_tokens": 100, "output_tokens": 20}}),
                };
                ([("content-type", "application/json")], resp.to_string())
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

/// Starts `voleryd run` for an already-joined device.
fn run_device(home: &std::path::Path) -> Child {
    Command::new(voleryd_bin())
        .arg("run")
        .env("VOLERY_HOME", home)
        .env("VOLERY_MOCK_AGENT", "1")
        .env("RUST_LOG", "debug")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::OpenOptions::new().append(true).open(home.join("voleryd.log")).unwrap())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// sessiond outlives voleryd by design; tests stop it themselves, even on failure.
struct SessiondGuard(std::path::PathBuf);

impl Drop for SessiondGuard {
    fn drop(&mut self) {
        if let Ok(pid) = std::fs::read_to_string(self.0.join("sessiond.pid")) {
            kill_pid(pid.trim(), false);
        }
    }
}

/// The real install command, as Devices → Add device shows it: `install.sh`
/// (Linux, macOS) or `install.ps1` (Windows) downloads voleryd from the
/// server, checks it, asks to join, and (Windows) registers the logon task and
/// starts voleryd. The device is approved like a browser does, then comes online.
#[tokio::test]
async fn the_install_command_adds_a_device() {
    use sha2::Digest;
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // The server's downloads: this build of voleryd, named as the installer asks.
    let downloads = tmp("downloads");
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        o => o,
    };
    let name = format!("voleryd-{os}-{}{}", std::env::consts::ARCH, std::env::consts::EXE_SUFFIX);
    let bin = std::fs::read(voleryd_bin()).unwrap();
    std::fs::write(downloads.join(&name), &bin).unwrap();
    std::fs::write(downloads.join("SHA256SUMS"), format!("{}  {name}\n", hex::encode(sha2::Sha256::digest(&bin)))).unwrap();
    let server = start_server_with(Some(downloads)).await;
    let mut b = Browser::new(&server).await;
    let (token, code) = b.join_code(&server).await;
    let home = tmp("installed");
    let prefix = home.join("bin");
    LOGS.lock().unwrap().push(home.clone());

    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(repo.join("deploy/install.ps1")).args(["-Server", &server, "-Code", &code.encode()]);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg(repo.join("deploy/install.sh")).arg(code.encode()).env("VOLERY_SERVER", &server).env("VOLERY_NO_SERVICE", "1");
        c
    };
    let log = std::fs::File::create(home.join("install.log")).unwrap();
    let install = cmd
        // Never this machine's own Volery: the installer upgrades any service it finds under these.
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("VOLERY_HOME", &home)
        .env("VOLERY_PREFIX", &prefix)
        .env("VOLERY_MOCK_AGENT", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let device = b.approve(&token, &code, "installed").await;
    let out = tokio::time::timeout(Duration::from_secs(120), install.wait_with_output()).await.expect("the installer finished").unwrap();
    let log = std::fs::read_to_string(home.join("install.log")).unwrap_or_default();
    assert!(out.status.success(), "the installer failed: {log}");
    let installed = prefix.join(format!("voleryd{}", std::env::consts::EXE_SUFFIX));
    assert!(installed.exists(), "voleryd installed in the chosen folder: {log}");

    // Windows: the installer started voleryd itself. Elsewhere (no service here): start it the same way.
    if !cfg!(windows) {
        let st = Command::new(&installed).args(["run", "--background", "--home"]).arg(&home).env("VOLERY_MOCK_AGENT", "1").status().await.unwrap();
        assert!(st.success(), "voleryd run --background");
    }
    b.until(60, |(s, f, p)| s.is_none() && *f == device && matches!(p, Payload::DeviceInfo { .. })).await;

    // Stop it again (and on Windows remove the logon task the installer registered).
    let st = Command::new(&installed).args(["stop", "--home"]).arg(&home).status().await.unwrap();
    assert!(st.success(), "voleryd stop");
    if cfg!(windows) {
        assert!(log.contains("Volery"), "{log}");
        let _ = Command::new("powershell").args(["-NoProfile", "-Command", "Unregister-ScheduledTask -TaskName Volery -Confirm:$false"]).status().await;
    }
    if let Ok(pid) = std::fs::read_to_string(home.join("sessiond.pid")) {
        kill_pid(pid.trim(), false);
    }
}

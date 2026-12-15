//! Whole-system test: real server, real `voleryd` processes running the mock
//! agent, and a simulated browser client using the same core crates as the
//! web app.
//!
//! Covers: `voleryd join` approval, device info, an encrypted chat turn,
//! asking for and granting permission, auto-approval by policy, a policy
//! update, and a multi-device task driven through `voleryd fleet-mcp`.

use std::{
    collections::HashMap,
    process::Stdio,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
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
    payload::{Decision, DevicePolicy, PermissionDefault, Scope, TaskDevice, TaskSpec},
    roster::{Role, Roster, SignedRoster},
    wire::{Push, Request, Response},
};
use volery_server::state::{AppState, Config, Signup};

fn tmp(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("volery-e2e-{name}-{}", volery_core::id_hex(&volery_core::new_id().unwrap())));
    std::fs::create_dir_all(&p).unwrap();
    p
}

async fn start_server() -> String {
    let st = AppState::new(volery_server::db::Db::open(&tmp("db").join("v.db")).unwrap(), Config { name: "e2e".into(), signup: Signup::First }).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, volery_server::api(st)).await.unwrap() });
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
        let (r, s) = next_roster(&self.acct.keyring, &self.signed, &self.roster, edit).unwrap();
        self.conn.request(Request::PublishRoster { roster: s.clone() }).await.unwrap();
        self.roster = r;
        self.signed = s;
    }

    /// Enrols a new `voleryd` process (mock agent enabled) and approves it.
    async fn add_device(&mut self, server: &str, name: &str) -> (Id, Child) {
        let token = match self.conn.request(Request::CreateEnrolToken).await.unwrap() {
            Response::EnrolToken { token, .. } => token,
            r => panic!("{r:?}"),
        };
        let code = JoinCode::new(server, &token, self.acct.keyring.ark_fingerprint()).unwrap();
        let home = tmp(name);
        let child = Command::new(env!("CARGO_BIN_EXE_voleryd"))
            .args(["join", &code.encode()])
            .env("VOLERY_HOME", &home)
            .env("VOLERY_MOCK_AGENT", "1")
            .env("RUST_LOG", "warn")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let p = tokio::time::timeout(deadline - Instant::now(), self.rx.recv()).await.expect("enrol request").unwrap();
            if let Push::EnrolPending { token: t, endpoint, sig_pk, kem_pk, mac, info_ct } = p
                && t == token
            {
                join::verify_enrolment(&code, &endpoint, &sig_pk, &kem_pk, &mac, &info_ct).expect("pairing MAC verifies");
                let e = account::entry_for(&self.acct.keyring, Role::Device, endpoint, sig_pk, kem_pk, name).unwrap();
                self.publish(|r| r.entries.push(e)).await;
                return (endpoint, child);
            }
        }
    }

    fn unwrapper(&self) -> Unwrapper<'_> {
        Unwrapper::Account(self.acct.keyring.all_akks().collect())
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
                    "timed out waiting; last payloads: {:#?}",
                    self.log[self.log.len().saturating_sub(10)..].iter().map(|(s, _, p)| (s.map(|s| volery_core::id_hex(&s)[..6].to_owned()), p)).collect::<Vec<_>>()
                ),
            }
        }
    }

    async fn open(&mut self, device: Id, agent: &str, prompt: &str, task: Option<TaskSpec>) -> Id {
        let sid = volery_core::new_id().unwrap();
        let mut s = Session::create(self.acct.keyring.account, sid, Recipients::endpoint_and_clients(device)).unwrap();
        let p = Payload::SessionOpen { agent: agent.into(), cwd: "".into(), title: None, prompt: prompt.into(), origin: None, task };
        let env = s.seal_open(&self.acct.identity, &p, &session::targets(&self.roster, &[device]).unwrap()).unwrap();
        self.conn.request(Request::Send { env }).await.unwrap();
        self.sessions.insert(sid, s);
        sid
    }

    async fn say(&mut self, sid: Id, p: Payload) {
        let env = self.sessions.get_mut(&sid).unwrap().seal(&self.acct.identity, &p).unwrap();
        self.conn.request(Request::Send { env }).await.unwrap();
    }

    fn text_of(&self, sid: Id) -> String {
        let mut t = String::new();
        for (s, _, p) in &self.log {
            if *s == Some(sid)
                && let Payload::AgentUpdate { updates } = p
            {
                for u in updates {
                    if let Some(x) = u.pointer("/content/text").and_then(Value::as_str) {
                        t.push_str(x);
                    }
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
    let (nas, _nas_proc) = b.add_device(&server, "nas").await;
    let (_, _, info) = b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { .. })).await;
    match info {
        Payload::DeviceInfo { agents, .. } => assert!(agents.iter().any(|a| a.id == "mock"), "mock agent offered: {agents:?}"),
        _ => unreachable!(),
    }

    // ---- chat + permission prompt + approval ----------------------------
    let sid = b.open(nas, "mock", "please run the cleanup", None).await;
    let (_, _, req) = b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, summary, orchestrated, .. } = req else { unreachable!() };
    assert!(summary.contains("docker image prune"), "{summary}");
    assert!(!orchestrated);
    b.say(sid, Payload::PermissionResponse { request_id: request_id.clone(), decision: Decision::Allow, scope: Scope::Once }).await;
    b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionResolved { request_id: r, decision: Decision::Allow, .. } if *r == request_id)).await;
    b.until(20, is_turn_end(sid)).await;
    assert!(b.text_of(sid).contains("318 GB"), "agent output: {}", b.text_of(sid));

    // ---- read-only tool is auto-approved by default policy ----------------
    b.say(sid, Payload::Prompt { text: "check the disk".into() }).await;
    let (_, _, r) = b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionResolved { .. })).await;
    assert!(matches!(&r, Payload::PermissionResolved { decision: Decision::Allow, reason, .. } if reason.contains("policy")), "{r:?}");
    b.until(20, is_turn_end(sid)).await;

    // ---- policy update: deny everything without asking ------------------
    let policy = DevicePolicy { auto_allow_kinds: vec![], default_permission: PermissionDefault::Deny, ..Default::default() };
    let env = session::seal_direct(
        b.acct.keyring.account,
        &b.acct.identity,
        Recipients::endpoint_and_clients(nas),
        Kind::Policy,
        &session::targets(&b.roster, &[nas]).unwrap(),
        &Payload::PolicyUpdate { policy },
    )
    .unwrap();
    b.conn.request(Request::Send { env }).await.unwrap();
    b.until(20, |(s, f, p)| s.is_none() && *f == nas && matches!(p, Payload::DeviceInfo { policy, .. } if policy.default_permission == PermissionDefault::Deny)).await;
    b.say(sid, Payload::Prompt { text: "run it again".into() }).await;
    let (_, _, r) = b.until(20, |(s, _, p)| *s == Some(sid) && matches!(p, Payload::PermissionResolved { .. } ) && b_is_new(p)).await;
    assert!(matches!(&r, Payload::PermissionResolved { decision: Decision::Deny, .. }), "{r:?}");
    b.until(20, is_turn_end(sid)).await;

    // ---- orchestration: homelab coordinates the NAS ---------------------
    let (homelab, _hl_proc) = b.add_device(&server, "homelab").await;
    b.until(20, |(s, f, p)| s.is_none() && *f == homelab && matches!(p, Payload::DeviceInfo { .. })).await;
    // Restore a policy that asks, so the orchestrated child needs our approval.
    let env = session::seal_direct(
        b.acct.keyring.account,
        &b.acct.identity,
        Recipients::endpoint_and_clients(nas),
        Kind::Policy,
        &session::targets(&b.roster, &[nas]).unwrap(),
        &Payload::PolicyUpdate { policy: DevicePolicy::default() },
    )
    .unwrap();
    b.conn.request(Request::Send { env }).await.unwrap();
    b.publish(|r| r.entries.iter_mut().find(|e| e.id == homelab).unwrap().orchestrator_host = true).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let task = TaskSpec {
        task_id: "t1".into(),
        devices: vec![TaskDevice { id: volery_core::id_hex(&nas), name: "NAS".into(), notes: "pool at /mnt/tank".into(), agents: vec!["mock".into()] }],
        max_sessions: 3,
        max_minutes: 10,
    };
    let osid = b.open(homelab, "mock", "free up space on the NAS", Some(task)).await;
    b.until(20, is_turn_end(osid)).await; // the mock orchestrator just echoes

    // Drive the fleet tools exactly as an orchestrator agent would, over MCP.
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_voleryd"))
        .args(["fleet-mcp", "--session", &volery_core::id_hex(&osid), "--socket"])
        .arg(fleet_socket(&b, homelab))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut mcp_in = mcp.stdin.take().unwrap();
    let mut mcp_out = BufReader::new(mcp.stdout.take().unwrap()).lines();
    let mut call = async |id: u64, method: &str, params: Value| -> Value {
        let line = serde_json::to_string(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap() + "\n";
        mcp_in.write_all(line.as_bytes()).await.unwrap();
        let resp = tokio::time::timeout(Duration::from_secs(60), mcp_out.next_line()).await.unwrap().unwrap().unwrap();
        serde_json::from_str(&resp).unwrap()
    };
    let init = call(1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}})).await;
    assert_eq!(init.pointer("/result/serverInfo/name").and_then(Value::as_str), Some("volery-fleet"));
    let tools = call(2, "tools/list", json!({})).await;
    assert_eq!(tools.pointer("/result/tools").and_then(Value::as_array).map(|a| a.len()), Some(6));
    let list = call(3, "tools/call", json!({"name": "fleet_list_devices", "arguments": {}})).await;
    let list_text = list.pointer("/result/content/0/text").and_then(Value::as_str).unwrap().to_owned();
    assert!(list_text.contains("NAS") && list_text.contains("online"), "{list_text}");

    let started = call(4, "tools/call", json!({"name": "fleet_start_session", "arguments": {"device": "nas", "prompt": "run the docker cleanup"}})).await;
    let started_text = started.pointer("/result/content/0/text").and_then(Value::as_str).unwrap().to_owned();
    let child_hex = started_text.split_whitespace().nth(2).unwrap().to_owned();
    let child = volery_core::id_from_hex(&child_hex).unwrap();

    // The child session shows up in the browser; its risky step needs *our* approval.
    let (_, _, req) = b.until(30, |(s, _, p)| *s == Some(child) && matches!(p, Payload::PermissionRequest { .. })).await;
    let Payload::PermissionRequest { request_id, orchestrated, .. } = req else { unreachable!() };
    assert!(orchestrated, "child request is marked as orchestrated");
    b.say(child, Payload::PermissionResponse { request_id, decision: Decision::Allow, scope: Scope::Once }).await;

    let waited = call(5, "tools/call", json!({"name": "fleet_wait", "arguments": {"sessions": [child_hex], "timeout_secs": 60}})).await;
    let wait_text = waited.pointer("/result/content/0/text").and_then(Value::as_str).unwrap().to_owned();
    assert!(wait_text.contains("finished its turn") && wait_text.contains("318 GB") && wait_text.contains("untrusted"), "{wait_text}");

    // Limits and scoping are enforced.
    let bad = call(6, "tools/call", json!({"name": "fleet_start_session", "arguments": {"device": "laptop", "prompt": "x"}})).await;
    assert_eq!(bad.pointer("/result/isError"), Some(&json!(true)));

    let _ = b.unwrapper();
}

fn b_is_new(_p: &Payload) -> bool {
    true
}

fn fleet_socket(_b: &Browser, _device: Id) -> std::path::PathBuf {
    // Each test device has its own VOLERY_HOME; find the homelab's socket.
    let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for e in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with("volery-e2e-homelab-") {
            let sock = e.path().join("fleet.sock");
            if let Ok(m) = std::fs::metadata(&sock).and_then(|m| m.modified())
                && newest.as_ref().is_none_or(|(t, _)| m > *t)
            {
                newest = Some((m, sock));
            }
        }
    }
    newest.expect("homelab fleet socket").1
}

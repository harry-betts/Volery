//! `voleryd run`: network identity, keys, policy and approvals (DESIGN.md §8).
//!
//! Agents themselves run in `sessiond` (see `sessiond.rs`), which survives
//! restarts of this process. Here we turn its events into signed, encrypted
//! envelopes — durable **records** and unstored **live** updates — publish
//! device state as **slots**, and decide permission questions.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use volery_core::{
    keys::Identity,
    session::{self, Received, Session, Unwrapper, WrapTarget},
};
use volery_net::Connection;
use volery_protocol::{
    Envelope, Id, Kind, Payload, Recipients,
    payload::{Decision, DevicePolicy, LiveSession, PendingApproval, PermissionDefault, Risk, Scope, TaskSpec},
    roster::{Role, Roster, SignedRoster},
    wire::{Push, Request},
};

use crate::{
    agent::{SessEvent, StartSpec},
    config::{self, AgentSpec, Paths, State},
    sessiond::{self, FromSessiond, ToSessiond},
};

/// Rotate a session's key at least this often (in addition to every turn).
const REKEY_EVERY: u32 = 1000;

#[allow(clippy::large_enum_variant)]
pub(crate) enum Ev {
    Sessiond(FromSessiond),
    /// A fleet tool call from an orchestrator session's MCP helper.
    Fleet { req: Value, reply: oneshot::Sender<Value> },
    /// An RPC request finished; reply to the browser that asked.
    RpcDone { to: Id, id: String, result: Result<Value, String>, redetect: bool },
    /// Agents' sign-in status was checked.
    /// A new voleryd is in place: restart into it.
    Updated,
    SignedIn(HashMap<String, bool>),
    /// A new session's workspace (git worktree) was created, or not.
    WorkspaceReady { sid: Id, result: Result<crate::workspaces::Workspace, String>, opening: Box<Opening> },
}

/// A session being opened, between checking the request and starting its agent.
pub(crate) struct Opening {
    spec: AgentSpec,
    prompt: String,
    task: Option<TaskSpec>,
    start: Option<volery_protocol::payload::StartChoices>,
    terminal: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct PendingAsk {
    allow_key: String,
    /// What "always allow" records (includes the folder). Older saved asks have none.
    #[serde(default)]
    always: String,
    summary: String,
    tool: String,
    risk: Risk,
    orchestrated: bool,
    /// Unix seconds; `None` = wait for a person indefinitely.
    deadline: Option<u64>,
}

pub(crate) struct Live {
    pub(crate) sess: Session,
    /// Orchestrator host that opened this session, if any.
    pub(crate) orchestrator: Option<Id>,
    pending: HashMap<String, PendingAsk>,
    session_allow: HashSet<String>,
    /// Set when this session is a task's orchestrator.
    pub(crate) task: Option<crate::orchestrate::TaskState>,
    state: &'static str,
    fleet_token: Option<String>,
    /// Agent id (for learning its models and modes).
    agent: String,
    /// Set for a terminal running an agent's sign-in.
    login_for: Option<String>,
    /// Seen this session's first controls report (the agent's own defaults).
    controls_seen: bool,
    /// Its workspace is still being created (the agent hasn't started).
    preparing: bool,
    /// Commands that arrived while preparing (a first message with images,
    /// settings, Stop): sent right after the agent's start.
    held: Vec<ToSessiond>,
    /// A read-only chat: requests to change anything are denied.
    read_only: bool,
    /// The chat's title, for the activity log.
    title: String,
    /// What each open approval request is about, for the activity log.
    asked: HashMap<String, String>,
    /// Started for this scheduled check (its id), and what the agent has said so far.
    schedule: Option<String>,
    schedule_text: String,
    /// When the check's chat started (Unix seconds), for its time limit.
    schedule_since: u64,
    /// An orchestrated chat: when the task's signed approval runs out (Unix seconds).
    grant_expires: Option<u64>,
    /// The folder the agent works in: part of what an "always allow" covers.
    cwd: String,
}

/// What survives a `voleryd` restart for each session.
#[derive(Serialize, Deserialize)]
struct PersistedSession {
    #[serde(default)]
    agent: String,
    sid: String,
    endpoints: Vec<String>,
    keys: Vec<(u32, String)>,
    orchestrator: Option<String>,
    pending: HashMap<String, PendingAsk>,
    session_allow: HashSet<String>,
    task: Option<TaskSpec>,
    fleet_token: Option<String>,
    /// The task's limits survive a restart: when it started (Unix ms), how
    /// many sessions it opened, whether its time ran out.
    #[serde(default)]
    task_started_ms: Option<u64>,
    #[serde(default)]
    task_children: u32,
    #[serde(default)]
    task_expired: bool,
    /// Sessions the task opened on other devices, so they can still be
    /// waited on, read and cancelled after a restart.
    #[serde(default)]
    children: Vec<PersistedChild>,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    title: String,
    #[serde(default)]
    schedule: Option<String>,
    #[serde(default)]
    schedule_text: String,
    #[serde(default)]
    schedule_since: u64,
    #[serde(default)]
    grant_expires: Option<u64>,
    #[serde(default)]
    cwd: String,
}

#[derive(Serialize, Deserialize)]
struct PersistedChild {
    sid: String,
    device: volery_protocol::payload::TaskDevice,
    keys: Vec<(u32, String)>,
    status: String,
    #[serde(default)]
    last_message: String,
}

fn status_name(s: crate::orchestrate::Status) -> &'static str {
    use crate::orchestrate::Status;
    match s {
        Status::Working => "working",
        Status::WaitingApproval => "waiting",
        Status::Idle => "idle",
        Status::Ended => "ended",
    }
}

fn status_from(s: &str) -> crate::orchestrate::Status {
    use crate::orchestrate::Status;
    match s {
        "waiting" => Status::WaitingApproval,
        "idle" => Status::Idle,
        "ended" => Status::Ended,
        _ => Status::Working,
    }
}

fn export_keys(sess: &Session) -> Vec<(u32, String)> {
    sess.export_keys().into_iter().map(|(e, k)| (e, ::hex::encode(k))).collect()
}

fn import_keys(keys: &[(u32, String)]) -> Vec<(u32, [u8; 32])> {
    keys.iter().filter_map(|(e, k)| Some((*e, ::hex::decode(k).ok()?.try_into().ok()?))).collect()
}

pub(crate) struct Daemon {
    pub(crate) updater: crate::update::Updater,
    pub(crate) paths: Paths,
    pub(crate) state: State,
    pub(crate) account: Id,
    pub(crate) me: Identity,
    pub(crate) chain: Vec<SignedRoster>,
    pub(crate) roster: Roster,
    pub(crate) conn: Option<Connection>,
    pub(crate) outbox: VecDeque<Envelope>,
    /// RPC ids whose answer is encrypted to the asking browser alone.
    /// Scheduled checks that are due and waiting for a free chat, by id: since when.
    checks_due: HashMap<String, (u64, u64)>,
    /// Whether people were told that this device's clock is far from the server's.
    clock_warned: bool,
    /// Whether people were told that `schedules.json` can't be read.
    checks_file_warned: bool,
    pub(crate) private_replies: std::collections::HashSet<(Id, String)>,
    /// Messages already acted on (see `replay`).
    pub(crate) seen: crate::replay::Seen,
    /// The server asked us to slow down: nothing is sent before this.
    flush_after: Option<tokio::time::Instant>,
    /// A new voleryd is installed and waits for agents to finish replying.
    restart_for_update: bool,
    pub(crate) sessions: HashMap<Id, Live>,
    pub(crate) agents: Vec<AgentSpec>,
    pub(crate) ev_tx: mpsc::UnboundedSender<Ev>,
    pub(crate) children: HashMap<Id, crate::orchestrate::Child>,
    pub(crate) waiters: Vec<crate::orchestrate::Waiter>,
    pub(crate) fleet_tokens: HashMap<String, Id>,
    pub fleet_mcp: Option<crate::fleet::McpProvider>,
    sessiond: Option<sessiond::Client>,
    /// Commands for sessiond while it is unreachable; sent once it is back.
    sessiond_backlog: Vec<ToSessiond>,
    /// Highest sessiond event seq handled but not yet acknowledged.
    unacked: Option<u64>,
    /// Sessions we knew when we last said Hello to sessiond: only these can be
    /// "lost" (one opened since is simply newer than sessiond's answer).
    known_at_hello: HashSet<Id>,
    /// Browsers' Web Push subscriptions (from their `push` slots), by browser.
    push_subs: HashMap<Id, volery_push::Subscription>,
    /// Which agents are signed in to their providers.
    signed_in: HashMap<String, bool>,
    /// Models and modes each agent offered last time.
    caps: HashMap<String, config::AgentCaps>,
    /// Short sessions started only to learn an agent's models: sid -> (agent, started).
    probes: HashMap<Id, (String, std::time::Instant)>,
}

fn allow_key(kind: &str, summary: &str) -> String {
    format!("{kind}\u{0}{summary}")
}

fn hex(id: &Id) -> String {
    volery_core::id_hex(id)
}

/// A scheduled check that hasn't answered after this long is ended.
const CHECK_LIMIT_SECS: u64 = 30 * 60;

/// What this voleryd can do that older ones can't, for browsers to check before offering it.
const CAPABILITIES: &[&str] = &["read_only", "schedules", "activity", "safe_auto_allow"];

pub(crate) fn now_secs() -> u64 {
    now_s()
}

fn now_s() -> u64 {
    volery_core::now_ms() / 1000
}

fn risk_for(kind: &str, summary: &str) -> Risk {
    let s = summary.to_lowercase();
    let scary = ["rm ", "rm -", "dd ", "mkfs", "shutdown", "reboot", "chmod -r", "chown -r", "> /dev/", "drop table", "truncate", "prune", "--force", " -f "];
    match kind {
        "read" | "search" | "think" | "fetch" => Risk::Low,
        _ if scary.iter().any(|k| s.contains(k)) => Risk::High,
        "delete" => Risk::High,
        _ => Risk::Medium,
    }
}

/// What an approval "for this chat" or "always" has to match: the command or
/// path, or, for a tool with neither, its title together with all its arguments.
fn match_text(raw: &Value, summary: &str) -> String {
    let has = |p: &str| raw.pointer(p).is_some_and(|v| !v.is_null());
    if has("/rawInput/command") || has("/rawInput/path") || has("/rawInput/file_path") {
        return summary.to_owned();
    }
    match raw.get("rawInput").filter(|v| !v.is_null()) {
        Some(input) => format!("{summary} {input}"),
        None => summary.to_owned(),
    }
}

fn summary_of(raw: &Value) -> String {
    raw.pointer("/rawInput/command")
        .and_then(|c| if let Some(a) = c.as_array() { Some(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")) } else { c.as_str().map(str::to_owned) })
        .or_else(|| raw.pointer("/rawInput/path").or_else(|| raw.pointer("/rawInput/file_path")).and_then(Value::as_str).map(str::to_owned))
        .or_else(|| raw.get("title").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "tool use".into())
}

fn fpr_of(state: &State) -> [u8; 32] {
    ::hex::decode(&state.account_fpr).ok().and_then(|v| v.try_into().ok()).unwrap_or([0; 32])
}

impl Daemon {
    pub fn load(paths: Paths) -> Result<(Self, mpsc::UnboundedReceiver<Ev>), String> {
        let state = paths.state().ok_or("not joined yet — run `voleryd join <code>` first")?;
        let me = paths.identity().ok_or("this machine's Volery keys are missing. Run `voleryd leave`, then join again with a new code from the web app (Devices -> Add device).")?;
        let chain = paths.roster_chain().ok_or("the saved list of this account's devices and browsers is missing. Run `voleryd leave`, then join again with a new code from the web app (Devices -> Add device).")?;
        let roster = SignedRoster::verify_chain(&chain, Some(&fpr_of(&state))).map_err(|e| format!("the saved list of this account's devices and browsers didn't pass verification ({e}). Run `voleryd leave`, then join again with a new code from the web app (Devices -> Add device)."))?;
        let account = volery_core::id_from_hex(&state.account).map_err(|e| e.to_string())?;
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let agents = config::detect_agents(&paths);
        let updater = crate::update::Updater::new(&paths.dir, &state.server, state.release_key.clone());
        let seen = crate::replay::Seen::load(&paths.dir, volery_core::now_ms());
        let mut d = Self {
            paths,
            state,
            account,
            me,
            chain,
            roster,
            conn: None,
            checks_due: HashMap::new(),
            checks_file_warned: false,
            clock_warned: false,
            private_replies: Default::default(),
            seen,
            flush_after: None,
            restart_for_update: false,
            outbox: VecDeque::new(),
            sessions: HashMap::new(),
            agents,
            ev_tx,
            children: HashMap::new(),
            waiters: Vec::new(),
            fleet_tokens: HashMap::new(),
            fleet_mcp: None,
            sessiond: None,
            sessiond_backlog: Vec::new(),
            unacked: None,
            known_at_hello: HashSet::new(),
            push_subs: HashMap::new(),
            updater,
            signed_in: HashMap::new(),
            caps: config::load_caps(),
            probes: HashMap::new(),
        };
        d.load_push_subs();
        d.restore_sessions();
        Ok((d, ev_rx))
    }

    pub fn events(&self) -> mpsc::UnboundedSender<Ev> {
        self.ev_tx.clone()
    }

    /// An agent is working or waiting for an answer.
    pub(crate) fn agents_busy(&self) -> bool {
        self.sessions.values().any(|l| l.state == "working" || !l.pending.is_empty())
    }

    pub(crate) fn policy(&self) -> DevicePolicy {
        self.paths.remote_policy().restrict(&self.paths.local_policy())
    }

    pub(crate) fn client_targets(&self) -> Vec<WrapTarget> {
        session::targets(&self.roster, &[]).unwrap_or_default()
    }

    // ---- agents: sign-in and capabilities ------------------------------------------

    pub(crate) fn agent_list(&self) -> Vec<volery_protocol::payload::AgentInfo> {
        config::agent_infos(&self.agents, &self.signed_in, &self.caps)
    }

    /// Checks each agent's sign-in in the background; the result republishes status.
    pub(crate) fn refresh_sign_in(&self) {
        let specs = self.agents.clone();
        let ev = self.ev_tx.clone();
        tokio::spawn(async move {
            let m = config::sign_in_status(&specs).await;
            let _ = ev.send(Ev::SignedIn(m));
        });
    }

    /// `first`: the session's first report, made before any choice was
    /// applied, so its current model and mode are the agent's defaults.
    async fn learn_caps(&mut self, agent: &str, modes: Option<&Value>, options: Option<&Value>, first: bool) {
        let mut c = config::caps_from_controls(modes, options);
        if agent.is_empty() || (c.models.is_empty() && c.modes.is_empty()) {
            return;
        }
        let old = self.caps.get(agent);
        if !first {
            // Later reports carry the person's choices, not the agent's defaults.
            c.default_model = old.and_then(|o| o.default_model.clone());
            c.default_mode = old.and_then(|o| o.default_mode.clone());
            for opt in &mut c.options {
                opt.default = old.and_then(|o| o.options.iter().find(|x| x.id == opt.id)).and_then(|x| x.default.clone());
            }
        }
        if old.is_some_and(|o| o.models == c.models && o.modes == c.modes && o.model_option == c.model_option && o.default_model == c.default_model && o.default_mode == c.default_mode && o.options == c.options) {
            return;
        }
        self.caps.insert(agent.to_owned(), c);
        config::save_caps(&self.caps);
        self.publish_status().await;
    }

    /// Starts the agent just long enough to learn its models and modes
    /// (no prompt is sent, so nothing is spent).
    pub(crate) fn probe(&mut self, agent: &str) -> Result<(), String> {
        if self.probes.values().any(|(a, _)| a == agent) {
            return Ok(());
        }
        let spec = self.agents.iter().find(|a| a.id == agent).cloned().ok_or("This device doesn't have that agent installed.")?;
        if spec.id == crate::byok::AGENT_ID || self.signed_in.get(agent) == Some(&false) {
            return Err("This agent can't be checked right now. Make sure it's signed in on the device, then try again.".into());
        }
        let sd = self.sessiond.as_ref().ok_or("The device can't start agents right now (its background process isn't running). Restart voleryd on the device.")?;
        let sid = volery_core::new_id().map_err(|e| e.to_string())?;
        sd.send(ToSessiond::Start { sid: hex(&sid), start: StartSpec { spec, cwd: crate::config::user_home(), prompt: None, mcp: vec![], resume: None, initial: None, probe: true, read_only: false } });
        self.probes.insert(sid, (agent.to_owned(), std::time::Instant::now()));
        Ok(())
    }

    async fn on_probe_event(&mut self, sid: Id, ev: SessEvent) {
        match ev {
            SessEvent::Record { payload: Payload::SessionControls { modes, config_options, .. } } => {
                let agent = self.probes.get(&sid).map(|(a, _)| a.clone()).unwrap_or_default();
                self.learn_caps(&agent, modes.as_ref(), config_options.as_ref(), true).await;
                self.send_sessiond(ToSessiond::Close { sid: hex(&sid) });
            }
            SessEvent::Failed { .. } | SessEvent::Ended { .. } => {
                self.probes.remove(&sid);
            }
            _ => {}
        }
    }

    fn expire_probes(&mut self) {
        let stale: Vec<Id> = self.probes.iter().filter(|(_, (_, t))| t.elapsed() > Duration::from_secs(90)).map(|(id, _)| *id).collect();
        for sid in stale {
            self.probes.remove(&sid);
            self.send_sessiond(ToSessiond::Close { sid: hex(&sid) });
        }
    }

    // ---- push notifications --------------------------------------------------------

    fn load_push_subs(&mut self) {
        let Ok(b) = std::fs::read(self.paths.dir.join("push.json")) else { return };
        let Ok(m) = serde_json::from_slice::<HashMap<String, (String, String, String)>>(&b) else { return };
        for (client, (endpoint, p256dh, auth)) in m {
            if let Ok(id) = volery_core::id_from_hex(&client) {
                self.push_subs.insert(id, volery_push::Subscription { endpoint, p256dh, auth });
            }
        }
    }

    fn save_push_subs(&self) {
        let m: HashMap<String, (String, String, String)> = self.push_subs.iter().map(|(id, s)| (hex(id), (s.endpoint.clone(), s.p256dh.clone(), s.auth.clone()))).collect();
        let _ = self.paths.write_secret("push.json", &serde_json::to_vec(&m).unwrap_or_default());
    }

    /// End-to-end encrypted notification to every browser that asked for them.
    /// The browser hides it while Volery is open and visible.
    pub(crate) async fn notify(&mut self, title: &str, body: &str, url: &str, tag: &str, urgent: bool) {
        let Some(conn) = self.conn.clone() else { return };
        let msg = serde_json::json!({ "title": title, "body": body.chars().take(300).collect::<String>(), "url": url, "tag": tag }).to_string();
        let live: Vec<(Id, volery_push::Subscription)> = self.push_subs.iter().filter(|(id, _)| self.roster.entry(id).is_some()).map(|(id, s)| (*id, s.clone())).collect();
        for (_, sub) in live {
            match volery_push::encrypt(&sub, msg.as_bytes()) {
                Ok(body) => {
                    let req = Request::SendPush { endpoint: sub.endpoint.clone(), body, urgency: if urgent { "high".into() } else { "normal".into() }, topic: Some(tag.chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect()) };
                    if let Err(e) = conn.request(req).await {
                        tracing::debug!("push not sent: {e}");
                    }
                }
                Err(e) => tracing::warn!("push encryption failed: {e}"),
            }
        }
    }

    fn device_name(&self) -> String {
        self.state.name.clone()
    }

    fn session_url(&self, sid: &Id) -> String {
        format!("/device/{}/s/{}", hex(&self.me.id), hex(sid))
    }

    // ---- persistence ------------------------------------------------------------

    pub(crate) fn persist_sessions(&self) {
        let now = volery_core::now_ms();
        let v: Vec<PersistedSession> = self
            .sessions
            .iter()
            .map(|(id, l)| PersistedSession {
                sid: hex(id),
                agent: l.agent.clone(),
                endpoints: l.sess.recipients.endpoints.iter().map(hex).collect(),
                keys: export_keys(&l.sess),
                orchestrator: l.orchestrator.as_ref().map(hex),
                pending: l.pending.clone(),
                session_allow: l.session_allow.clone(),
                task: l.task.as_ref().map(|t| t.spec.clone()),
                fleet_token: l.fleet_token.clone(),
                task_started_ms: l.task.as_ref().map(|t| now.saturating_sub(u64::try_from(t.started.elapsed().as_millis()).unwrap_or(u64::MAX))),
                task_children: l.task.as_ref().map_or(0, |t| t.children),
                task_expired: l.task.as_ref().is_some_and(|t| t.expired),
                read_only: l.read_only,
                title: l.title.clone(),
                schedule: l.schedule.clone(),
                schedule_text: l.schedule_text.clone(),
                schedule_since: l.schedule_since,
                grant_expires: l.grant_expires,
                cwd: l.cwd.clone(),
                children: self
                    .children
                    .iter()
                    .filter(|(_, c)| c.orchestrator_session == *id)
                    .map(|(cid, c)| PersistedChild { sid: hex(cid), device: c.device.clone(), keys: c.sess.as_ref().map(export_keys).unwrap_or_default(), status: status_name(c.status).into(), last_message: c.last_message.clone() })
                    .collect(),
            })
            .collect();
        let _ = self.paths.write_secret("sessions.json", &serde_json::to_vec(&v).unwrap_or_default());
    }

    fn restore_sessions(&mut self) {
        let Ok(b) = std::fs::read(self.paths.dir.join("sessions.json")) else { return };
        let Ok(v) = serde_json::from_slice::<Vec<PersistedSession>>(&b) else { return };
        for p in v {
            let Ok(sid) = volery_core::id_from_hex(&p.sid) else { continue };
            let endpoints = p.endpoints.iter().filter_map(|h| volery_core::id_from_hex(h).ok()).collect();
            let sess = Session::restore(self.account, sid, Recipients { endpoints, clients: true }, &import_keys(&p.keys));
            if let Some(t) = &p.fleet_token {
                self.fleet_tokens.insert(t.clone(), sid);
            }
            let now = volery_core::now_ms();
            let task = p.task.map(|spec| {
                let mut t = crate::orchestrate::TaskState::new(spec);
                // Keep its clock and counts: a restart doesn't buy a task more time or sessions.
                if let Some(ms) = p.task_started_ms {
                    let age = Duration::from_millis(now.saturating_sub(ms));
                    match std::time::Instant::now().checked_sub(age) {
                        Some(at) => t.started = at,
                        // Older than this machine's clock can express: long over.
                        None => t.expired = true,
                    }
                }
                t.expired |= p.task_expired;
                t.children = p.task_children;
                t
            });
            for c in p.children {
                let (Ok(cid), Ok(dev)) = (volery_core::id_from_hex(&c.sid), volery_core::id_from_hex(&c.device.id)) else { continue };
                let csess = (dev != self.me.id).then(|| Session::restore(self.account, cid, Recipients::endpoint_and_clients(dev), &import_keys(&c.keys)));
                self.children.insert(
                    cid,
                    crate::orchestrate::Child {
                        sess: csess,
                        orchestrator_session: sid,
                        device: c.device,
                        turns: vec![],
                        current: String::new(),
                        status: status_from(&c.status),
                        pending_permission: None,
                        last_message: c.last_message,
                        tools: vec![],
                        files: Default::default(),
                    },
                );
            }
            self.sessions.insert(
                sid,
                Live {
                    sess,
                    orchestrator: p.orchestrator.and_then(|h| volery_core::id_from_hex(&h).ok()),
                    pending: p.pending,
                    session_allow: p.session_allow,
                    task,
                    state: "idle",
                    fleet_token: p.fleet_token,
                    agent: p.agent,
                    login_for: None,
                    controls_seen: true,
                    preparing: false,
                    held: vec![],
                    read_only: p.read_only,
                    title: p.title,
                    asked: HashMap::new(),
                    schedule: p.schedule,
                    schedule_text: p.schedule_text,
                    schedule_since: p.schedule_since,
                    grant_expires: p.grant_expires,
                    cwd: p.cwd,
                },
            );
        }
        tracing::info!(count = self.sessions.len(), "restored session state");
    }

    // ---- sending ----------------------------------------------------------------

    pub(crate) async fn flush(&mut self) {
        if self.flush_after.is_some_and(|t| tokio::time::Instant::now() < t) {
            return;
        }
        self.flush_after = None;
        let Some(conn) = self.conn.clone() else { return };
        while let Some(env) = self.outbox.pop_front() {
            if let Err(e) = conn.request(Request::Send { env: env.clone() }).await {
                if e.to_string().contains("duplicate") {
                    continue; // already stored before a reconnect
                }
                if !conn.is_open() {
                    tracing::warn!("send failed, will retry after reconnect: {e}");
                    self.outbox.push_front(env);
                    self.conn = None;
                    return;
                }
                // Busy, full or slow isn't a refusal: losing a message (a new key
                // above all) would leave the chat unreadable. Keep it and try again.
                let text = e.to_string();
                let wait = if text.contains("(quota)") {
                    Some(60)
                } else if text.contains("(rate_limited)") || text.contains("(internal)") || matches!(e, volery_net::Error::Timeout) {
                    Some(5)
                } else {
                    None
                };
                if let Some(secs) = wait {
                    tracing::warn!("send failed, will try again in {secs}s: {e}");
                    // A full account only stops what's stored: answers to requests go past it.
                    while secs == 60
                        && let Some(i) = self.outbox.iter().position(|x| matches!(x.header.kind, Kind::RpcReply | Kind::Live))
                    {
                        let Some(x) = self.outbox.remove(i) else { break };
                        if conn.request(Request::Send { env: x.clone() }).await.is_err() {
                            self.outbox.insert(i, x);
                            break;
                        }
                    }
                    self.outbox.push_front(env);
                    self.flush_after = Some(tokio::time::Instant::now() + Duration::from_secs(secs));
                    return;
                }
                tracing::error!("server refused an envelope: {e}");
                continue;
            }
        }
        // Everything sessiond handed us is now on the server: let it forget.
        if let (Some(seq), Some(sd)) = (self.unacked.take(), &self.sessiond) {
            sd.send(ToSessiond::Ack { seq });
        }
    }

    /// Chats that no longer exist on the server (deleted while this device was
    /// off, or by the history limit) are closed: nobody could see or stop them.
    async fn close_deleted_chats(&mut self) {
        let Some(conn) = self.conn.clone() else { return };
        if !self.outbox.is_empty() {
            return; // a chat opened here may not have reached the server yet
        }
        let ids: Vec<Id> = self.sessions.iter().filter(|(_, l)| !l.preparing).map(|(id, _)| *id).collect();
        for sid in ids {
            if let Err(e) = conn.request(Request::GetRecords { session: sid, before: None, limit: 1 }).await
                && e.to_string().contains("(not_found)")
            {
                tracing::info!(session = %hex(&sid), "this chat was deleted on the server; closing it");
                self.send_sessiond(ToSessiond::Close { sid: hex(&sid) });
            }
        }
    }

    pub(crate) async fn record(&mut self, sid: &Id, payload: Payload) {
        let me = &self.me;
        let Some(live) = self.sessions.get_mut(sid) else { return };
        // The device's activity log: commands, file changes and approval decisions.
        let asked = match &payload {
            Payload::PermissionRequest { request_id, summary, .. } => {
                live.asked.insert(request_id.clone(), summary.clone());
                None
            }
            Payload::PermissionResolved { request_id, .. } => live.asked.remove(request_id),
            _ => None,
        };
        if live.schedule.is_some()
            && let Payload::AgentMessage { text, parent: None } = &payload
        {
            live.schedule_text.push_str(text);
            live.schedule_text.push('\n');
        }
        if live.agent != crate::terminal::AGENT_ID
            && let Some((kind, summary, status, detail)) = crate::activity::entry_for(&payload, asked.as_deref())
        {
            let e = crate::activity::Entry { at: now_s(), session: hex(sid), chat: live.title.clone(), kind, summary, status, detail };
            crate::activity::append(&self.paths.dir, &e);
        }
        match live.sess.seal(me, &payload) {
            Ok(env) => self.outbox.push_back(env),
            Err(e) => tracing::error!("seal failed: {e}"),
        }
        // A task's session on this host itself: its orchestrator learns of it here.
        if self.children.get(sid).is_some_and(|c| c.sess.is_none()) {
            self.observe_child(*sid, payload, Role::Device);
        }
        self.flush().await;
    }

    async fn live(&mut self, sid: &Id, payload: Payload) {
        if self.conn.is_none() {
            return; // live events are best-effort; the records carry the content
        }
        let me = &self.me;
        let Some(live) = self.sessions.get_mut(sid) else { return };
        let Ok(env) = live.sess.seal_live(me, &payload) else { return };
        // Stored messages first, in order. The live event itself doesn't wait for
        // the server's answer: terminal output would lag by a round trip per chunk.
        self.flush().await;
        if self.outbox.is_empty()
            && let Some(conn) = &self.conn
        {
            let _ = conn.send_nowait(Request::Send { env });
        }
    }

    /// New epoch key for a session (after each turn; DESIGN.md §5.3). The device
    /// then forgets older keys, so a stolen device key can't read past turns.
    async fn rotate(&mut self, sid: &Id) {
        let Some(live) = self.sessions.get(sid) else { return };
        let extra: Vec<Id> = live.orchestrator.into_iter().collect();
        let Ok(targets) = session::targets(&self.roster, &extra) else { return };
        let live = self.sessions.get_mut(sid).expect("present");
        match live.sess.rekey(&self.me, &targets) {
            Ok(env) => {
                self.outbox.push_back(env);
                live.sess.forget_old_keys();
            }
            Err(e) => tracing::error!("rekey failed: {e}"),
        }
        self.persist_sessions();
        self.flush().await;
    }

    pub(crate) async fn slot(&mut self, name: &str, payload: Payload) {
        match session::seal_slot(self.account, &self.me, Recipients::clients(), name, &self.client_targets(), &payload) {
            Ok(env) => self.outbox.push_back(env),
            Err(e) => tracing::error!("slot {name}: {e}"),
        }
        self.flush().await;
    }

    pub(crate) async fn publish_status(&mut self) {
        let p = Payload::DeviceInfo {
            hostname: config::hostname(),
            os: config::os_name(),
            agents: self.agent_list(),
            version: env!("CARGO_PKG_VERSION").into(),
            load: config::load(),
            policy: self.policy(),
            health: config::health(),
            // Not while the previous version's sessiond still runs the agents: it would ignore read-only.
            capabilities: CAPABILITIES
                .iter()
                .filter(|c| **c != "read_only" || sessiond::enforces_read_only())
                .map(|c| c.to_string())
                // The previous version's chats are still running (the update finishes when nothing is running).
                .chain(sessiond::outdated().then(|| "chats_outdated".to_string()))
                .collect(),
        };
        self.slot("status", p).await;
    }

    async fn publish_sessions(&mut self) {
        if self.conn.is_none() {
            return; // published on connect
        }
        let sessions = self.sessions.iter().map(|(id, l)| LiveSession { id: hex(id), state: if l.pending.is_empty() { l.state.into() } else { "waiting".into() } }).collect();
        let approvals = self
            .sessions
            .iter()
            .flat_map(|(id, l)| {
                l.pending.iter().map(move |(rid, p)| PendingApproval {
                    session: hex(id),
                    request_id: rid.clone(),
                    tool: p.tool.clone(),
                    summary: p.summary.clone(),
                    risk: p.risk,
                    orchestrated: p.orchestrated,
                })
            })
            .collect();
        self.slot("sessions", Payload::LiveSessions { sessions }).await;
        self.slot("approvals", Payload::PendingApprovals { approvals }).await;
    }

    // ---- connection ---------------------------------------------------------------

    async fn connect(&mut self) -> Result<mpsc::UnboundedReceiver<Push>, String> {
        let (conn, rx) = Connection::connect(&self.state.server).await.map_err(|e| e.to_string())?;
        conn.authenticate(self.account, &self.me).await.map_err(|e| e.to_string())?;
        if let Ok(volery_protocol::wire::Response::Roster { chain }) = conn.request(Request::GetRoster).await {
            self.adopt_chain(chain).await;
        }
        self.conn = Some(conn);
        self.flush().await;
        self.publish_status().await;
        self.publish_sessions().await;
        self.check_clock().await;
        Ok(rx)
    }

    /// Asks the server for the account's device list without signing in (a device that was
    /// removed while off can't sign in), and acts on it if it shows this device was removed.
    async fn look_for_removal(&mut self) {
        let Ok((conn, _rx)) = Connection::connect(&self.state.server).await else { return };
        if let Ok(volery_protocol::wire::Response::Roster { chain }) = conn.request(Request::GetRosterFor { account: self.account }).await {
            self.adopt_chain(chain).await;
        }
    }

    /// Compares this device's clock with the server's, and says so once if they're far apart:
    /// a device with the wrong time has its messages refused as too old, or ignores new ones.
    async fn check_clock(&mut self) {
        let Some(conn) = self.conn.as_ref() else { return };
        let Ok(volery_protocol::wire::Response::Info { time: Some(server), .. }) = conn.request(Request::Info).await else { return };
        let off = server as i64 - volery_core::now_ms() as i64;
        if off.unsigned_abs() > 10 * 60_000 {
            if !self.clock_warned {
                self.clock_warned = true;
                let mins = off.abs() / 60_000;
                let why = format!("This device's clock is about {mins} minutes {} the server's. Messages to and from it may be ignored until the time is fixed (turn on automatic time).", if off > 0 { "behind" } else { "ahead of" });
                tracing::error!("{why}");
                let url = format!("/device/{}/settings", hex(&self.me.id));
                let title = format!("{}: clock is wrong", self.device_name());
                self.notify(&title, &why, &url, "clockoff", true).await;
            }
        } else {
            self.clock_warned = false;
        }
    }

    async fn adopt_chain(&mut self, chain: Vec<SignedRoster>) {
        match SignedRoster::verify_chain(&chain, Some(&fpr_of(&self.state))) {
            Ok(r) if r.version >= self.roster.version => {
                // It must extend the roster we hold: a fork (signed by an admin
                // since removed) could bring back that admin and the old account key.
                let mark = self.chain.last().map(|s| (self.roster.version, s.digest()));
                if let Err(e) = volery_core::account::check_chain_extends(&chain, mark) {
                    tracing::error!("server offered a roster that doesn't extend ours; keeping ours ({e})");
                    return;
                }
                let old = std::mem::replace(&mut self.roster, r);
                self.chain = chain;
                let _ = self.paths.save_roster_chain(&self.chain);
                self.roster_changed(&old).await;
            }
            Ok(_) => tracing::warn!("server offered an older roster; keeping ours"),
            Err(e) => tracing::error!("server offered an invalid roster chain: {e}"),
        }
    }

    /// After adopting a newer roster: stop if this device was removed, and
    /// if the account key rotated (a browser was removed), move every open
    /// session to a fresh epoch key the removed browser can't read.
    async fn roster_changed(&mut self, old: &Roster) {
        self.check_revoked().await;
        if old.akk_pk == self.roster.akk_pk {
            return;
        }
        tracing::info!("the account key changed; re-keying open sessions");
        let sids: Vec<Id> = self.sessions.keys().copied().collect();
        for sid in sids {
            self.rotate(&sid).await;
        }
        self.publish_status().await;
        self.publish_sessions().await;
    }

    async fn check_revoked(&self) {
        if self.roster.entry(&self.me.id).is_none() {
            tracing::error!("this device was removed from the account; ending its sessions, deleting its keys and stopping");
            self.leave(0).await;
        }
    }

    /// The device is no longer part of the account: nobody can watch or stop
    /// its agents any more, so end every session (nothing is resumed later),
    /// forget the keys and exit.
    async fn leave(&self, code: i32) -> ! {
        let stopped = match self.sessiond.as_ref().filter(|s| s.is_open()) {
            Some(sd) => sd.shutdown().await,
            None => sessiond::shutdown_running().await,
        };
        if !stopped {
            tracing::error!("the session supervisor didn't stop; its agents may still be running (see sessiond.pid in {})", self.paths.dir.display());
        }
        self.paths.forget_account();
        std::process::exit(code);
    }

    async fn connect_sessiond(&mut self) {
        // What the previous link couldn't deliver goes first on the new one.
        let mut resend = std::mem::take(&mut self.sessiond_backlog);
        if let Some(old) = self.sessiond.take() {
            resend.extend(old.take_unsent());
            // That sessiond is gone, and its event numbering with it.
            self.unacked = None;
        }
        if !resend.is_empty() {
            tracing::info!(count = resend.len(), "re-sending commands to the session supervisor");
        }
        // Not those still preparing a workspace: sessiond hasn't heard of them yet.
        self.known_at_hello = self.sessions.iter().filter(|(_, l)| !l.preparing).map(|(id, _)| *id).collect();
        let (tx, mut rx) = mpsc::unbounded_channel();
        match sessiond::Client::connect(tx, resend.clone()).await {
            Ok(c) => {
                self.sessiond = Some(c);
                let ev = self.ev_tx.clone();
                tokio::spawn(async move {
                    while let Some(m) = rx.recv().await {
                        if ev.send(Ev::Sessiond(m)).is_err() {
                            break;
                        }
                    }
                });
                // What this device can do depends on the supervisor's version (read-only chats):
                // tell the browsers now, not at the next minute's status.
                if self.conn.is_some() {
                    self.publish_status().await;
                }
            }
            Err(e) => {
                tracing::error!("session supervisor unavailable: {e}");
                self.sessiond_backlog = resend;
            }
        }
    }

    pub async fn run(mut self, mut ev_rx: mpsc::UnboundedReceiver<Ev>) {
        let mut push_rx: Option<mpsc::UnboundedReceiver<Push>> = None;
        let mut backoff = Duration::from_secs(1);
        let mut reconnect_at = tokio::time::Instant::now();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut status_tick = tokio::time::interval(Duration::from_secs(60));
        let mut status_ticks = 0u64;
        let mut ticks = 0u64;
        let mut ready_to_restart = false;
        let mut refused_since: Option<tokio::time::Instant> = None;

        self.connect_sessiond().await;
        tracing::info!(device = %hex(&self.me.id), server = %self.state.server, agents = ?self.agents.iter().map(|a| &a.id).collect::<Vec<_>>(), "voleryd running");
        loop {
            if push_rx.is_none() && tokio::time::Instant::now() >= reconnect_at {
                match self.connect().await {
                    Ok(rx) => {
                        tracing::info!("connected");
                        // A server that was just updated drops every connection: this is when to look.
                        self.updater.check(false, self.ev_tx.clone());
                        push_rx = Some(rx);
                        refused_since = None;
                        self.close_deleted_chats().await;
                        backoff = Duration::from_secs(1);
                    }
                    // Only a signed device list removes this device (see `check_revoked`): a server
                    // with the wrong database, or a hostile one, must not be able to delete its keys.
                    Err(e) if e.contains("revoked") || e.contains("unknown account") => {
                        let since = *refused_since.get_or_insert_with(tokio::time::Instant::now);
                        // Removed while it was off? The account's signed device list says so, and
                        // the server will hand that over without signing in; the same checks as
                        // always decide whether to believe it.
                        self.look_for_removal().await;
                        tracing::error!("the server says this device isn't part of the account ({e}). Its keys are kept and it will keep trying. If you removed it on purpose, run `voleryd leave` here; if not, check that the server is using the right database.");
                        // Nobody can watch or stop its agents meanwhile, so they don't keep running.
                        if since.elapsed() >= Duration::from_secs(600) && !self.sessions.is_empty() {
                            tracing::error!("still refused after 10 minutes; stopping this device's chats");
                            let ids: Vec<Id> = self.sessions.keys().copied().collect();
                            for sid in ids {
                                self.send_sessiond(ToSessiond::Close { sid: hex(&sid) });
                            }
                        }
                        reconnect_at = tokio::time::Instant::now() + Duration::from_secs(60);
                    }
                    Err(e) => {
                        tracing::warn!("connect failed: {e}; retrying in {}s", backoff.as_secs());
                        reconnect_at = tokio::time::Instant::now() + backoff;
                        backoff = (backoff * 2).min(Duration::from_secs(60));
                    }
                }
            }
            if self.sessiond.as_ref().is_none_or(|s| !s.is_open()) {
                self.connect_sessiond().await;
            }
            tokio::select! {
                p = async { match push_rx.as_mut() { Some(r) => r.recv().await, None => std::future::pending().await } } => match p {
                    Some(p) => self.on_push(p).await,
                    None => {
                        tracing::warn!("disconnected");
                        push_rx = None;
                        self.conn = None;
                        reconnect_at = tokio::time::Instant::now() + Duration::from_secs(1);
                    }
                },
                Some(ev) = ev_rx.recv() => self.on_event(ev).await,
                _ = tick.tick() => {
                    self.updater.note_connection(self.conn.is_some());
                    if self.flush_after.is_some_and(|t| tokio::time::Instant::now() >= t) {
                        self.flush().await;
                    }
                    if self.restart_for_update && !self.agents_busy() && !self.sessions.values().any(|l| l.preparing) {
                        self.restart_for_update = false;
                        self.persist_sessions();
                        self.flush().await;
                        tracing::info!("update installed; restarting voleryd");
                        crate::update::restart(&self.updater.exe);
                        self.updater.needs_manual_restart();
                    }
                    self.expire_probes();
                    self.expire_permissions().await;
                    self.enforce_task_limits().await;
                    self.check_waiters();
                    ticks += 1;
                    // Finish an update as soon as nothing would be interrupted.
                    // Two checks in a row, so a reply that's about to be followed by another isn't cut.
                    if ticks.is_multiple_of(3) {
                        let ready = sessiond::outdated()
                            && !self.updater.on_probation()
                            && self.probes.is_empty()
                            && !self.agents_busy()
                            && !self.sessions.values().any(|l| l.preparing)
                            && !sessiond::restart_would_interrupt();
                        if ready && ready_to_restart {
                            sessiond::restart();
                        }
                        ready_to_restart = ready && !ready_to_restart;
                    }
                }
                _ = status_tick.tick() => {
                    status_ticks += 1;
                    if status_ticks.is_multiple_of(15) && self.conn.is_some() {
                        self.updater.check(false, self.ev_tx.clone());
                    }
                    if status_ticks % 10 == 1 {
                        self.refresh_sign_in();
                    }
                    if status_ticks % 5 == 2 {
                        self.close_deleted_chats().await;
                    }
                    if self.conn.is_some() {
                        self.run_due_schedules().await;
                        self.publish_status().await
                    }
                }
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("stopping (sessions keep running in sessiond)");
                    self.persist_sessions();
                    return;
                }
            }
        }
    }

    async fn on_push(&mut self, p: Push) {
        match p {
            Push::Deliver { cursor, env, .. } => {
                self.on_envelope(env).await;
                if cursor > 0
                    && let Some(c) = &self.conn
                {
                    let _ = c.request(Request::Ack { cursor }).await;
                }
            }
            Push::Roster { roster } => {
                let prev = self.chain.last().cloned();
                match prev.map(|p| roster.verify_successor(&p, &self.roster)) {
                    Some(Ok(r)) => {
                        let old = std::mem::replace(&mut self.roster, r);
                        self.chain.push(roster);
                        let _ = self.paths.save_roster_chain(&self.chain);
                        self.roster_changed(&old).await;
                    }
                    _ => {
                        if let Some(c) = &self.conn
                            && let Ok(volery_protocol::wire::Response::Roster { chain }) = c.request(Request::GetRoster).await
                        {
                            self.adopt_chain(chain).await;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    async fn on_envelope(&mut self, env: Envelope) {
        let h = env.header.clone();
        let Some(sender) = self.roster.entry(&h.from).cloned() else {
            tracing::warn!("envelope from unknown endpoint {}", hex(&h.from));
            return;
        };
        // The server never sends a device its own messages (a task's chats on this
        // host are opened locally), so one coming back has been replayed.
        if h.from == self.me.id && !matches!(h.kind, Kind::Slot | Kind::Rekey) {
            tracing::warn!("ignored one of this device's own messages sent back by the server");
            return;
        }
        if let Some(why) = self.seen.refuse(&h, volery_core::now_ms()) {
            tracing::warn!("ignored a message from {}: {why}", hex(&h.from));
            return;
        }
        match (h.kind, h.session) {
            (Kind::Open, Some(sid)) => {
                if self.sessions.contains_key(&sid) {
                    return;
                }
                let orchestrator = (sender.role == Role::Device).then_some(h.from);
                let mut recipients = Recipients::clients();
                recipients.endpoints.extend(orchestrator);
                let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                match Session::join(&env, &unwrap, &self.roster, recipients) {
                    Ok((sess, payload)) => {
                        self.seen.note(&h);
                        self.open_session(sid, sess, orchestrator, h.from, payload).await
                    }
                    Err(e) => tracing::warn!("could not join session {}: {e}", hex(&sid)),
                }
            }
            (_, Some(sid)) => {
                // (A task's session on this host itself is handled like any other below.)
                if self.children.get(&sid).is_some_and(|c| c.sess.is_some()) {
                    self.on_child_envelope(sid, &env, sender.role).await;
                    if h.kind == Kind::Rekey {
                        // Keep the child's newest key: it's needed to read it after a restart.
                        self.persist_sessions();
                    }
                    return;
                }
                let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                let Some(live) = self.sessions.get_mut(&sid) else {
                    tracing::debug!("message for unknown session {}", hex(&sid));
                    return;
                };
                let payload = match live.sess.receive(&env, &unwrap, &self.roster) {
                    Ok(Received::New(p)) => p,
                    Ok(Received::Duplicate) => return,
                    Err(e) => {
                        tracing::warn!("rejected envelope in {}: {e}", hex(&sid));
                        return;
                    }
                };
                self.seen.note(&h);
                self.on_session_payload(sid, sender.role, h.from, payload).await;
            }
            (Kind::Slot, None) if h.slot.as_deref() == Some(format!("policy:{}", hex(&self.me.id)).as_str()) && h.to.endpoints.contains(&self.me.id) => {
                // DESIGN.md §5.5: policies come from admin browsers only.
                if !self.roster.is_admin(&h.from) {
                    tracing::warn!("policy from a non-admin ignored");
                    return;
                }
                let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                match session::open_direct(&env, &unwrap, &self.roster) {
                    Ok((_, Payload::PolicyUpdate { policy })) => {
                        // Each admin's browser has its own copy on the server: only the newest counts.
                        if !self.paths.note_policy_time(h.ts) {
                            tracing::warn!("ignored a policy older than the one in force");
                            return;
                        }
                        tracing::info!("policy updated");
                        let _ = self.paths.save_remote_policy(&policy);
                        self.publish_status().await;
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("bad policy envelope: {e}"),
                }
            }
            (Kind::Rpc, None) if sender.role == Role::Client => self.on_rpc(env).await,
            (Kind::Slot, None) if h.slot.as_deref() == Some("push") && sender.role == Role::Client && h.to.endpoints.contains(&self.me.id) => {
                let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                match session::open_direct(&env, &unwrap, &self.roster) {
                    Ok((from, Payload::PushSubscription { endpoint, p256dh, auth })) => {
                        if endpoint.is_empty() {
                            self.push_subs.remove(&from);
                        } else {
                            self.push_subs.insert(from, volery_push::Subscription { endpoint, p256dh, auth });
                        }
                        self.save_push_subs();
                    }
                    Ok(_) => {}
                    Err(e) => tracing::debug!("push subscription not for us: {e}"),
                }
            }
            _ => {}
        }
    }

    pub(crate) async fn open_session(&mut self, sid: Id, sess: Session, orchestrator: Option<Id>, opener: Id, payload: Payload) {
        self.sessions.insert(
            sid,
            Live {
                sess,
                orchestrator,
                pending: HashMap::new(),
                session_allow: HashSet::new(),
                task: None,
                state: "working",
                fleet_token: None,
                agent: String::new(),
                login_for: None,
                controls_seen: false,
                preparing: false,
                held: vec![],
                read_only: false,
                title: String::new(),
                asked: HashMap::new(),
                schedule: None,
                schedule_text: String::new(),
                schedule_since: 0,
                grant_expires: None,
                cwd: String::new(),
            },
        );

        let Payload::SessionOpen { agent, cwd, prompt, origin, task, workspace, start, read_only, title, .. } = payload else {
            self.end_with_error(sid, "This chat couldn't start: the device got an unexpected first message. Try starting it again.".into()).await;
            return;
        };
        let read_only = read_only.unwrap_or(false);
        if let Some(l) = self.sessions.get_mut(&sid) {
            l.read_only = read_only;
            l.title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| prompt.lines().next().unwrap_or("").chars().take(80).collect());
        }
        // Read-only and the deadline come from the person's signed approval, not the host's word.
        let granted = match (orchestrator, &origin) {
            (Some(host), Some(o)) => o.grant.as_ref().and_then(|g| volery_core::grant::verify(g, &self.roster, &o.task_id, &host, &self.me.id, now_s()).ok()),
            _ => None,
        };
        if let (Some(g), Some(l)) = (&granted, self.sessions.get_mut(&sid)) {
            l.grant_expires = Some(g.expires_at);
            l.read_only |= g.read_only == Some(true);
        }
        let policy = self.policy();
        // Chats only: a person's terminal is how they fix a busy machine, so it neither counts nor is limited.
        let active = self.sessions.iter().filter(|(id, l)| **id == sid || l.agent != crate::terminal::AGENT_ID).count() as u32;
        let is_terminal = agent == crate::terminal::AGENT_ID;
        let refuse = if orchestrator.is_some() && (!policy.orchestrator_may_start || origin.is_none()) {
            Some("This device's settings don't let the orchestrator start chats on it.".to_string())
        } else if orchestrator.is_some_and(|o| !self.roster.entry(&o).is_some_and(|e| e.orchestrator_host)) {
            Some("The device asking to start this chat isn't allowed to host tasks.".to_string())
        } else if let (Some(host), Some(o)) = (orchestrator, &origin) {
            // Don't take the host's word for which devices it may use (ADR 0005).
            match &o.grant {
                None => Some("The orchestrator didn't show that you approved this task (no signed task grant), so this device won't run it.".to_string()),
                Some(g) => volery_core::grant::verify(g, &self.roster, &o.task_id, &host, &self.me.id, now_s()).err().map(|e| format!("This device didn't accept the task's approval (task grant): {e}.")),
            }
        } else if !is_terminal && active > policy.max_sessions {
            Some(format!("This device runs at most {} chats at once. Stop one, then try again.", policy.max_sessions))
        } else if !is_terminal && !policy.allowed_agents.is_empty() && !policy.allowed_agents.contains(&agent) {
            Some(format!("This device's settings don't allow the agent {agent:?}."))
        } else {
            None
        };
        if let Some(r) = refuse {
            self.end_with_error(sid, r).await;
            return;
        }
        // A terminal: a login shell for a person at an admin browser, never the orchestrator.
        let terminal = agent == crate::terminal::AGENT_ID;
        if terminal && (orchestrator.is_some() || !self.roster.is_admin(&opener)) {
            self.end_with_error(sid, "Only an admin can open a terminal on a device.".into()).await;
            return;
        }
        // A terminal may run an agent's own sign-in instead of a shell.
        let login_for = prompt.strip_prefix("login:").filter(|_| terminal).map(str::to_owned);
        let login_cmd = login_for.as_ref().and_then(|a| self.agents.iter().find(|s| &s.id == a)).and_then(|s| s.login.clone());
        if login_for.is_some() && login_cmd.is_none() {
            self.end_with_error(sid, "This agent can't be signed in from the web app. Sign it in on the device itself.".into()).await;
            return;
        }
        let terminal_spec = terminal.then(|| AgentSpec { id: crate::terminal::AGENT_ID.into(), name: "Terminal".into(), command: login_cmd.unwrap_or_default(), login: None, status: None });
        if let Some(l) = self.sessions.get_mut(&sid) {
            l.agent = agent.clone();
            l.login_for = login_for;
            // A terminal (or sign-in) is never agent work: it doesn't make the device busy.
            if terminal {
                l.state = "idle";
            }
        }
        let Some(spec) = terminal_spec.or_else(|| self.agents.iter().find(|a| a.id == agent).cloned()) else {
            self.end_with_error(sid, format!("The agent {agent:?} isn't installed on this device.")).await;
            return;
        };
        if task.is_some() && !self.roster.entry(&self.me.id).is_some_and(|e| e.orchestrator_host) {
            self.end_with_error(sid, "This device isn't set up to host tasks. Turn that on for it in the web app first.".into()).await;
            return;
        }
        if terminal && origin.is_none() {
            let e = crate::activity::Entry { at: now_s(), session: hex(&sid), chat: "Terminal".into(), kind: "command".into(), summary: "Opened a terminal".into(), status: "completed".into(), detail: "by an admin from the app".into() };
            crate::activity::append(&self.paths.dir, &e);
        }
        let opening = Opening { spec, prompt, task, start, terminal };
        let cwd = match (&workspace, config::resolve_cwd(&cwd, &policy.allowed_cwds)) {
            // Continue in an existing workspace (its worktree lives in the state dir).
            (Some(w), _) if !w.id.is_empty() => match crate::workspaces::find(&w.id) {
                Some(ws) => {
                    crate::workspaces::add_session(&ws.id, &hex(&sid));
                    std::path::PathBuf::from(ws.path)
                }
                None => {
                    self.end_with_error(sid, "That workspace no longer exists.".into()).await;
                    return;
                }
            },
            // A new workspace: a worktree of the repository at `cwd` on its own
            // branch. Checking it out can take a while: not on this loop.
            (Some(w), Ok(repo)) => {
                if let Some(l) = self.sessions.get_mut(&sid) {
                    l.preparing = true;
                }
                self.persist_sessions();
                self.publish_sessions().await;
                let (ev, branch, base) = (self.ev_tx.clone(), w.branch.clone(), w.base.clone());
                tokio::spawn(async move {
                    let result = crate::workspaces::create(&repo, &branch, base.as_deref()).await;
                    let _ = ev.send(Ev::WorkspaceReady { sid, result, opening: Box::new(opening) });
                });
                return;
            }
            (_, Ok(c)) => c,
            // A folder inside a live workspace (its worktree lives in the state dir).
            (_, Err(_)) if crate::workspaces::containing(std::path::Path::new(&cwd)).is_some() => std::path::PathBuf::from(&cwd),
            (_, Err(e)) => {
                self.end_with_error(sid, e).await;
                return;
            }
        };
        self.start_agent(sid, opening, cwd).await;
    }

    async fn on_workspace_ready(&mut self, sid: Id, result: Result<crate::workspaces::Workspace, String>, opening: Opening) {
        let Some(l) = self.sessions.get_mut(&sid).filter(|l| l.preparing) else {
            return; // closed meanwhile
        };
        l.preparing = false;
        match result {
            Ok(ws) => {
                crate::workspaces::add_session(&ws.id, &hex(&sid));
                self.start_agent(sid, opening, std::path::PathBuf::from(ws.path)).await;
            }
            Err(e) => self.end_with_error(sid, format!("Couldn't create the workspace: {e}")).await,
        }
    }

    /// The request checked out and the folder is ready: start the agent.
    async fn start_agent(&mut self, sid: Id, opening: Opening, cwd: std::path::PathBuf) {
        let Opening { spec, mut prompt, task, start, terminal } = opening;
        let mcp = match (&task, &self.fleet_mcp) {
            (Some(spec), Some(f)) => {
                let Some(g) = &spec.grant else {
                    self.end_with_error(sid, "This task wasn't signed by your browser (no task grant), so this device won't run it.".into()).await;
                    return;
                };
                let mut spec = spec.clone();
                let now = now_s();
                let granted: Vec<_> = spec
                    .devices
                    .iter()
                    .filter(|d| volery_core::id_from_hex(&d.id).is_ok_and(|id| volery_core::grant::verify(g, &self.roster, &spec.task_id, &self.me.id, &id, now).is_ok()))
                    .cloned()
                    .collect();
                if granted.is_empty() {
                    self.end_with_error(sid, "Your approval for this task (task grant) doesn't include any devices, or it has expired. Start the task again.".into()).await;
                    return;
                }
                spec.devices = granted;
                prompt = format!("{}{prompt}", crate::fleet::orchestrator_preamble(&spec.devices));
                let token = ::hex::encode(volery_crypto::rng::random_array::<32>().unwrap_or_default());
                self.fleet_tokens.insert(token.clone(), sid);
                let servers = f(&token);
                if let Some(live) = self.sessions.get_mut(&sid) {
                    live.task = Some(crate::orchestrate::TaskState::new(spec));
                    live.fleet_token = Some(token);
                }
                servers
            }
            (Some(_), None) => {
                self.end_with_error(sid, "This device can't run tasks right now. Restart voleryd on it, then try again.".into()).await;
                return;
            }
            _ => vec![],
        };
        let Some(sd) = &self.sessiond else {
            self.end_with_error(sid, "The device can't start chats right now (its background process isn't running). Restart voleryd on the device.".into()).await;
            return;
        };
        if self.sessions.get(&sid).is_some_and(|l| l.read_only) && !sessiond::enforces_read_only() {
            self.end_with_error(sid, "This device is still finishing an update and can't hold a chat to read-only yet. Try again once its open chats have finished replying.".into()).await;
            return;
        }
        // A read-only task's planning chat starts in the agent's own default mode, not one picked in the form.
        let start = if self.sessions.get(&sid).is_some_and(|l| l.task.as_ref().is_some_and(|t| t.spec.read_only == Some(true))) {
            start.map(|mut s| {
                s.mode = None;
                s.config.retain(|(k, _)| k != "mode");
                s
            })
        } else {
            start
        };
        tracing::info!(session = %hex(&sid), agent = %spec.id, cwd = %cwd.display(), "session opened");
        // An empty first prompt (the browser sends a first message with images
        // as a follow-up prompt) starts the agent without a turn.
        let prompt = if terminal || prompt.is_empty() { None } else { Some(prompt) };
        let held = self.sessions.get_mut(&sid).map(|l| std::mem::take(&mut l.held)).unwrap_or_default();
        if prompt.is_none()
            && !held.iter().any(|m| matches!(m, ToSessiond::Prompt { .. }))
            && let Some(l) = self.sessions.get_mut(&sid)
        {
            l.state = "idle"; // no turn to run yet
        }
        let cwd_text = cwd.to_string_lossy().into_owned();
        sd.send(ToSessiond::Start { sid: hex(&sid), start: StartSpec { spec, cwd, prompt, mcp, resume: None, initial: start, probe: false, read_only: self.sessions.get(&sid).is_some_and(|l| l.read_only) } });
        for m in held {
            sd.send(m);
        }
        if let Some(l) = self.sessions.get_mut(&sid) {
            l.cwd = cwd_text;
        }
        self.persist_sessions();
        self.publish_sessions().await;
    }

    async fn end_with_error(&mut self, sid: Id, message: String) {
        tracing::warn!(session = %hex(&sid), "{message}");
        if self.sessions.get(&sid).is_some_and(|l| l.schedule.is_some()) {
            self.finish_schedule(sid, Some(message.clone())).await;
        }
        self.record(&sid, Payload::Error { message: message.clone() }).await;
        self.record(&sid, Payload::SessionEnd { summary: Some(message) }).await;
        self.sessions.remove(&sid);
        self.fleet_tokens.retain(|_, s| *s != sid);
        self.persist_sessions();
        self.publish_sessions().await;
    }

    /// A command for one session's agent. While its workspace is still being
    /// created sessiond doesn't know the session: the command waits for the start.
    fn send_to_session(&mut self, sid: &Id, m: ToSessiond) {
        match self.sessions.get_mut(sid).filter(|l| l.preparing) {
            Some(l) => l.held.push(m),
            None => self.send_sessiond(m),
        }
    }

    fn send_sessiond(&mut self, m: ToSessiond) {
        match &self.sessiond {
            Some(sd) => sd.send(m),
            None => {
                tracing::warn!("session supervisor not connected; the command waits until it is back");
                if self.sessiond_backlog.len() < 1000 {
                    self.sessiond_backlog.push(m);
                }
            }
        }
    }

    pub(crate) async fn on_session_payload(&mut self, sid: Id, role: Role, from: Id, payload: Payload) {
        let sh = hex(&sid);
        match payload {
            Payload::Prompt { text, images } => {
                // A task's host may only drive this chat while the person's approval lasts.
                if role == Role::Device && self.sessions.get(&sid).is_some_and(|l| l.orchestrator.is_some() && l.grant_expires.is_some_and(|e| now_s() >= e)) {
                    self.record(&sid, Payload::Error { message: "The task's time limit has passed, so this device didn't take another message from it.".into() }).await;
                    return;
                }
                if let Some(l) = self.sessions.get_mut(&sid) {
                    l.state = "working";
                }
                self.send_to_session(&sid, ToSessiond::Prompt { sid: sh, text, images });
                self.publish_sessions().await;
            }
            Payload::Cancel => self.send_to_session(&sid, ToSessiond::Cancel { sid: sh }),
            // A terminal is an admin's shell: every browser holds the chat's key, so check who typed.
            Payload::TerminalInput { data } if role == Role::Client && self.roster.is_admin(&from) => {
                use base64::Engine;
                if let Ok(data) = base64::engine::general_purpose::STANDARD.decode(data) {
                    self.send_sessiond(ToSessiond::TerminalInput { sid: sh, data });
                }
            }
            Payload::TerminalResize { cols, rows, attach } if role == Role::Client && self.roster.is_admin(&from) => self.send_sessiond(ToSessiond::TerminalResize { sid: sh, cols, rows, attach }),
            // Agent controls: from a person's browser only.
            // A read-only chat keeps its mode (another could let the agent change things without asking).
            Payload::SetMode { .. } if role == Role::Client && self.sessions.get(&sid).is_some_and(|l| l.read_only || l.task.as_ref().is_some_and(|t| t.spec.read_only == Some(true))) => {}
            Payload::SetConfigOption { config_id, .. } if role == Role::Client && config_id == "mode" && self.sessions.get(&sid).is_some_and(|l| l.task.as_ref().is_some_and(|t| t.spec.read_only == Some(true))) => {}
            Payload::SetMode { mode_id } if role == Role::Client => self.send_to_session(&sid, ToSessiond::SetMode { sid: sh, mode_id }),
            Payload::SetConfigOption { config_id, value } if role == Role::Client => self.send_to_session(&sid, ToSessiond::SetConfig { sid: sh, config_id, value }),
            Payload::SessionClose => {
                if self.sessions.get(&sid).is_some_and(|l| l.preparing) {
                    // Its agent never started: nothing to stop in sessiond.
                    self.record(&sid, Payload::SessionEnd { summary: Some("closed".into()) }).await;
                    self.sessions.remove(&sid);
                    self.persist_sessions();
                    self.publish_sessions().await;
                } else {
                    self.send_sessiond(ToSessiond::Close { sid: sh });
                }
            }
            Payload::PermissionResponse { request_id, decision, scope } => {
                // Only a person's browser can approve. Never the orchestrator.
                if role != Role::Client {
                    tracing::warn!("permission response from non-client {} ignored", hex(&from));
                    return;
                }
                let Some(live) = self.sessions.get_mut(&sid) else { return };
                let Some(p) = live.pending.remove(&request_id) else { return };
                let allow = decision == Decision::Allow;
                let mut until = "";
                if allow && scope != Scope::Once {
                    // Only this exact command/path, never the whole tool kind.
                    live.session_allow.insert(p.allow_key.clone());
                    until = " for this session";
                }
                if allow && scope == Scope::Always {
                    // Outlives the chat, like the device's policy: admins only, never for a task's chats.
                    let kind = p.allow_key.split('\u{0}').next().unwrap_or_default();
                    if self.roster.is_admin(&from) && live.orchestrator.is_none() {
                        match crate::allowlist::add(&self.paths.dir, kind, &p.always) {
                            Ok(()) => until = ", always",
                            Err(e) => tracing::warn!("always allow: {e}"),
                        }
                    }
                }
                self.send_sessiond(ToSessiond::Permission { sid: sh, ask_id: request_id.clone(), allow });
                let reason = format!("{} by you{}", if allow { "approved" } else { "denied" }, until);
                self.record(&sid, Payload::PermissionResolved { request_id, decision, reason }).await;
                self.persist_sessions();
                self.publish_sessions().await;
            }
            _ => {}
        }
    }

    async fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Sessiond(FromSessiond::Event { seq, sid, ev }) => {
                self.unacked = Some(self.unacked.map_or(seq, |u| u.max(seq)));
                if let Ok(id) = volery_core::id_from_hex(&sid) {
                    self.on_sess_event(id, ev).await;
                }
                self.flush().await;
            }
            Ev::Sessiond(FromSessiond::Running { sids, open_asks }) => {
                // Sessions we know about that the supervisor doesn't: gone for good.
                let alive: HashSet<String> = sids.into_iter().collect();
                let known = std::mem::take(&mut self.known_at_hello);
                let lost: Vec<Id> = self.sessions.keys().filter(|id| known.contains(*id) && !alive.contains(&hex(id))).copied().collect();
                for id in lost {
                    if self.sessions.get(&id).is_some_and(|l| l.schedule.is_some()) {
                        self.finish_schedule(id, Some("lost when the device restarted".into())).await;
                    }
                    self.record(&id, Payload::SessionEnd { summary: Some("lost when the device restarted".into()) }).await;
                    self.sessions.remove(&id);
                    self.fleet_tokens.retain(|_, s| *s != id);
                }
                for (id, l) in self.sessions.iter_mut().filter(|(id, _)| known.contains(*id)) {
                    let h = hex(id);
                    l.pending.retain(|rid, _| open_asks.iter().any(|(s, a)| s == &h && a == rid));
                }
                // Sessions the supervisor runs that nobody here knows (a model
                // probe from before a restart, a session ended meanwhile): stop them.
                for s in &alive {
                    let ours = volery_core::id_from_hex(s).is_ok_and(|id| self.sessions.contains_key(&id) || self.probes.contains_key(&id));
                    if !ours {
                        tracing::info!(session = %s, "stopping a session nobody uses any more");
                        self.send_sessiond(ToSessiond::Close { sid: s.clone() });
                    }
                }
                self.persist_sessions();
                self.publish_sessions().await;
            }
            Ev::Sessiond(FromSessiond::Disconnected) => {
                tracing::warn!("the session supervisor went away; reconnecting");
                // The run loop reconnects (restarting it) before the next event.
            }
            Ev::WorkspaceReady { sid, result, opening } => self.on_workspace_ready(sid, result, *opening).await,
            Ev::RpcDone { to, id, result, redetect } => self.rpc_reply(to, id, result, redetect).await,
            // Restarts from the tick loop, once no agent is in the middle of a reply.
            Ev::Updated => {
                tracing::info!("update installed; voleryd restarts as soon as no agent is replying");
                self.restart_for_update = true;
            }
            Ev::SignedIn(m) => {
                if m != self.signed_in {
                    self.signed_in = m;
                    self.publish_status().await;
                }
            }
            Ev::Fleet { req, reply } => match self.on_fleet(req).await {
                crate::orchestrate::FleetReply::Now(v) => {
                    let _ = reply.send(v);
                }
                crate::orchestrate::FleetReply::Wait(w) => {
                    self.waiters.push(w.with_reply(reply));
                    self.check_waiters();
                }
            },
        }
    }

    async fn on_sess_event(&mut self, sid: Id, ev: SessEvent) {
        if self.probes.contains_key(&sid) {
            self.on_probe_event(sid, ev).await;
            return;
        }
        if !self.sessions.contains_key(&sid) {
            return;
        }
        // Learn the agent's models and modes for the new-chat form.
        if let SessEvent::Record { payload: Payload::SessionControls { modes, config_options, .. } } = &ev
            && let Some(l) = self.sessions.get_mut(&sid)
        {
            let (agent, first) = (l.agent.clone(), !l.controls_seen);
            l.controls_seen = true;
            self.learn_caps(&agent, modes.as_ref(), config_options.as_ref(), first).await;
        }
        match ev {
            SessEvent::Started { agent_name, .. } => tracing::debug!(session = %hex(&sid), ?agent_name, "agent ready"),
            SessEvent::Failed { error } => {
                let what = if self.sessions.get(&sid).is_some_and(|l| l.agent == crate::terminal::AGENT_ID) { "The terminal" } else { "The agent" };
                self.end_with_error(sid, format!("{what} couldn't start: {error}")).await
            }
            SessEvent::Live { updates } => self.live(&sid, Payload::AgentUpdate { updates }).await,
            SessEvent::Record { payload } => {
                self.record(&sid, payload).await;
                if self.sessions.get(&sid).is_some_and(|l| l.sess.sent_since_rekey() >= REKEY_EVERY) {
                    self.rotate(&sid).await;
                }
            }
            SessEvent::Permission { ask_id, tool_call } => self.on_permission(sid, ask_id, tool_call).await,
            SessEvent::PermissionGone { ask_ids, reason } => {
                let gone: Vec<String> = match self.sessions.get_mut(&sid) {
                    Some(l) => ask_ids.into_iter().filter(|a| l.pending.remove(a).is_some()).collect(),
                    None => vec![],
                };
                self.resolve_gone(sid, gone, &reason).await;
            }
            SessEvent::TurnEnd { stop, queued } => {
                // A person's chat finished a turn: let them know (not for
                // orchestrated children, nor while queued messages keep it going).
                if stop == "end_turn" && queued == 0 && self.sessions.get(&sid).is_some_and(|l| l.orchestrator.is_none() && l.schedule.is_none()) {
                    let (title, url) = (format!("{}: reply ready", self.device_name()), self.session_url(&sid));
                    self.notify(&title, "The agent finished and is waiting for you.", &url, &format!("r{}", &hex(&sid)[..12]), false).await;
                }
                // The agent can't be waiting for an answer once its turn is over.
                let gone: Vec<String> = self.sessions.get_mut(&sid).map(|l| l.pending.drain().map(|(k, _)| k).collect()).unwrap_or_default();
                self.resolve_gone(sid, gone, "the turn ended").await;
                let failed = (stop != "end_turn").then(|| format!("the agent stopped: {}", stop.replace('_', " ")));
                self.record(&sid, Payload::TurnEnd { stop_reason: stop }).await;
                if let Some(l) = self.sessions.get_mut(&sid) {
                    l.state = if queued > 0 { "working" } else { "idle" };
                }
                self.rotate(&sid).await;
                self.publish_sessions().await;
                // A scheduled check: its first turn is its answer.
                if queued == 0 && self.sessions.get(&sid).is_some_and(|l| l.schedule.is_some()) {
                    self.finish_schedule(sid, failed).await;
                    self.send_sessiond(ToSessiond::Close { sid: hex(&sid) });
                }
            }
            SessEvent::Ended { reason } => {
                if self.sessions.get(&sid).is_some_and(|l| l.schedule.is_some()) {
                    self.finish_schedule(sid, Some(reason.clone())).await;
                }
                // A sign-in terminal finished: check whether it worked.
                if self.sessions.get(&sid).is_some_and(|l| l.login_for.is_some()) {
                    self.refresh_sign_in();
                }
                self.record(&sid, Payload::SessionEnd { summary: Some(reason) }).await;
                self.sessions.remove(&sid);
                self.fleet_tokens.retain(|_, s| *s != sid);
                self.end_children_of(sid, "the task's orchestrator session ended").await;
                self.persist_sessions();
                self.publish_sessions().await;
            }
        }
    }

    async fn on_permission(&mut self, sid: Id, ask_id: String, raw: Value) {
        let policy = self.policy();
        let home = crate::config::user_home();
        let Some(live) = self.sessions.get_mut(&sid) else { return };
        let mut kind = raw.get("kind").and_then(Value::as_str).unwrap_or("other").to_owned();
        // A request that carries a command runs it, whatever the agent calls it.
        if matches!(kind.as_str(), "read" | "search" | "think" | "fetch") && raw.pointer("/rawInput/command").is_some_and(|c| !c.is_null()) {
            kind = "execute".into();
        }
        let summary = summary_of(&raw);
        let matched = match_text(&raw, &summary);
        let always = if live.cwd.is_empty() { matched.clone() } else { format!("{matched}  (in {})", live.cwd) };
        let orchestrated = live.orchestrator.is_some();
        let fleet_tool = live.task.is_some() && crate::fleet::is_fleet_tool(&raw);
        // A read-only chat may look and nothing else, whatever the policy says. That
        // includes the planning chat of a read-only task, apart from its task tools.
        // A scheduled check runs with nobody watching, so it doesn't fetch either.
        let read_only = live.read_only || (live.task.as_ref().is_some_and(|t| t.spec.read_only == Some(true)) && !fleet_tool);
        let looks_only = matches!(kind.as_str(), "read" | "search" | "think") || (kind == "fetch" && live.schedule.is_none());
        if read_only && !looks_only {
            let tool = raw.get("title").and_then(Value::as_str).unwrap_or("Tool").to_owned();
            let risk = risk_for(&kind, &summary);
            self.send_sessiond(ToSessiond::Permission { sid: hex(&sid), ask_id: ask_id.clone(), allow: false });
            self.record(&sid, Payload::PermissionRequest { request_id: ask_id.clone(), tool, summary, args: raw, risk, orchestrated }).await;
            self.record(&sid, Payload::PermissionResolved { request_id: ask_id, decision: Decision::Deny, reason: "this chat is read-only".into() }).await;
            return;
        }
        let default = if orchestrated { policy.orchestrated_permission } else { policy.default_permission };
        let dangerous = crate::danger::is_dangerous(&raw, &home.to_string_lossy());
        // Order matters: explicit policy allows, then "deny without asking"
        // (which overrides earlier session approvals), then session approvals.
        // In a task, only what looks dangerous waits for a person, and the
        // orchestrator's own tools never do: the task's grant covers them.
        let fine_in_task = fleet_tool || (orchestrated && default == PermissionDefault::Ask && !policy.orchestrated_ask_all && !dangerous);
        // An always-allowed kind doesn't cover what looks dangerous (`rm -rf`, `sudo`):
        // that still asks, unless the policy is "allow without asking".
        let kind_allowed = policy.auto_allow_kinds.contains(&kind) && (matches!(kind.as_str(), "read" | "search" | "think") || !dangerous);
        let auto = if kind_allowed || fine_in_task {
            Some((true, String::new()))
        } else if default == PermissionDefault::Deny {
            Some((false, "denied by device policy".to_string()))
        } else if live.session_allow.contains(&allow_key(&kind, &matched)) || default == PermissionDefault::Allow || (!orchestrated && crate::allowlist::contains(&self.paths.dir, &kind, &always)) {
            Some((true, String::new()))
        } else {
            None
        };
        let tool = raw.get("title").and_then(Value::as_str).unwrap_or("Tool").to_owned();
        let risk = risk_for(&kind, &summary);
        if auto.is_none() {
            // Approvals wait for a person; a timeout applies only if the policy sets one.
            let t = policy.approval_timeout_secs;
            let deadline = (t > 0 && t < u32::MAX).then(|| now_s() + u64::from(t));
            // "Waiting" is shown while anything is pending; the state stays "working".
            live.pending.insert(ask_id.clone(), PendingAsk { allow_key: allow_key(&kind, &matched), always, summary: summary.clone(), tool: tool.clone(), risk, orchestrated, deadline });
        }
        let sh = hex(&sid);
        match auto {
            // Allowed: the tool call itself already shows in the chat.
            Some((true, _)) => self.send_sessiond(ToSessiond::Permission { sid: sh, ask_id, allow: true }),
            Some((false, reason)) => {
                self.send_sessiond(ToSessiond::Permission { sid: sh, ask_id: ask_id.clone(), allow: false });
                self.record(&sid, Payload::PermissionRequest { request_id: ask_id.clone(), tool, summary, args: raw, risk, orchestrated }).await;
                self.record(&sid, Payload::PermissionResolved { request_id: ask_id, decision: Decision::Deny, reason }).await;
            }
            None => {
                self.record(&sid, Payload::PermissionRequest { request_id: ask_id, tool, summary: summary.clone(), args: raw, risk, orchestrated }).await;
                self.persist_sessions();
                self.publish_sessions().await;
                let (title, url) = (format!("{} needs your approval", self.device_name()), self.session_url(&sid));
                self.notify(&title, &summary, &url, &format!("a{}", &hex(&sid)[..12]), true).await;
            }
        }
    }

    /// Approval questions the agent withdrew: closed as denied, with why.
    async fn resolve_gone(&mut self, sid: Id, mut ids: Vec<String>, reason: &str) {
        if ids.is_empty() {
            return;
        }
        ids.sort();
        for request_id in ids {
            self.record(&sid, Payload::PermissionResolved { request_id, decision: Decision::Deny, reason: format!("no longer needed: {reason}") }).await;
        }
        self.persist_sessions();
        self.publish_sessions().await;
    }

    async fn expire_permissions(&mut self) {
        let now = now_s();
        let mut expired = vec![];
        for (sid, live) in self.sessions.iter_mut() {
            let ids: Vec<String> = live.pending.iter().filter(|(_, p)| p.deadline.is_some_and(|d| d <= now)).map(|(k, _)| k.clone()).collect();
            for id in ids {
                live.pending.remove(&id);
                expired.push((*sid, id));
            }
        }
        if expired.is_empty() {
            return;
        }
        for (sid, request_id) in expired {
            self.send_sessiond(ToSessiond::Permission { sid: hex(&sid), ask_id: request_id.clone(), allow: false });
            self.record(&sid, Payload::PermissionResolved { request_id, decision: Decision::Deny, reason: "no answer in time, denied".into() }).await;
        }
        self.persist_sessions();
        self.publish_sessions().await;
    }
}

/// Scheduled checks (see `schedules.rs`): started here, on this device, in a read-only chat.
impl Daemon {
    /// Starts every check that's due, and ends one that has run too long.
    pub(crate) async fn run_due_schedules(&mut self) {
        let now = now_s();
        let stuck: Vec<Id> = self.sessions.iter().filter(|(_, l)| l.schedule.is_some() && l.schedule_since > 0 && now >= l.schedule_since + CHECK_LIMIT_SECS).map(|(id, _)| *id).collect();
        for sid in stuck {
            self.finish_schedule(sid, Some(format!("it was still running after {} minutes", CHECK_LIMIT_SECS / 60))).await;
            self.send_sessiond(ToSessiond::Close { sid: hex(&sid) });
        }
        // Checks run read-only, which waits for an update to finish.
        if !sessiond::enforces_read_only() {
            return;
        }
        let offset = crate::schedules::local_offset();
        let checks = match crate::schedules::load_checked(&self.paths.dir) {
            Ok(c) => {
                self.checks_file_warned = false;
                c
            }
            Err(why) => {
                // Said once, not every minute.
                if !self.checks_file_warned {
                    self.checks_file_warned = true;
                    tracing::error!("{why}");
                    let url = format!("/device/{}/settings", hex(&self.me.id));
                    let title = format!("{}: scheduled checks have stopped", self.device_name());
                    self.notify(&title, &why, &url, "checksfile", true).await;
                }
                return;
            }
        };
        for s in checks {
            let Some(since) = crate::schedules::due_since(&s, now, offset) else { continue };
            if self.check_running(&s.id) {
                continue;
            }
            // Every chat slot taken: try again each minute, and say so if it lasts an
            // hour from when this device first could have run it.
            let entry = self.checks_due.entry(s.id.clone()).or_insert((since, now.max(since)));
            if entry.0 != since {
                *entry = (since, now.max(since));
            }
            let waiting_since = entry.1;
            if self.chats_open() >= self.policy().max_sessions && now < waiting_since + 3600 {
                continue;
            }
            self.checks_due.remove(&s.id);
            if let Err(e) = self.run_schedule(&s.id).await {
                tracing::warn!(schedule = %s.id, "scheduled check didn't start: {e}");
            }
        }
    }

    fn check_running(&self, id: &str) -> bool {
        self.sessions.values().any(|l| l.schedule.as_deref() == Some(id))
    }

    fn chats_open(&self) -> u32 {
        self.sessions.values().filter(|l| l.agent != crate::terminal::AGENT_ID).count() as u32
    }

    /// Records a check that never got going, and tells people.
    async fn check_didnt_run(&mut self, id: &str, name: &str, why: &str, chat: Option<Id>) {
        crate::schedules::finished(&self.paths.dir, id, now_s(), "failed", why, &chat.map(|c| hex(&c)).unwrap_or_default());
        let url = chat.map_or_else(|| format!("/device/{}/settings", hex(&self.me.id)), |c| self.session_url(&c));
        let title = format!("{}: {name} didn't run", self.device_name());
        self.notify(&title, why, &url, &format!("c{}", id.chars().take(12).collect::<String>()), true).await;
        self.publish_status().await;
    }

    /// Starts one check now; returns its chat (hex).
    pub(crate) async fn run_schedule(&mut self, id: &str) -> Result<String, String> {
        let s = crate::schedules::load_checked(&self.paths.dir)?.into_iter().find(|s| s.id == id).ok_or("That scheduled check doesn't exist any more.")?;
        if self.check_running(id) {
            return Err("This check is already running.".into());
        }
        crate::schedules::started(&self.paths.dir, id, now_s());
        let agents = self.agent_list();
        // The agent the check names, and no other (it may not be one that should run unattended);
        // none named: the device's first agent that's signed in.
        let agent = if s.agent.is_empty() {
            agents.iter().find(|a| a.id != "volery-orchestrator" && a.signed_in != Some(false)).map(|a| a.id.clone()).ok_or_else(|| "No agent on this device is signed in to run the check.".to_owned())
        } else {
            agents.iter().find(|a| a.id == s.agent).map(|a| a.id.clone()).ok_or_else(|| format!("The agent {:?} isn't on this device any more.", s.agent))
        };
        let agent = match agent {
            Ok(a) => a,
            Err(why) => {
                self.check_didnt_run(id, &s.name, &why, None).await;
                return Err(why);
            }
        };
        let facts = crate::config::facts().await;
        let cid = volery_core::new_id().map_err(|e| e.to_string())?;
        let mut sess = Session::create(self.account, cid, Recipients::endpoint_and_clients(self.me.id)).map_err(|e| e.to_string())?;
        let open = Payload::SessionOpen {
            agent,
            cwd: String::new(),
            title: Some(s.name.clone()),
            prompt: format!("{}{facts}{}", s.prompt, crate::schedules::STATUS_ASK),
            origin: None,
            task: None,
            workspace: None,
            start: None,
            read_only: Some(true),
            schedule: Some(s.name.clone()),
        };
        let targets = session::targets(&self.roster, &[self.me.id]).map_err(|e| e.to_string())?;
        let env = sess.seal_open(&self.me, &open, &targets).map_err(|e| e.to_string())?;
        self.outbox.push_back(env);
        self.flush().await;
        // The server doesn't send a device its own messages: open it here.
        self.open_session(cid, sess, None, self.me.id, open).await;
        match self.sessions.get_mut(&cid) {
            Some(l) => {
                l.schedule = Some(s.id.clone());
                l.schedule_since = now_s();
            }
            None => {
                let why = "The check couldn't start; its chat says why (often: the device is already running as many chats as it allows).".to_owned();
                self.check_didnt_run(id, &s.name, &why, Some(cid)).await;
                return Err(why);
            }
        }
        self.persist_sessions();
        tracing::info!(check = %s.name, session = %hex(&cid), "scheduled check started");
        Ok(hex(&cid))
    }

    /// A check's chat answered, or ended without answering (`failed` says why):
    /// note the result and tell people if there's something to tell.
    async fn finish_schedule(&mut self, sid: Id, failed: Option<String>) {
        let Some(l) = self.sessions.get_mut(&sid) else { return };
        let Some(id) = l.schedule.take() else { return };
        let text = std::mem::take(&mut l.schedule_text);
        let name = l.title.clone();
        let (result, summary) = match &failed {
            Some(reason) => ("failed", format!("The check didn't finish: {reason}").chars().take(300).collect::<String>()),
            None => crate::schedules::result_of(&text),
        };
        crate::schedules::finished(&self.paths.dir, &id, now_s(), result, &summary, &hex(&sid));
        let only_problems = crate::schedules::load(&self.paths.dir).iter().find(|s| s.id == id).is_none_or(|s| s.only_problems);
        if result != "ok" || !only_problems {
            let device = self.device_name();
            let title = match result {
                "ok" => format!("{device}: {name} is fine"),
                "problem" => format!("{device}: {name} found something"),
                "failed" => format!("{device}: {name} didn't run"),
                _ => format!("{device}: {name} couldn't tell if all is well"),
            };
            let url = self.session_url(&sid);
            self.notify(&title, &summary, &url, &format!("c{}", &hex(&sid)[..12]), result != "ok").await;
        }
        self.publish_status().await;
    }
}

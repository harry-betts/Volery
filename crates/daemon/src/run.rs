//! The daemon's main loop: stay connected, open sessions, bridge them to
//! agents, enforce policy and permissions (DESIGN.md §5.3, §9).

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use agent_client_protocol_schema::v1::{McpServer, RequestPermissionOutcome, RequestPermissionRequest, SessionId};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use volery_core::{
    keys::Identity,
    session::{self, Received, Session, Unwrapper, WrapTarget},
};
use volery_net::Connection;
use volery_protocol::{
    Envelope, Id, Kind, Payload, Recipients,
    payload::{Decision, DevicePolicy, PermissionDefault, Risk, Scope, TaskOrigin},
    roster::{Role, Roster, SignedRoster},
    wire::{Push, Request},
};

use crate::{
    acp::{self, Agent, AgentEvent},
    config::{self, AgentSpec, Paths, State},
};

/// Agent updates are batched into one envelope per this interval (DESIGN.md §6.5).
const BATCH: Duration = Duration::from_millis(250);
const BATCH_BYTES: usize = 16 * 1024;
/// Rotate a session's key after this many envelopes from us.
const REKEY_EVERY: u32 = 1000;

enum Cmd {
    Prompt(String),
    Cancel,
    Close,
}

pub(crate) enum Ev {
    Started { sid: Id, agent_name: Option<String> },
    Failed { sid: Id, error: String },
    Updates { sid: Id, updates: Vec<Value> },
    Permission { sid: Id, request: Box<RequestPermissionRequest>, raw: Value, reply: oneshot::Sender<RequestPermissionOutcome> },
    TurnEnd { sid: Id, stop: String },
    Ended { sid: Id, reason: String },
    /// A fleet tool call from an orchestrator session's MCP helper.
    Fleet { req: Value, reply: oneshot::Sender<Value> },
}

struct PendingAsk {
    reply: oneshot::Sender<RequestPermissionOutcome>,
    request: Box<RequestPermissionRequest>,
    /// What "allow for this session" remembers: the exact tool kind + command/path.
    allow_key: String,
    deadline: Instant,
}

fn allow_key(kind: &str, summary: &str) -> String {
    format!("{kind}\u{0}{summary}")
}

pub(crate) struct Live {
    pub(crate) sess: Session,
    cmd: mpsc::UnboundedSender<Cmd>,
    /// Orchestrator host that opened this session, if any.
    pub(crate) orchestrator: Option<Id>,
    pending: HashMap<String, PendingAsk>,
    session_allow: HashSet<String>,
    next_request: u64,
    /// Set when this session is a task's orchestrator.
    pub(crate) task: Option<crate::orchestrate::TaskState>,
}

pub(crate) struct Daemon {
    pub(crate) paths: Paths,
    pub(crate) state: State,
    pub(crate) account: Id,
    pub(crate) me: Identity,
    pub(crate) chain: Vec<SignedRoster>,
    pub(crate) roster: Roster,
    pub(crate) conn: Option<Connection>,
    pub(crate) outbox: VecDeque<Envelope>,
    pub(crate) sessions: HashMap<Id, Live>,
    pub(crate) agents: Vec<AgentSpec>,
    pub(crate) ev_tx: mpsc::UnboundedSender<Ev>,
    /// Sessions this host started on other devices for its orchestrator sessions.
    pub(crate) children: HashMap<Id, crate::orchestrate::Child>,
    pub(crate) waiters: Vec<crate::orchestrate::Waiter>,
    /// Device info last stored in history (without load), to avoid repeats.
    last_info: Option<String>,
    /// Fleet MCP access tokens → orchestrator session (never on a command line).
    pub(crate) fleet_tokens: HashMap<String, Id>,
    /// Extra MCP servers offered to orchestrator sessions (M4).
    pub fleet_mcp: Option<crate::fleet::McpProvider>,
}

fn hex(id: &Id) -> String {
    volery_core::id_hex(id)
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

fn summary_of(raw: &Value) -> String {
    raw.pointer("/rawInput/command")
        .and_then(|c| if let Some(a) = c.as_array() { Some(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")) } else { c.as_str().map(str::to_owned) })
        .or_else(|| raw.pointer("/rawInput/path").or_else(|| raw.pointer("/rawInput/file_path")).and_then(Value::as_str).map(str::to_owned))
        .or_else(|| raw.get("title").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "tool use".into())
}

impl Daemon {
    pub fn load(paths: Paths) -> Result<(Self, mpsc::UnboundedReceiver<Ev>), String> {
        let state = paths.state().ok_or("not joined yet — run `voleryd join <code>` first")?;
        let me = paths.identity().ok_or("identity missing — re-join this device")?;
        let chain = paths.roster_chain().ok_or("roster missing — re-join this device")?;
        let fpr: [u8; 32] = ::hex::decode(&state.ark_fpr).ok().and_then(|v| v.try_into().ok()).ok_or("bad state.json")?;
        let roster = verify_any(&chain, &fpr).map_err(|e| format!("stored roster invalid: {e}"))?;
        let account = volery_core::id_from_hex(&state.account).map_err(|e| e.to_string())?;
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let agents = config::detect_agents(&paths);
        Ok((
            Self {
                paths,
                state,
                account,
                me,
                chain,
                roster,
                conn: None,
                outbox: VecDeque::new(),
                sessions: HashMap::new(),
                agents,
                ev_tx,
                children: HashMap::new(),
                last_info: None,
                fleet_tokens: HashMap::new(),
                waiters: Vec::new(),
                fleet_mcp: None,
            },
            ev_rx,
        ))
    }

    pub fn events(&self) -> mpsc::UnboundedSender<Ev> {
        self.ev_tx.clone()
    }


    fn policy(&self) -> DevicePolicy {
        self.paths.remote_policy().restrict(&self.paths.local_policy())
    }

    fn targets(&self, extra: &[Id]) -> Vec<WrapTarget> {
        session::targets(&self.roster, extra).unwrap_or_default()
    }

    pub(crate) async fn flush(&mut self) {
        let Some(conn) = self.conn.clone() else { return };
        while let Some(env) = self.outbox.pop_front() {
            if let Err(e) = conn.request(Request::Send { env: env.clone() }).await {
                tracing::warn!("send failed, will retry after reconnect: {e}");
                self.outbox.push_front(env);
                if !conn.is_open() {
                    self.conn = None;
                }
                return;
            }
        }
    }

    async fn send_in(&mut self, sid: &Id, payload: Payload) {
        let me = &self.me;
        let Some(live) = self.sessions.get_mut(sid) else { return };
        match live.sess.seal(me, &payload) {
            Ok(env) => self.outbox.push_back(env),
            Err(e) => tracing::error!("seal failed: {e}"),
        }
        if live.sess.sent_since_rekey() >= REKEY_EVERY {
            let extra: Vec<Id> = live.orchestrator.into_iter().collect();
            let targets = session::targets(&self.roster, &extra).unwrap_or_default();
            let live = self.sessions.get_mut(sid).expect("present");
            match live.sess.rekey(&self.me, &targets) {
                Ok(env) => {
                    self.outbox.push_back(env);
                    live.sess.forget_old_keys();
                }
                Err(e) => tracing::error!("rekey failed: {e}"),
            }
        }
        self.flush().await;
    }

    /// Sends device info. Stored in history only when something other than the
    /// load figures changed; otherwise it's ephemeral (online browsers only).
    async fn send_device_info(&mut self) {
        let mut p = Payload::DeviceInfo {
            hostname: config::hostname(),
            os: config::os_name(),
            agents: config::agent_infos(&self.agents),
            version: env!("CARGO_PKG_VERSION").into(),
            load: None,
            policy: self.policy(),
        };
        let fingerprint = serde_json::to_string(&p).unwrap_or_default();
        let changed = self.last_info.as_deref() != Some(fingerprint.as_str());
        if let Payload::DeviceInfo { load, .. } = &mut p {
            *load = config::load();
        }
        let to = if changed { Recipients::clients() } else { Recipients::clients_ephemeral() };
        if changed {
            self.last_info = Some(fingerprint);
        }
        match session::seal_direct(self.account, &self.me, to, Kind::Direct, &self.targets(&[]), &p) {
            Ok(env) => self.outbox.push_back(env),
            Err(e) => tracing::error!("device info: {e}"),
        }
        self.flush().await;
    }

    /// Connects and authenticates; on success returns the push stream.
    async fn connect(&mut self) -> Result<mpsc::UnboundedReceiver<Push>, String> {
        let (conn, rx) = Connection::connect(&self.state.server).await.map_err(|e| e.to_string())?;
        conn.authenticate(self.account, &self.me).await.map_err(|e| e.to_string())?;
        // Catch up on roster changes made while we were away.
        if let Ok(volery_protocol::wire::Response::Roster { chain }) = conn.request(Request::GetRoster).await {
            self.adopt_chain(chain);
        }
        self.conn = Some(conn);
        self.send_device_info().await;
        self.report_lost_sessions().await;
        Ok(rx)
    }

    fn save_live_sessions(&self) {
        let ids: Vec<String> = self.sessions.keys().map(hex).collect();
        let _ = self.paths.write_secret("sessions.json", &serde_json::to_vec(&ids).unwrap_or_default());
    }

    /// Sessions that were running when the daemon last stopped can't continue
    /// (their agent processes are gone). Tell browsers once, so they stop showing them as live.
    async fn report_lost_sessions(&mut self) {
        let path = self.paths.dir.join("sessions.json");
        let Ok(b) = std::fs::read(&path) else { return };
        let lost: Vec<String> = serde_json::from_slice::<Vec<String>>(&b)
            .unwrap_or_default()
            .into_iter()
            .filter(|h| volery_core::id_from_hex(h).is_ok_and(|id| !self.sessions.contains_key(&id)))
            .collect();
        if lost.is_empty() {
            return;
        }
        let p = Payload::SessionsEnded { sessions: lost, reason: "the device's daemon restarted".into() };
        match session::seal_direct(self.account, &self.me, Recipients::clients(), Kind::Direct, &self.targets(&[]), &p) {
            Ok(env) => {
                self.outbox.push_back(env);
                self.flush().await;
                self.save_live_sessions();
            }
            Err(e) => tracing::error!("sessions-ended notice: {e}"),
        }
    }

    fn adopt_chain(&mut self, chain: Vec<SignedRoster>) {
        let fpr = self.ark_fpr();
        match verify_any(&chain, &fpr) {
            Ok(r) if r.version >= self.roster.version => {
                self.roster = r;
                self.chain = chain;
                let _ = self.paths.save_roster_chain(&self.chain);
                self.check_revoked();
            }
            Ok(_) => tracing::warn!("server offered an older roster; keeping ours"),
            Err(e) => tracing::error!("server offered an invalid roster chain: {e}"),
        }
    }

    fn ark_fpr(&self) -> [u8; 32] {
        ::hex::decode(&self.state.ark_fpr).ok().and_then(|v| v.try_into().ok()).unwrap_or([0; 32])
    }

    fn check_revoked(&self) {
        if self.roster.entry(&self.me.id).is_none() {
            tracing::error!("this device was removed from the account; deleting its keys and stopping");
            let _ = std::fs::remove_file(self.paths.dir.join("identity.cbor"));
            let _ = std::fs::remove_file(self.paths.dir.join("state.json"));
            std::process::exit(0);
        }
    }

    pub async fn run(mut self, mut ev_rx: mpsc::UnboundedReceiver<Ev>) {
        let mut push_rx: Option<mpsc::UnboundedReceiver<Push>> = None;
        let mut backoff = Duration::from_secs(1);
        let mut reconnect_at = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut info_tick = tokio::time::interval(Duration::from_secs(60));

        tracing::info!(device = %hex(&self.me.id), server = %self.state.server, agents = ?self.agents.iter().map(|a| &a.id).collect::<Vec<_>>(), "voleryd running");
        loop {
            if push_rx.is_none() && Instant::now() >= reconnect_at {
                match self.connect().await {
                    Ok(rx) => {
                        tracing::info!("connected");
                        push_rx = Some(rx);
                        backoff = Duration::from_secs(1);
                    }
                    Err(e) if e.contains("revoked") || e.contains("unknown account") => {
                        tracing::error!("the server says this device is no longer part of the account ({e}). Re-add it from the web app. Stopping.");
                        std::process::exit(3);
                    }
                    Err(e) => {
                        tracing::warn!("connect failed: {e}; retrying in {}s", backoff.as_secs());
                        reconnect_at = Instant::now() + backoff;
                        backoff = (backoff * 2).min(Duration::from_secs(60));
                    }
                }
            }
            tokio::select! {
                p = async { match push_rx.as_mut() { Some(r) => r.recv().await, None => std::future::pending().await } } => match p {
                    Some(p) => self.on_push(p).await,
                    None => {
                        tracing::warn!("disconnected");
                        push_rx = None;
                        self.conn = None;
                        reconnect_at = Instant::now() + Duration::from_secs(1);
                    }
                },
                Some(ev) = ev_rx.recv() => self.on_event(ev).await,
                _ = tick.tick() => { self.expire_permissions().await; self.enforce_task_limits().await; self.check_waiters(); }
                _ = info_tick.tick() => if self.conn.is_some() { self.send_device_info().await },
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("stopping");
                    for live in self.sessions.values() { let _ = live.cmd.send(Cmd::Close); }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    return;
                }
            }
        }
    }

    async fn on_push(&mut self, p: Push) {
        match p {
            Push::Deliver { cursor, env } => {
                self.on_envelope(env).await;
                if let Some(c) = &self.conn {
                    let _ = c.request(Request::Ack { cursor }).await;
                }
            }
            Push::Roster { roster } => {
                let prev = self.chain.last().cloned();
                match prev.map(|p| roster.verify_successor(&p, &self.roster)) {
                    Some(Ok(r)) => {
                        self.roster = r;
                        self.chain.push(roster);
                        let _ = self.paths.save_roster_chain(&self.chain);
                        self.check_revoked();
                    }
                    _ => {
                        // Out of step: fetch the whole chain and verify it.
                        if let Some(c) = &self.conn
                            && let Ok(volery_protocol::wire::Response::Roster { chain }) = c.request(Request::GetRoster).await
                        {
                            self.adopt_chain(chain);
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
                    Ok((sess, payload)) => self.open_session(sid, sess, orchestrator, payload).await,
                    Err(e) => tracing::warn!("could not join session {}: {e}", hex(&sid)),
                }
            }
            (_, Some(sid)) => {
                if self.children.contains_key(&sid) {
                    self.on_child_envelope(sid, &env, sender.role).await;
                    return;
                }
                let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                let Some(live) = self.sessions.get_mut(&sid) else {
                    tracing::debug!("message for unknown session {} (ended or from before a restart)", hex(&sid));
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
                self.on_session_payload(sid, sender.role, h.from, payload).await;
            }
            (Kind::Policy, None) => {
                if sender.role != Role::Client {
                    tracing::warn!("policy from a non-client ignored");
                    return;
                }
                let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
                match session::open_direct(&env, &unwrap, &self.roster) {
                    Ok((_, Payload::PolicyUpdate { policy })) => {
                        tracing::info!("policy updated");
                        let _ = self.paths.save_remote_policy(&policy);
                        self.send_device_info().await;
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("bad policy envelope: {e}"),
                }
            }
            _ => {}
        }
    }

    async fn open_session(&mut self, sid: Id, sess: Session, orchestrator: Option<Id>, payload: Payload) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        self.sessions.insert(sid, Live { sess, cmd: cmd_tx, orchestrator, pending: HashMap::new(), session_allow: HashSet::new(), next_request: 1, task: None });
        self.save_live_sessions();

        let Payload::SessionOpen { agent, cwd, prompt, origin, task, .. } = payload else {
            self.end_with_error(sid, "first message was not a session request".into()).await;
            return;
        };
        let policy = self.policy();
        let active = self.sessions.len() as u32;
        let refuse = if orchestrator.is_some() && (!policy.orchestrator_may_start || origin.is_none()) {
            Some("this device doesn't allow the orchestrator to start sessions".to_string())
        } else if orchestrator.is_some() && !self.roster.entry(&orchestrator.unwrap()).is_some_and(|e| e.orchestrator_host) {
            Some("that device isn't this account's orchestrator host".to_string())
        } else if let (Some(host), Some(o)) = (orchestrator, &origin) {
            // Don't take the host's word for which devices it may use: check the
            // person's signed grant ourselves (ADR 0005).
            match &o.grant {
                None => Some("the orchestrator didn't present a signed task grant".to_string()),
                Some(g) => volery_core::grant::verify(g, &self.roster, &o.task_id, &host, &self.me.id, volery_core::now_ms() / 1000)
                    .err()
                    .map(|e| format!("task grant rejected: {e}")),
            }
        } else if active > policy.max_sessions {
            Some(format!("this device allows at most {} concurrent sessions", policy.max_sessions))
        } else if !policy.allowed_agents.is_empty() && !policy.allowed_agents.contains(&agent) {
            Some(format!("agent {agent:?} is not allowed on this device"))
        } else {
            None
        };
        if let Some(r) = refuse {
            self.end_with_error(sid, r).await;
            return;
        }
        let Some(spec) = self.agents.iter().find(|a| a.id == agent).cloned() else {
            self.end_with_error(sid, format!("agent {agent:?} isn't installed on this device")).await;
            return;
        };
        let cwd = match config::resolve_cwd(&cwd, &policy.allowed_cwds) {
            Ok(c) => c,
            Err(e) => {
                self.end_with_error(sid, e).await;
                return;
            }
        };
        let mut prompt = prompt;
        if task.is_some() && !self.roster.entry(&self.me.id).is_some_and(|e| e.orchestrator_host) {
            self.end_with_error(sid, "this device isn't the account's orchestrator host — set it in the web app first".into()).await;
            return;
        }
        let mcp = match (&task, &self.fleet_mcp) {
            (Some(spec), Some(f)) => {
                // The host checks the grant too, and only offers devices it covers.
                let Some(g) = &spec.grant else {
                    self.end_with_error(sid, "this task has no signed grant from your browser".into()).await;
                    return;
                };
                let now = volery_core::now_ms() / 1000;
                let mut spec = spec.clone();
                let mut granted = vec![];
                for d in &spec.devices {
                    if let Ok(id) = volery_core::id_from_hex(&d.id)
                        && volery_core::grant::verify(g, &self.roster, &spec.task_id, &self.me.id, &id, now).is_ok()
                    {
                        granted.push(d.clone());
                    }
                }
                if granted.is_empty() {
                    self.end_with_error(sid, "the task grant doesn't cover any devices (or has expired)".into()).await;
                    return;
                }
                spec.devices = granted;
                prompt = format!("{}{prompt}", crate::fleet::orchestrator_preamble(&spec.devices));
                if let Some(live) = self.sessions.get_mut(&sid) {
                    live.task = Some(crate::orchestrate::TaskState::new(spec));
                }
                let token = ::hex::encode(volery_crypto::rng::random_array::<32>().unwrap_or_default());
                self.fleet_tokens.insert(token.clone(), sid);
                f(&token)
            }
            (Some(_), None) => {
                self.end_with_error(sid, "orchestration is unavailable on this device".into()).await;
                return;
            }
            _ => vec![],
        };
        let _ = origin as Option<TaskOrigin>;
        tracing::info!(session = %hex(&sid), agent = %spec.id, cwd = %cwd.display(), "session opened");
        tokio::spawn(agent_task(sid, spec, cwd, prompt, mcp, cmd_rx, self.ev_tx.clone()));
    }

    async fn end_with_error(&mut self, sid: Id, message: String) {
        tracing::warn!(session = %hex(&sid), "{message}");
        self.send_in(&sid, Payload::Error { message: message.clone() }).await;
        self.send_in(&sid, Payload::SessionEnd { summary: Some(message) }).await;
        self.sessions.remove(&sid);
        self.save_live_sessions();
    }

    async fn on_session_payload(&mut self, sid: Id, role: Role, from: Id, payload: Payload) {
        let Some(live) = self.sessions.get_mut(&sid) else { return };
        match payload {
            Payload::Prompt { text } => {
                let _ = live.cmd.send(Cmd::Prompt(text));
            }
            Payload::Cancel => {
                let _ = live.cmd.send(Cmd::Cancel);
            }
            Payload::SessionClose => {
                let _ = live.cmd.send(Cmd::Close);
            }
            Payload::PermissionResponse { request_id, decision, scope } => {
                // DESIGN.md §9: only a person's client can approve. Never the orchestrator.
                if role != Role::Client {
                    tracing::warn!("permission response from non-client {} ignored", hex(&from));
                    return;
                }
                let Some(p) = live.pending.remove(&request_id) else { return };
                let allow = decision == Decision::Allow;
                if allow && scope == Scope::Session {
                    // Only this exact command/path, never the whole tool kind.
                    live.session_allow.insert(p.allow_key.clone());
                }
                let _ = p.reply.send(acp::choose(&p.request, allow));
                let who = self.roster.entry(&from).map(|_| "you").unwrap_or("a client");
                let reason = format!("{} by {who}{}", if allow { "approved" } else { "denied" }, if allow && scope == Scope::Session { " for this session" } else { "" });
                self.send_in(&sid, Payload::PermissionResolved { request_id, decision, reason }).await;
            }
            _ => {}
        }
    }

    async fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Started { sid, agent_name } => tracing::debug!(session = %hex(&sid), ?agent_name, "agent ready"),
            Ev::Failed { sid, error } => self.end_with_error(sid, format!("agent failed to start: {error}")).await,
            Ev::Updates { sid, updates } => self.send_in(&sid, Payload::AgentUpdate { updates }).await,
            Ev::TurnEnd { sid, stop } => self.send_in(&sid, Payload::TurnEnd { stop_reason: stop }).await,
            Ev::Ended { sid, reason } => {
                self.send_in(&sid, Payload::SessionEnd { summary: Some(reason) }).await;
                if let Some(live) = self.sessions.remove(&sid) {
                    for (_, p) in live.pending {
                        let _ = p.reply.send(RequestPermissionOutcome::Cancelled);
                    }
                }
                self.fleet_tokens.retain(|_, s| *s != sid);
                self.end_children_of(sid, "the task's orchestrator session ended").await;
                self.save_live_sessions();
            }
            Ev::Permission { sid, request, raw, reply } => self.on_permission(sid, request, raw, reply).await,
            Ev::Fleet { req, reply } => {
                let resp = self.on_fleet(req).await;
                match resp {
                    crate::orchestrate::FleetReply::Now(v) => {
                        let _ = reply.send(v);
                    }
                    crate::orchestrate::FleetReply::Wait(w) => {
                        self.waiters.push(w.with_reply(reply));
                        self.check_waiters();
                    }
                }
            }
        }
    }

    async fn on_permission(&mut self, sid: Id, request: Box<RequestPermissionRequest>, raw: Value, reply: oneshot::Sender<RequestPermissionOutcome>) {
        let policy = self.policy();
        let Some(live) = self.sessions.get_mut(&sid) else {
            let _ = reply.send(RequestPermissionOutcome::Cancelled);
            return;
        };
        let kind = raw.get("kind").and_then(Value::as_str).unwrap_or("other").to_owned();
        let summary = summary_of(&raw);
        let orchestrated = live.orchestrator.is_some();
        let default = if orchestrated { policy.orchestrated_permission } else { policy.default_permission };
        let request_id = format!("p{}", live.next_request);
        live.next_request += 1;

        // Order matters: explicit policy allows, then policy "deny without asking"
        // (which also overrides earlier session approvals), then session approvals.
        let auto = if policy.auto_allow_kinds.contains(&kind) {
            Some((true, format!("allowed by device policy ({kind})")))
        } else if default == PermissionDefault::Deny {
            Some((false, "denied by device policy".into()))
        } else if live.session_allow.contains(&allow_key(&kind, &summary)) {
            Some((true, "allowed for this session".into()))
        } else if default == PermissionDefault::Allow {
            Some((true, "allowed by device policy".into()))
        } else {
            None
        };
        let tool = raw.get("title").and_then(Value::as_str).unwrap_or("Tool").to_owned();
        match auto {
            Some((true, _)) => {
                // Allowed by policy: the tool call itself already shows in the chat.
                let _ = reply.send(acp::choose(&request, true));
            }
            Some((false, reason)) => {
                let _ = reply.send(acp::choose(&request, false));
                self.send_in(&sid, Payload::PermissionRequest { request_id: request_id.clone(), tool, summary, args: raw, risk: risk_for(&kind, ""), orchestrated }).await;
                self.send_in(&sid, Payload::PermissionResolved { request_id, decision: Decision::Deny, reason }).await;
            }
            None => {
                let risk = risk_for(&kind, &summary);
                let deadline = Instant::now() + Duration::from_secs(u64::from(policy.approval_timeout_secs).min(7 * 24 * 3600));
                live.pending.insert(request_id.clone(), PendingAsk { reply, request, allow_key: allow_key(&kind, &summary), deadline });
                self.send_in(&sid, Payload::PermissionRequest { request_id, tool, summary, args: raw, risk, orchestrated }).await;
            }
        }
    }

    async fn expire_permissions(&mut self) {
        let now = Instant::now();
        let mut expired = vec![];
        for (sid, live) in self.sessions.iter_mut() {
            let ids: Vec<String> = live.pending.iter().filter(|(_, p)| p.deadline <= now).map(|(k, _)| k.clone()).collect();
            for id in ids {
                if let Some(p) = live.pending.remove(&id) {
                    let _ = p.reply.send(acp::choose(&p.request, false));
                    expired.push((*sid, id));
                }
            }
        }
        for (sid, request_id) in expired {
            self.send_in(&sid, Payload::PermissionResolved { request_id, decision: Decision::Deny, reason: "no answer in time, denied".into() }).await;
        }
    }
}

/// Verifies a whole roster chain against the pinned ARK fingerprint.
fn verify_any(chain: &[SignedRoster], fpr: &[u8; 32]) -> Result<Roster, volery_protocol::Error> {
    SignedRoster::verify_chain(chain, Some(fpr))
}

async fn agent_task(sid: Id, spec: AgentSpec, cwd: PathBuf, first: String, mcp: Vec<McpServer>, mut cmd_rx: mpsc::UnboundedReceiver<Cmd>, ev: mpsc::UnboundedSender<Ev>) {
    let (aev_tx, mut aev_rx) = mpsc::unbounded_channel::<AgentEvent>();
    let agent = match Agent::spawn(&spec.command, &cwd, aev_tx) {
        Ok(a) => Arc::new(a),
        Err(e) => {
            let _ = ev.send(Ev::Failed { sid, error: format!("{}: {e}", spec.command.join(" ")) });
            return;
        }
    };
    let acp_sid: SessionId = match agent.start_session(&cwd, mcp).await {
        Ok((s, name)) => {
            let _ = ev.send(Ev::Started { sid, agent_name: name });
            s
        }
        Err(e) => {
            let _ = ev.send(Ev::Failed { sid, error: e });
            agent.kill().await;
            return;
        }
    };

    let (turn_tx, mut turn_rx) = mpsc::unbounded_channel::<Result<String, String>>();
    let mut queue: VecDeque<String> = VecDeque::from([first]);
    let mut busy = false;
    let mut buf: Vec<Value> = vec![];
    let mut buf_bytes = 0usize;
    let mut flush = tokio::time::interval(BATCH);

    let start_turn = |text: String, agent: Arc<Agent>, acp_sid: SessionId, tx: mpsc::UnboundedSender<Result<String, String>>| {
        tokio::spawn(async move {
            let _ = tx.send(agent.prompt(&acp_sid, &text).await);
        });
    };
    let flush_buf = |buf: &mut Vec<Value>, bytes: &mut usize| {
        if !buf.is_empty() {
            let _ = ev.send(Ev::Updates { sid, updates: std::mem::take(buf) });
            *bytes = 0;
        }
    };

    loop {
        if !busy && let Some(text) = queue.pop_front() {
            busy = true;
            start_turn(text, agent.clone(), acp_sid.clone(), turn_tx.clone());
        }
        tokio::select! {
            c = cmd_rx.recv() => match c {
                Some(Cmd::Prompt(t)) => queue.push_back(t),
                Some(Cmd::Cancel) => { queue.clear(); let _ = agent.cancel(&acp_sid).await; }
                Some(Cmd::Close) | None => {
                    flush_buf(&mut buf, &mut buf_bytes);
                    agent.kill().await;
                    let _ = ev.send(Ev::Ended { sid, reason: "closed".into() });
                    return;
                }
            },
            a = aev_rx.recv() => match a {
                Some(AgentEvent::Update(u)) => {
                    buf_bytes += u.to_string().len();
                    buf.push(u);
                    if buf_bytes >= BATCH_BYTES { flush_buf(&mut buf, &mut buf_bytes); }
                }
                Some(AgentEvent::Permission { request, raw_tool_call, reply }) => {
                    flush_buf(&mut buf, &mut buf_bytes);
                    let _ = ev.send(Ev::Permission { sid, request, raw: raw_tool_call, reply });
                }
                Some(AgentEvent::Exited(why)) => {
                    flush_buf(&mut buf, &mut buf_bytes);
                    let _ = ev.send(Ev::Ended { sid, reason: why });
                    return;
                }
                None => {
                    flush_buf(&mut buf, &mut buf_bytes);
                    let _ = ev.send(Ev::Ended { sid, reason: "agent stopped".into() });
                    return;
                }
            },
            Some(r) = turn_rx.recv() => {
                busy = false;
                flush_buf(&mut buf, &mut buf_bytes);
                let stop = match r {
                    Ok(s) => s,
                    Err(e) => { let _ = ev.send(Ev::Updates { sid, updates: vec![serde_json::json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": format!("\n\n[voleryd] agent error: {e}")}})] }); "error".into() }
                };
                let _ = ev.send(Ev::TurnEnd { sid, stop });
            }
            _ = flush.tick() => flush_buf(&mut buf, &mut buf_bytes),
        }
    }
}

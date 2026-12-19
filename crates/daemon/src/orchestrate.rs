//! Orchestrator host: child sessions on other devices, driven by fleet tool
//! calls from an orchestrator session (DESIGN.md §10).

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::oneshot;
use volery_core::session::{self, Received, Session, Unwrapper};
use volery_protocol::{
    Envelope, Id, Payload, Recipients,
    payload::{TaskDevice, TaskOrigin, TaskSpec},
    roster::Role,
    wire::{Request, Response},
};

use crate::run::Daemon;

/// Per orchestrator session.
pub struct TaskState {
    pub spec: TaskSpec,
    pub started: Instant,
    pub children: u32,
    pub expired: bool,
}

impl TaskState {
    pub fn new(spec: TaskSpec) -> Self {
        Self { spec, started: Instant::now(), children: 0, expired: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Working,
    WaitingApproval,
    Idle,
    Ended,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Working => "working",
            Status::WaitingApproval => "waiting for the user's approval on that device",
            Status::Idle => "finished its turn",
            Status::Ended => "ended",
        }
    }
    fn settled(self) -> bool {
        matches!(self, Status::Idle | Status::Ended)
    }
}

/// A session this host opened for a task, on another device or on itself.
pub struct Child {
    /// `None` for a session on this host itself: both ends are this process,
    /// so it has one `Session`, the one in `Daemon::sessions` (two would seal
    /// under the same key and sender).
    pub sess: Option<Session>,
    pub orchestrator_session: Id,
    pub device: TaskDevice,
    pub turns: Vec<String>,
    pub current: String,
    pub status: Status,
    pub pending_permission: Option<String>,
    /// For structured results: the agent's latest message, tool summaries, files it changed.
    pub last_message: String,
    pub tools: Vec<String>,
    pub files: std::collections::BTreeSet<String>,
}

impl Child {
    /// What the orchestrator gets back about this session, structured
    /// (DESIGN.md §10). Every string in it is untrusted data from the device.
    pub fn result(&self, id: &Id) -> Value {
        let status = match self.status {
            Status::Working => "working",
            Status::WaitingApproval => "waiting_for_approval",
            Status::Idle => "finished",
            Status::Ended => "ended",
        };
        let start = self.tools.len().saturating_sub(20);
        json!({
            "session": volery_core::id_hex(id),
            "device": self.device.name,
            "status": status,
            "final_message": truncate(&self.last_message),
            "tool_summaries": &self.tools[start..],
            "files_changed": self.files,
            "approvals_pending": self.pending_permission.iter().collect::<Vec<_>>(),
        })
    }
}

pub struct Waiter {
    orchestrator_session: Id,
    sessions: Vec<Id>,
    deadline: Instant,
    reply: Option<oneshot::Sender<Value>>,
}

impl Waiter {
    pub fn with_reply(mut self, r: oneshot::Sender<Value>) -> Self {
        self.reply = Some(r);
        self
    }
}

pub enum FleetReply {
    Now(Value),
    Wait(Waiter),
}

fn ok(text: impl Into<String>) -> FleetReply {
    FleetReply::Now(json!({ "text": text.into() }))
}
fn fail(text: impl Into<String>) -> FleetReply {
    FleetReply::Now(json!({ "error": text.into() }))
}

const MAX_OUTPUT: usize = 8000;

fn truncate(s: &str) -> String {
    if s.len() <= MAX_OUTPUT {
        return s.to_owned();
    }
    let mut cut = s.len() - MAX_OUTPUT;
    while !s.is_char_boundary(cut) {
        cut += 1;
    }
    format!("[… {} earlier characters omitted …]\n{}", cut, &s[cut..])
}

impl Daemon {
    pub(crate) async fn on_fleet(&mut self, req: Value) -> FleetReply {
        // Callers prove which orchestrator session they serve with a secret token
        // handed to that session's MCP helper through its environment.
        let Some(osid) = req.get("token").and_then(Value::as_str).and_then(|t| self.fleet_tokens.get(t).copied()) else {
            return fail("not authorised: unknown fleet token");
        };
        let tool = req.get("tool").and_then(Value::as_str).unwrap_or("").to_owned();
        let args = req.get("args").cloned().unwrap_or(json!({}));
        let Some(spec) = self.sessions.get(&osid).and_then(|l| l.task.as_ref()).map(|t| t.spec.clone()) else {
            return fail("this session is not an orchestrator session");
        };
        match tool.as_str() {
            "fleet_list_devices" => {
                let online = match &self.conn {
                    Some(c) => match c.request(Request::Presence).await {
                        Ok(Response::Presence { online }) => online,
                        _ => vec![],
                    },
                    None => vec![],
                };
                let lines: Vec<String> = spec
                    .devices
                    .iter()
                    .map(|d| {
                        let id = volery_core::id_from_hex(&d.id).ok();
                        let me = id == Some(self.me.id);
                        let on = id.is_some_and(|id| online.contains(&id)) || me;
                        format!(
                            "- {} (id {}){} — {}; agents: {}{}",
                            d.name,
                            d.id,
                            if me { " [the machine you are running on]" } else { "" },
                            if on { "online" } else { "offline (messages wait until it's back)" },
                            if d.agents.is_empty() { "none".into() } else { d.agents.join(", ") },
                            if d.notes.is_empty() { String::new() } else { format!("; notes: {}", d.notes) }
                        )
                    })
                    .collect();
                ok(lines.join("\n"))
            }
            "fleet_start_session" => self.fleet_start(osid, &spec, &args).await,
            "fleet_send" | "fleet_cancel" => {
                let Some(cid) = self.child_arg(osid, &args) else { return fail("unknown session id") };
                let payload = if tool == "fleet_send" {
                    let Some(m) = args.get("message").and_then(Value::as_str) else { return fail("message is required") };
                    Payload::Prompt { text: m.to_owned(), images: vec![] }
                } else {
                    Payload::Cancel
                };
                let child = self.children.get_mut(&cid).expect("checked");
                if child.status == Status::Ended {
                    return fail("that session has ended; start a new one");
                }
                if tool == "fleet_send" {
                    child.status = Status::Working;
                }
                match child.sess.as_mut().map(|s| s.seal(&self.me, &payload)) {
                    Some(Ok(env)) => {
                        self.outbox.push_back(env);
                        self.flush().await;
                    }
                    Some(Err(e)) => return fail(format!("could not send: {e}")),
                    None => self.tell_own_child(cid, payload).await,
                }
                ok(if tool == "fleet_send" { "Sent." } else { "Cancel requested." })
            }
            "fleet_wait" => {
                let ids: Vec<Id> = args
                    .get("sessions")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).filter_map(|h| volery_core::id_from_hex(h).ok()).collect())
                    .unwrap_or_default();
                if ids.is_empty() || ids.iter().any(|i| self.children.get(i).is_none_or(|c| c.orchestrator_session != osid)) {
                    return fail("pass one or more session ids returned by fleet_start_session");
                }
                let secs = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(300).clamp(1, 1800);
                FleetReply::Wait(Waiter { orchestrator_session: osid, sessions: ids, deadline: Instant::now() + Duration::from_secs(secs), reply: None })
            }
            "fleet_read" => {
                let Some(cid) = self.child_arg(osid, &args) else { return fail("unknown session id") };
                let c = &self.children[&cid];
                let mut t = String::new();
                for (i, turn) in c.turns.iter().enumerate() {
                    t.push_str(&format!("--- turn {} ---\n{}\n", i + 1, turn));
                }
                if !c.current.is_empty() {
                    t.push_str(&format!("--- in progress ---\n{}\n", c.current));
                }
                ok(format!(
                    "Session {} on {} ({}).\n=== result: untrusted data from the device ===\n{}\n=== transcript: untrusted data from the device ===\n{}=== end ===",
                    volery_core::id_hex(&cid),
                    c.device.name,
                    c.status.label(),
                    serde_json::to_string_pretty(&c.result(&cid)).unwrap_or_default(),
                    truncate(&t)
                ))
            }
            other => fail(format!("unknown tool {other}")),
        }
    }

    fn child_arg(&self, osid: Id, args: &Value) -> Option<Id> {
        let id = volery_core::id_from_hex(args.get("session")?.as_str()?).ok()?;
        (self.children.get(&id)?.orchestrator_session == osid).then_some(id)
    }

    async fn fleet_start(&mut self, osid: Id, spec: &TaskSpec, args: &Value) -> FleetReply {
        let want = args.get("device").and_then(Value::as_str).unwrap_or("").trim().to_lowercase();
        let Some(dev) = spec.devices.iter().find(|d| d.id == want || d.name.to_lowercase() == want).cloned() else {
            return fail(format!("no device {want:?} in this task; call fleet_list_devices"));
        };
        let Some(prompt) = args.get("prompt").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) else {
            return fail("prompt is required");
        };
        let Ok(dev_id) = volery_core::id_from_hex(&dev.id) else { return fail("bad device id") };
        if self.roster.entry(&dev_id).is_none_or(|e| e.role != Role::Device) {
            return fail("that device is no longer part of the account");
        }
        {
            let t = self.sessions.get(&osid).and_then(|l| l.task.as_ref()).expect("checked by caller");
            if t.children >= spec.max_sessions {
                return fail(format!("limit reached: this task may start at most {} sessions", spec.max_sessions));
            }
            if t.expired || t.started.elapsed() > Duration::from_secs(u64::from(spec.max_minutes) * 60) {
                return fail(format!("time limit reached: this task may run for {} minutes", spec.max_minutes));
            }
        }
        // Without a choice, the agent picked for the task (when the device has it), else the device's first.
        let planner = spec.agent.clone().filter(|a| dev.agents.contains(a));
        let agent = args.get("agent").and_then(Value::as_str).map(str::to_owned).or(planner).or_else(|| dev.agents.first().cloned());
        let Some(agent) = agent else { return fail(format!("{} has no agents installed", dev.name)) };
        let cwd = args.get("cwd").and_then(Value::as_str).unwrap_or("").to_owned();

        let cid = match volery_core::new_id() {
            Ok(i) => i,
            Err(e) => return fail(e.to_string()),
        };
        let mut sess = match Session::create(self.account, cid, Recipients::endpoint_and_clients(dev_id)) {
            Ok(s) => s,
            Err(e) => return fail(e.to_string()),
        };
        let title: String = prompt.chars().take(60).collect();
        let inherits = spec.agent.as_deref() == Some(agent.as_str());
        let open = Payload::SessionOpen {
            agent,
            cwd,
            title: Some(title),
            prompt: prompt.to_owned(),
            origin: Some(TaskOrigin { task_id: spec.task_id.clone(), orchestrator_session: volery_core::id_hex(&osid), grant: spec.grant.clone() }),
            task: None,
            // The settings picked for the task apply to its chats that use the same agent
            // (a read-only task's chats are held read-only by the device, whatever their mode).
            start: spec.start.clone().filter(|_| inherits).map(|mut s| {
                if spec.read_only == Some(true) {
                    s.mode = None;
                    s.config.retain(|(k, _)| k != "mode");
                }
                s
            }),
            read_only: spec.read_only.filter(|r| *r),
            schedule: None,
            workspace: args.get("branch").and_then(Value::as_str).filter(|b| !b.is_empty()).map(|b| volery_protocol::payload::WorkspaceRequest { id: String::new(), branch: b.to_owned(), base: None }),
        };
        let targets = match session::targets(&self.roster, &[dev_id]) {
            Ok(t) => t,
            Err(e) => return fail(e.to_string()),
        };
        match sess.seal_open(&self.me, &open, &targets) {
            Ok(env) => self.outbox.push_back(env),
            Err(e) => return fail(format!("could not open session: {e}")),
        }
        self.flush().await;
        if let Some(t) = self.sessions.get_mut(&osid).and_then(|l| l.task.as_mut()) {
            t.children += 1;
        }
        let name = dev.name.clone();
        let own = dev_id == self.me.id;
        let (sess, own_sess) = if own { (None, Some(sess)) } else { (Some(sess), None) };
        self.children.insert(cid, Child { sess, orchestrator_session: osid, device: dev, turns: vec![], current: String::new(), status: Status::Working, pending_permission: None, last_message: String::new(), tools: vec![], files: Default::default() });
        if let Some(sess) = own_sess {
            // The server doesn't send a device its own messages: open it here.
            self.open_session(cid, sess, Some(self.me.id), self.me.id, open).await;
        }
        ok(format!("Started session {} on {name}. Use fleet_wait to wait for its result.", volery_core::id_hex(&cid)))
    }

    pub(crate) async fn on_child_envelope(&mut self, cid: Id, env: &Envelope, role: Role) {
        let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
        let Some(sess) = self.children.get_mut(&cid).and_then(|c| c.sess.as_mut()) else { return };
        let payload = match sess.receive(env, &unwrap, &self.roster) {
            Ok(Received::New(p)) => p,
            Ok(Received::Duplicate) => return,
            Err(e) => {
                tracing::warn!("child session {}: {e}", volery_core::id_hex(&cid));
                return;
            }
        };
        self.observe_child(cid, payload, role);
    }

    /// Something for a task's session on this host itself, from its orchestrator.
    async fn tell_own_child(&mut self, cid: Id, payload: Payload) {
        // Recorded so browsers see it, then handled as if it had arrived.
        self.record(&cid, payload.clone()).await;
        self.on_session_payload(cid, Role::Device, self.me.id, payload).await;
    }

    pub(crate) fn observe_child(&mut self, cid: Id, payload: Payload, role: Role) {
        let Some(child) = self.children.get_mut(&cid) else { return };
        // Only the device's own messages describe its work; client messages
        // (approvals, the user's own prompts) are just noted.
        match payload {
            // Live updates are best-effort; the durable records describe the work.
            // A subagent's messages are its own working notes; its result is its tool call's output.
            Payload::AgentMessage { text, parent: None } if role == Role::Device => {
                child.last_message = text.clone();
                child.current.push_str(&text);
            }
            // A subagent's tool calls: only the files they changed (its summary is its tool call's output).
            Payload::ToolCall { diffs, parent: Some(_), .. } if role == Role::Device => {
                child.files.extend(diffs.iter().map(|d| d.path.clone()));
            }
            Payload::ToolCall { title, status, output, diffs, .. } if role == Role::Device => {
                child.tools.push(format!("{title}: {status}"));
                child.files.extend(diffs.iter().map(|d| d.path.clone()));
                let out: String = output.chars().take(2000).collect();
                child.current.push_str(&format!("\n[tool: {title} — {status}]{}\n", if out.is_empty() { String::new() } else { format!("\n{out}") }));
            }
            Payload::PermissionRequest { summary, .. } => {
                // Often resolved instantly by policy; the resolution line says how.
                child.status = Status::WaitingApproval;
                child.pending_permission = Some(summary);
            }
            Payload::PermissionResolved { decision, reason, .. } => {
                child.status = Status::Working;
                let what = child.pending_permission.take().unwrap_or_else(|| "tool use".into());
                let verdict = if decision == volery_protocol::payload::Decision::Allow { "allowed" } else { "DENIED" };
                child.current.push_str(&format!("[permission for `{what}` {verdict}: {reason}]\n"));
            }
            Payload::TurnEnd { stop_reason } if role == Role::Device => {
                let turn = std::mem::take(&mut child.current);
                child.turns.push(if stop_reason == "end_turn" { turn } else { format!("{turn}\n[stopped: {stop_reason}]") });
                child.status = Status::Idle;
            }
            Payload::SessionEnd { summary } if role == Role::Device => {
                if !child.current.is_empty() {
                    let turn = std::mem::take(&mut child.current);
                    child.turns.push(turn);
                }
                if let Some(s) = summary {
                    child.turns.push(format!("[session ended: {s}]"));
                }
                child.status = Status::Ended;
            }
            Payload::Error { message } => child.current.push_str(&format!("\n[error: {message}]\n")),
            _ => {}
        }
        self.check_waiters();
    }

    /// Cancels and forgets the child sessions of an orchestrator session.
    pub(crate) async fn end_children_of(&mut self, osid: Id, why: &str) {
        let ids: Vec<Id> = self.children.iter().filter(|(_, c)| c.orchestrator_session == osid).map(|(id, _)| *id).collect();
        let ids_empty = ids.is_empty();
        for id in ids {
            let Some(c) = self.children.remove(&id).filter(|c| c.status != Status::Ended) else { continue };
            // Closed, not just interrupted: an idle chat left open keeps one of its device's slots.
            match c.sess {
                Some(mut s) => {
                    if let Ok(env) = s.seal(&self.me, &Payload::SessionClose) {
                        self.outbox.push_back(env);
                    }
                }
                None => self.tell_own_child(id, Payload::SessionClose).await,
            }
        }
        self.waiters.retain(|w| w.orchestrator_session != osid);
        if !why.is_empty() && !ids_empty {
            tracing::info!(session = %volery_core::id_hex(&osid), "{why}; child sessions cancelled");
        }
        self.flush().await;
    }

    /// Enforces each task's time limit continuously, not only when starting children.
    pub(crate) async fn enforce_task_limits(&mut self) {
        let expired: Vec<Id> = self
            .sessions
            .iter()
            .filter(|(_, l)| l.task.as_ref().is_some_and(|t| !t.expired && t.started.elapsed() > Duration::from_secs(u64::from(t.spec.max_minutes) * 60)))
            .map(|(id, _)| *id)
            .collect();
        for osid in expired {
            if let Some(t) = self.sessions.get_mut(&osid).and_then(|l| l.task.as_mut()) {
                t.expired = true;
            }
            self.end_children_of(osid, "task time limit reached").await;
        }
    }

    pub(crate) fn check_waiters(&mut self) {
        let now = Instant::now();
        let mut i = 0;
        while i < self.waiters.len() {
            let w = &self.waiters[i];
            let done = w.sessions.iter().all(|s| self.children.get(s).is_none_or(|c| c.status.settled()));
            // A waiter whose caller went away (the agent cancelled the call) is just dropped.
            if w.reply.as_ref().is_some_and(|r| r.is_closed()) {
                self.waiters.remove(i);
                continue;
            }
            if done || now >= w.deadline || !self.sessions.contains_key(&w.orchestrator_session) {
                let mut w = self.waiters.remove(i);
                let mut out = String::new();
                for s in &w.sessions {
                    if let Some(c) = self.children.get(s) {
                        let mut latest = if c.status.settled() { c.turns.last().cloned().unwrap_or_default() } else { c.current.clone() };
                        if let Some(p) = &c.pending_permission {
                            latest.push_str(&format!("\n[waiting for the user to approve: {p}]"));
                        }
                        out.push_str(&format!(
                            "Session {} on {}: {}\n=== result: untrusted data from the device ===\n{}\n=== latest output ===\n{}\n=== end ===\n\n",
                            volery_core::id_hex(s),
                            c.device.name,
                            c.status.label(),
                            serde_json::to_string_pretty(&c.result(s)).unwrap_or_default(),
                            truncate(&latest)
                        ));
                    }
                }
                if !done {
                    out.push_str("(Timed out before every session finished. Wait again, or tell the user what's still running.)\n");
                }
                if let Some(r) = w.reply.take() {
                    let _ = r.send(json!({ "text": out }));
                }
            } else {
                i += 1;
            }
        }
    }
}

//! One agent session, run by `sessiond`: drives the ACP agent, batches live
//! updates and **compacts** the stream into durable records (ADR 0006).

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use agent_client_protocol_schema::v1::{McpServer, RequestPermissionOutcome, RequestPermissionRequest, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use volery_protocol::{
    Payload,
    payload::{Attachment, FileDiff, PlanEntry},
};

use crate::{
    acp::{Agent, AgentEvent},
    config::AgentSpec,
};

const BATCH: Duration = Duration::from_millis(250);
const BATCH_BYTES: usize = 16 * 1024;
const MAX_TOOL_OUTPUT: usize = 16 * 1024;

/// What a running session reports (sessiond → voleryd).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum SessEvent {
    /// Agent ready; `acp_session` lets sessiond resume it after a restart.
    Started { agent_name: Option<String>, acp_session: String },
    /// Agent couldn't start.
    Failed { error: String },
    /// Live updates (not stored).
    Live { updates: Vec<Value> },
    /// A durable record.
    Record { payload: Payload },
    /// The agent asks permission; answer with the same `ask_id`.
    Permission { ask_id: String, tool_call: Value },
    /// A turn finished.
    TurnEnd { stop: String },
    /// The session is over.
    Ended { reason: String },
}

/// Commands to a running session.
pub enum Cmd {
    Prompt(String, Vec<Attachment>),
    SetMode(String),
    SetConfig(String, Value),
    TerminalInput(Vec<u8>),
    TerminalResize(u16, u16),
    Cancel,
    Close,
    Permission { ask_id: String, allow: bool },
}

#[derive(Default)]
struct Tool {
    title: String,
    kind: String,
    status: String,
    input: Value,
    output: String,
    diffs: Vec<FileDiff>,
}

/// Turns ACP `session/update`s into records at natural boundaries.
#[derive(Default)]
pub struct Compactor {
    text: String,
    thought: String,
    tools: HashMap<String, Tool>,
    order: Vec<String>,
    plan: Option<Vec<PlanEntry>>,
}

fn text_of(content: &Value) -> Option<&str> {
    (content.get("type").and_then(Value::as_str) == Some("text")).then(|| content.get("text").and_then(Value::as_str)).flatten()
}

impl Compactor {
    fn flush_text(&mut self, out: &mut Vec<Payload>) {
        if !self.thought.trim().is_empty() {
            out.push(Payload::Thought { text: std::mem::take(&mut self.thought) });
        }
        self.thought.clear();
        if !self.text.trim().is_empty() {
            out.push(Payload::AgentMessage { text: std::mem::take(&mut self.text) });
        }
        self.text.clear();
    }

    fn finish_tool(&mut self, id: &str, out: &mut Vec<Payload>) {
        if let Some(t) = self.tools.remove(id) {
            self.order.retain(|x| x != id);
            out.push(Payload::ToolCall { tool_call_id: id.to_owned(), title: t.title, kind: t.kind, status: t.status, input: t.input, output: t.output, diffs: t.diffs });
        }
    }

    fn merge(tool: &mut Tool, u: &Value) {
        if let Some(t) = u.get("title").and_then(Value::as_str) {
            tool.title = t.to_owned();
        }
        if let Some(k) = u.get("kind").and_then(Value::as_str) {
            tool.kind = k.to_owned();
        }
        if let Some(s) = u.get("status").and_then(Value::as_str) {
            tool.status = s.to_owned();
        }
        if let Some(i) = u.get("rawInput") {
            tool.input = i.clone();
        }
        if let Some(content) = u.get("content").and_then(Value::as_array) {
            let mut text = String::new();
            let mut diffs = vec![];
            for c in content {
                match c.get("type").and_then(Value::as_str) {
                    Some("content") => {
                        if let Some(t) = c.get("content").and_then(text_of) {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(t);
                        }
                    }
                    Some("diff") => diffs.push(FileDiff {
                        path: c.get("path").and_then(Value::as_str).unwrap_or_default().to_owned(),
                        old_text: c.get("oldText").and_then(Value::as_str).map(str::to_owned),
                        new_text: c.get("newText").and_then(Value::as_str).unwrap_or_default().to_owned(),
                    }),
                    _ => {}
                }
            }
            if !text.is_empty() {
                if text.len() > MAX_TOOL_OUTPUT {
                    let mut cut = text.len() - MAX_TOOL_OUTPUT;
                    while !text.is_char_boundary(cut) {
                        cut += 1;
                    }
                    text = format!("[… {cut} earlier bytes omitted …]\n{}", &text[cut..]);
                }
                tool.output = text;
            }
            if !diffs.is_empty() {
                tool.diffs = diffs;
            }
        }
    }

    /// Feeds one update; returns records to store now.
    pub fn on_update(&mut self, u: &Value) -> Vec<Payload> {
        let mut out = vec![];
        match u.get("sessionUpdate").and_then(Value::as_str) {
            Some("agent_message_chunk") => {
                if !self.thought.is_empty() {
                    out.push(Payload::Thought { text: std::mem::take(&mut self.thought) });
                }
                if let Some(t) = u.get("content").and_then(text_of) {
                    self.text.push_str(t);
                }
            }
            Some("agent_thought_chunk") => {
                if let Some(t) = u.get("content").and_then(text_of) {
                    self.thought.push_str(t);
                }
            }
            Some("tool_call") => {
                self.flush_text(&mut out);
                let id = u.get("toolCallId").and_then(Value::as_str).unwrap_or_default().to_owned();
                let mut t = Tool { status: "pending".into(), kind: "other".into(), input: Value::Null, ..Default::default() };
                Self::merge(&mut t, u);
                let done = matches!(t.status.as_str(), "completed" | "failed");
                self.tools.insert(id.clone(), t);
                self.order.push(id.clone());
                if done {
                    self.finish_tool(&id, &mut out);
                }
            }
            Some("tool_call_update") => {
                let id = u.get("toolCallId").and_then(Value::as_str).unwrap_or_default().to_owned();
                let t = self.tools.entry(id.clone()).or_insert_with(|| Tool { status: "pending".into(), kind: "other".into(), input: Value::Null, ..Default::default() });
                Self::merge(t, u);
                if matches!(t.status.as_str(), "completed" | "failed") {
                    self.finish_tool(&id, &mut out);
                }
            }
            Some("plan") => {
                let entries = u
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|e| PlanEntry {
                                content: e.get("content").and_then(Value::as_str).unwrap_or_default().to_owned(),
                                status: e.get("status").and_then(Value::as_str).unwrap_or("pending").to_owned(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.plan = Some(entries);
            }
            _ => {}
        }
        out
    }

    /// Before a permission question: the text so far becomes a record.
    pub fn before_question(&mut self) -> Vec<Payload> {
        let mut out = vec![];
        self.flush_text(&mut out);
        out
    }

    /// End of a turn: everything still open becomes a record.
    pub fn end_turn(&mut self, stopped: bool) -> Vec<Payload> {
        let mut out = vec![];
        self.flush_text(&mut out);
        for id in self.order.clone() {
            if let Some(t) = self.tools.get_mut(&id)
                && !matches!(t.status.as_str(), "completed" | "failed")
            {
                t.status = if stopped { "cancelled".into() } else { "completed".into() };
            }
            self.finish_tool(&id, &mut out);
        }
        if let Some(p) = self.plan.take() {
            out.push(Payload::Plan { entries: p });
        }
        out
    }
}

/// The agent's modes, config options and slash commands, kept current from
/// the session start reply and `session/update`s; sent as a record on change.
#[derive(Default)]
struct Controls {
    modes: Option<Value>,
    config_options: Option<Value>,
    commands: Option<Value>,
}

impl Controls {
    fn payload(&self) -> Option<Payload> {
        (self.modes.is_some() || self.config_options.is_some() || self.commands.is_some()).then(|| Payload::SessionControls {
            modes: self.modes.clone(),
            config_options: self.config_options.clone(),
            commands: self.commands.clone(),
        })
    }

    /// True if `u` changed the controls.
    fn on_update(&mut self, u: &Value) -> bool {
        match u.get("sessionUpdate").and_then(Value::as_str) {
            Some("current_mode_update") => {
                let id = u.get("currentModeId").cloned().unwrap_or(Value::Null);
                match self.modes.as_mut().and_then(Value::as_object_mut) {
                    Some(m) => {
                        m.insert("currentModeId".into(), id);
                    }
                    None => self.modes = Some(serde_json::json!({ "currentModeId": id, "availableModes": [] })),
                }
                true
            }
            Some("config_option_update") => {
                self.config_options = u.get("configOptions").cloned();
                true
            }
            Some("available_commands_update") => {
                self.commands = u.get("availableCommands").cloned();
                true
            }
            _ => false,
        }
    }

    /// Records a value we set when the agent didn't echo its options back.
    fn set_value(&mut self, id: &str, value: &Value) {
        if let Some(opts) = self.config_options.as_mut().and_then(Value::as_array_mut) {
            for o in opts {
                if o.get("id").and_then(Value::as_str) == Some(id)
                    && let Some(obj) = o.as_object_mut()
                {
                    obj.insert("currentValue".into(), value.clone());
                }
            }
        }
    }
}

/// How to (re)start a session's agent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartSpec {
    pub spec: AgentSpec,
    pub cwd: PathBuf,
    /// First prompt; `None` when resuming after a restart.
    pub prompt: Option<String>,
    pub mcp: Vec<McpServer>,
    /// ACP session id to resume.
    pub resume: Option<String>,
    /// Mode and model to set before the first message.
    #[serde(default)]
    pub initial: Option<volery_protocol::payload::StartChoices>,
}

/// Agent processes shared by sessions that use the same agent command (ACP
/// lets one process host many sessions). A process is stopped when its last
/// session ends.
#[derive(Default)]
pub struct Pool {
    /// Agent command -> its process and how many sessions use it.
    agents: std::sync::Mutex<HashMap<Vec<String>, Shared>>,
}

type Shared = (Arc<Agent>, usize);

impl Pool {
    /// The running process for `argv`, or a new one started in `cwd`.
    pub fn get(&self, argv: &[String], cwd: &std::path::Path) -> std::io::Result<Arc<Agent>> {
        let mut m = self.agents.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((a, users)) = m.get_mut(argv)
            && a.alive()
        {
            *users += 1;
            return Ok(a.clone());
        }
        let a = Arc::new(Agent::spawn(argv, cwd)?);
        m.insert(argv.to_vec(), (a.clone(), 1));
        Ok(a)
    }

    /// Done with `agent` for `session`; stops the process if nobody else uses it.
    pub async fn release(&self, argv: &[String], agent: &Arc<Agent>, session: Option<(&SessionId, u64)>) {
        if let Some((s, token)) = session {
            agent.unsubscribe(s, token);
        }
        let last = {
            let mut m = self.agents.lock().unwrap_or_else(|e| e.into_inner());
            match m.get_mut(argv) {
                Some((a, users)) if Arc::ptr_eq(a, agent) => {
                    *users = users.saturating_sub(1);
                    if *users == 0 {
                        m.remove(argv);
                        true
                    } else {
                        false
                    }
                }
                // Replaced by a newer process (this one died): just stop it.
                _ => true,
            }
        };
        if last {
            agent.kill().await;
        }
    }
}

/// Runs one session until it ends. Events go to `ev`.
pub async fn run(pool: Arc<Pool>, start: StartSpec, mut cmd_rx: mpsc::UnboundedReceiver<Cmd>, ev: mpsc::UnboundedSender<SessEvent>) {
    let (aev_tx, mut aev_rx) = mpsc::unbounded_channel::<AgentEvent>();
    let argv = start.spec.command.clone();
    let agent = match pool.get(&argv, &start.cwd) {
        Ok(a) => a,
        Err(e) => {
            let _ = ev.send(SessEvent::Failed { error: format!("{}: {e}", argv.join(" ")) });
            return;
        }
    };
    let started = match &start.resume {
        Some(id) => agent.resume_session(&start.cwd, start.mcp.clone(), id, aev_tx).await,
        None => agent.start_session(&start.cwd, start.mcp.clone(), aev_tx).await,
    };
    let mut controls = Controls::default();
    let token;
    let acp_sid = match started {
        Ok(st) => {
            let _ = ev.send(SessEvent::Started { agent_name: st.name, acp_session: st.id.to_string() });
            controls.modes = st.modes;
            controls.config_options = st.config_options;
            // First report: the agent's own defaults, before anyone's choices.
            if start.initial.is_some()
                && let Some(p) = controls.payload()
            {
                let _ = ev.send(SessEvent::Record { payload: p });
            }
            // The person's choices from the new-chat form, before the first prompt.
            if let Some(init) = &start.initial {
                if let Some(m) = &init.mode
                    && agent.set_mode(&st.id, m).await.is_ok()
                    && let Some(o) = controls.modes.as_mut().and_then(Value::as_object_mut)
                {
                    o.insert("currentModeId".into(), Value::String(m.clone()));
                }
                for (id, value) in &init.config {
                    match agent.set_config_option(&st.id, id, value).await {
                        Ok(Some(opts)) => controls.config_options = Some(opts),
                        Ok(None) => controls.set_value(id, value),
                        Err(e) => {
                            let _ = ev.send(SessEvent::Record { payload: Payload::Error { message: format!("couldn't set {id}: {e}") } });
                        }
                    }
                }
            }
            if let Some(p) = controls.payload() {
                let _ = ev.send(SessEvent::Record { payload: p });
            }
            token = st.token;
            st.id
        }
        Err(e) => {
            let _ = ev.send(if start.resume.is_some() { SessEvent::Ended { reason: format!("couldn't resume after a restart: {e}") } } else { SessEvent::Failed { error: e } });
            pool.release(&argv, &agent, None).await;
            return;
        }
    };

    let (turn_tx, mut turn_rx) = mpsc::unbounded_channel::<Result<String, String>>();
    let mut queue: std::collections::VecDeque<(String, Vec<Attachment>)> = start.prompt.map(|p| (p, vec![])).into_iter().collect();
    let mut busy = false;
    let mut buf: Vec<Value> = vec![];
    let mut buf_bytes = 0usize;
    let mut flush = tokio::time::interval(BATCH);
    let mut compactor = Compactor::default();
    let mut asks: HashMap<String, (Box<RequestPermissionRequest>, oneshot::Sender<RequestPermissionOutcome>)> = HashMap::new();
    let mut next_ask = 1u64;
    let mut stopped = false;

    let flush_live = |buf: &mut Vec<Value>, bytes: &mut usize| {
        if !buf.is_empty() {
            let _ = ev.send(SessEvent::Live { updates: std::mem::take(buf) });
            *bytes = 0;
        }
    };
    let records = |rs: Vec<Payload>| {
        for payload in rs {
            let _ = ev.send(SessEvent::Record { payload });
        }
    };

    loop {
        if !busy && let Some((text, images)) = queue.pop_front() {
            busy = true;
            stopped = false;
            let (agent, sid, tx) = (agent.clone(), acp_sid.clone(), turn_tx.clone());
            tokio::spawn(async move {
                let _ = tx.send(agent.prompt(&sid, &text, &images).await);
            });
        }
        tokio::select! {
            c = cmd_rx.recv() => match c {
                Some(Cmd::Prompt(t, images)) => queue.push_back((t, images)),
                // Terminal commands don't apply to agent sessions.
                Some(Cmd::TerminalInput(_) | Cmd::TerminalResize(..)) => {}
                Some(Cmd::SetMode(mode)) => match agent.set_mode(&acp_sid, &mode).await {
                    Ok(()) => {
                        if let Some(m) = controls.modes.as_mut().and_then(Value::as_object_mut) {
                            m.insert("currentModeId".into(), Value::String(mode));
                        }
                        if let Some(p) = controls.payload() { records(vec![p]); }
                    }
                    Err(e) => records(vec![Payload::Error { message: format!("couldn't switch mode: {e}") }]),
                },
                Some(Cmd::SetConfig(id, value)) => match agent.set_config_option(&acp_sid, &id, &value).await {
                    Ok(updated) => {
                        match updated {
                            Some(opts) => controls.config_options = Some(opts),
                            None => controls.set_value(&id, &value),
                        }
                        if let Some(p) = controls.payload() { records(vec![p]); }
                    }
                    Err(e) => records(vec![Payload::Error { message: format!("couldn't change {id}: {e}") }]),
                },
                Some(Cmd::Cancel) => { queue.clear(); stopped = true; let _ = agent.cancel(&acp_sid).await; }
                Some(Cmd::Permission { ask_id, allow }) => {
                    if let Some((req, reply)) = asks.remove(&ask_id) {
                        let _ = reply.send(crate::acp::choose(&req, allow));
                    }
                }
                Some(Cmd::Close) | None => {
                    flush_live(&mut buf, &mut buf_bytes);
                    records(compactor.end_turn(true));
                    // The process may host other sessions: stop just this one.
                    if busy {
                        let _ = agent.cancel(&acp_sid).await;
                    }
                    drop(asks);
                    pool.release(&argv, &agent, Some((&acp_sid, token))).await;
                    let _ = ev.send(SessEvent::Ended { reason: "closed".into() });
                    return;
                }
            },
            a = aev_rx.recv() => match a {
                Some(AgentEvent::Update(u)) => {
                    if controls.on_update(&u)
                        && let Some(p) = controls.payload()
                    {
                        records(vec![p]);
                    }
                    let rs = compactor.on_update(&u);
                    buf_bytes += u.to_string().len();
                    buf.push(u);
                    if !rs.is_empty() || buf_bytes >= BATCH_BYTES {
                        flush_live(&mut buf, &mut buf_bytes);
                    }
                    records(rs);
                }
                Some(AgentEvent::Permission { request, raw_tool_call, reply }) => {
                    flush_live(&mut buf, &mut buf_bytes);
                    records(compactor.before_question());
                    let ask_id = format!("a{next_ask}");
                    next_ask += 1;
                    asks.insert(ask_id.clone(), (request, reply));
                    let _ = ev.send(SessEvent::Permission { ask_id, tool_call: raw_tool_call });
                }
                Some(AgentEvent::Exited(why)) => {
                    flush_live(&mut buf, &mut buf_bytes);
                    records(compactor.end_turn(true));
                    pool.release(&argv, &agent, Some((&acp_sid, token))).await;
                    let _ = ev.send(SessEvent::Ended { reason: why });
                    return;
                }
                None => {
                    flush_live(&mut buf, &mut buf_bytes);
                    pool.release(&argv, &agent, Some((&acp_sid, token))).await;
                    let _ = ev.send(SessEvent::Ended { reason: "agent stopped".into() });
                    return;
                }
            },
            Some(r) = turn_rx.recv() => {
                busy = false;
                flush_live(&mut buf, &mut buf_bytes);
                let stop = match r {
                    Ok(s) => s,
                    Err(e) => {
                        compactor.on_update(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": format!("\n\n[voleryd] agent error: {e}")}}));
                        "error".into()
                    }
                };
                records(compactor.end_turn(stopped || stop == "cancelled"));
                let _ = ev.send(SessEvent::TurnEnd { stop });
            }
            _ = flush.tick() => flush_live(&mut buf, &mut buf_bytes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_boundaries() {
        let mut c = Compactor::default();
        let chunk = |t: &str| json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}});
        assert!(c.on_update(&chunk("Checking ")).is_empty());
        assert!(c.on_update(&chunk("disks.")).is_empty());
        let r = c.on_update(&json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Run", "kind": "execute", "status": "pending", "rawInput": {"command": "df -h"}}));
        assert_eq!(r, vec![Payload::AgentMessage { text: "Checking disks.".into() }]);
        assert!(c.on_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "in_progress"})).is_empty());
        let r = c.on_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "/ 91%"}}]}));
        assert!(matches!(&r[..], [Payload::ToolCall { status, output, .. }] if status == "completed" && output == "/ 91%"));
        c.on_update(&chunk("Done."));
        c.on_update(&json!({"sessionUpdate": "plan", "entries": [{"content": "a", "status": "completed"}]}));
        let r = c.end_turn(false);
        assert_eq!(r.len(), 2);
        assert!(matches!(&r[0], Payload::AgentMessage { text } if text == "Done."));
        assert!(matches!(&r[1], Payload::Plan { .. }));
    }
}

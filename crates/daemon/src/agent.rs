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
    Started {
        agent_name: Option<String>,
        acp_session: String,
        #[serde(default)]
        resumable: Option<bool>,
    },
    /// Agent couldn't start.
    Failed { error: String },
    /// Live updates (not stored).
    Live { updates: Vec<Value> },
    /// A durable record.
    Record { payload: Payload },
    /// The agent asks permission; answer with the same `ask_id`.
    Permission { ask_id: String, tool_call: Value },
    /// Permission questions that no longer need an answer (the person
    /// stopped the turn, or it ended): they were answered "cancelled".
    PermissionGone { ask_ids: Vec<String>, reason: String },
    /// A turn finished. `queued`: prompts still waiting, the next of which
    /// starts right away (the session stays busy).
    TurnEnd {
        stop: String,
        #[serde(default)]
        queued: usize,
    },
    /// The session is over.
    Ended { reason: String },
}

/// Commands to a running session.
pub enum Cmd {
    Prompt(String, Vec<Attachment>),
    SetMode(String),
    SetConfig(String, Value),
    TerminalInput(Vec<u8>),
    TerminalResize(u16, u16, bool),
    Cancel,
    Close,
    Permission { ask_id: String, allow: bool },
}

#[derive(Default)]
struct Tool {
    parent: Option<String>,
    title: String,
    kind: String,
    status: String,
    input: Value,
    output: String,
    diffs: Vec<FileDiff>,
}

/// What a subagent has said so far: its working notes, kept apart from the
/// agent's own reply (several subagents may stream at once).
#[derive(Default)]
struct SubText {
    text: String,
    thought: String,
}

/// The subagent (its Task/Agent tool call) an update comes from: Claude's ACP
/// adapter stamps `_meta.claudeCode.parentToolUseId` on everything a subagent does.
fn parent_of(u: &Value) -> Option<String> {
    u.pointer("/_meta/claudeCode/parentToolUseId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// Turns ACP `session/update`s into records at natural boundaries.
#[derive(Default)]
pub struct Compactor {
    text: String,
    thought: String,
    sub: HashMap<String, SubText>,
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
            out.push(Payload::Thought { parent: None, text: std::mem::take(&mut self.thought) });
        }
        self.thought.clear();
        if !self.text.trim().is_empty() {
            out.push(Payload::AgentMessage { parent: None, text: std::mem::take(&mut self.text) });
        }
        self.text.clear();
    }

    /// A subagent's notes so far become records (before its next tool call, or when it ends).
    fn flush_sub(&mut self, parent: &str, out: &mut Vec<Payload>) {
        let Some(st) = self.sub.get_mut(parent) else { return };
        if !st.thought.trim().is_empty() {
            out.push(Payload::Thought { parent: Some(parent.to_owned()), text: std::mem::take(&mut st.thought) });
        }
        st.thought.clear();
        if !st.text.trim().is_empty() {
            out.push(Payload::AgentMessage { parent: Some(parent.to_owned()), text: std::mem::take(&mut st.text) });
        }
        st.text.clear();
    }

    fn flush_all(&mut self, out: &mut Vec<Payload>) {
        for p in self.sub.keys().cloned().collect::<Vec<_>>() {
            self.flush_sub(&p, out);
        }
        self.sub.clear();
        self.flush_text(out);
    }

    fn finish_tool(&mut self, id: &str, out: &mut Vec<Payload>) {
        // A subagent's last words come before its tool call's record (its result).
        self.flush_sub(id, out);
        self.sub.remove(id);
        if let Some(t) = self.tools.remove(id) {
            self.order.retain(|x| x != id);
            out.push(Payload::ToolCall {
                tool_call_id: id.to_owned(),
                title: t.title,
                kind: t.kind,
                status: t.status,
                input: t.input,
                output: t.output,
                diffs: t.diffs,
                parent: t.parent,
            });
        }
    }

    fn merge(tool: &mut Tool, u: &Value) {
        if let Some(p) = parent_of(u) {
            tool.parent = Some(p);
        }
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
            Some("agent_message_chunk" | "agent_thought_chunk") if parent_of(u).is_some() => {
                let p = parent_of(u).unwrap_or_default();
                let st = self.sub.entry(p.clone()).or_default();
                let Some(t) = u.get("content").and_then(text_of) else { return out };
                if u.get("sessionUpdate").and_then(Value::as_str) == Some("agent_thought_chunk") {
                    st.thought.push_str(t);
                } else {
                    if !st.thought.is_empty() {
                        out.push(Payload::Thought { parent: Some(p), text: std::mem::take(&mut st.thought) });
                    }
                    st.text.push_str(t);
                }
            }
            Some("agent_message_chunk") => {
                if !self.thought.is_empty() {
                    out.push(Payload::Thought { parent: None, text: std::mem::take(&mut self.thought) });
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
                match parent_of(u) {
                    Some(p) => self.flush_sub(&p, &mut out),
                    None => self.flush_text(&mut out),
                }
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
        self.flush_all(&mut out);
        out
    }

    /// End of a turn: everything still open becomes a record.
    pub fn end_turn(&mut self, stopped: bool) -> Vec<Payload> {
        let mut out = vec![];
        self.flush_all(&mut out);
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

/// The option id under which the older session models API (`models`,
/// `session/set_model`) is offered, as if it were a config option.
const MODEL_OPTION: &str = "model";

/// The agent's modes, config options, models and slash commands, kept current
/// from the session start reply and `session/update`s; sent as a record on change.
#[derive(Default)]
struct Controls {
    modes: Option<Value>,
    config_options: Option<Value>,
    /// `{currentModelId, availableModels}` from agents that use the session
    /// models API instead of a model config option.
    models: Option<Value>,
    commands: Option<Value>,
}

impl Controls {
    /// Whether the agent offers `mode` and isn't in it already.
    fn should_switch_to(&self, mode: &str) -> bool {
        let Some(m) = &self.modes else { return false };
        let offered = m.get("availableModes").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.get("id").and_then(Value::as_str) == Some(mode)));
        offered && m.get("currentModeId").and_then(Value::as_str) != Some(mode)
    }

    fn current_mode(&self) -> Option<&str> {
        self.modes.as_ref()?.get("currentModeId")?.as_str()
    }

    /// Whether config option `id` selects the agent's mode (some agents offer it both ways).
    fn is_mode_option(&self, id: &str) -> bool {
        id.to_lowercase().contains("mode") && id != MODEL_OPTION
            || self.config_options.as_ref().and_then(Value::as_array).is_some_and(|a| a.iter().any(|o| o.get("id").and_then(Value::as_str) == Some(id) && o.get("category").and_then(Value::as_str) == Some("mode")))
    }

    /// The agent's mode that can't change anything, if it has one.
    fn read_only_mode(&self) -> Option<String> {
        let modes = self.modes.as_ref()?.get("availableModes")?.as_array()?;
        let id = |m: &Value| m.get("id").and_then(Value::as_str).map(str::to_owned);
        let text = |m: &Value| format!("{} {}", m.get("id").and_then(Value::as_str).unwrap_or(""), m.get("name").and_then(Value::as_str).unwrap_or("")).to_lowercase().replace(['-', '_'], " ");
        modes.iter().find(|m| text(m).contains("read only") || text(m).contains("readonly")).or_else(|| modes.iter().find(|m| id(m).as_deref() == Some("plan"))).and_then(id)
    }

    fn payload(&self) -> Option<Payload> {
        let config_options = self.options();
        (self.modes.is_some() || config_options.is_some() || self.commands.is_some()).then(|| Payload::SessionControls { modes: self.modes.clone(), config_options, commands: self.commands.clone() })
    }

    /// Does the agent offer a model as a real config option?
    fn has_model_option(&self) -> bool {
        self.config_options.as_ref().and_then(Value::as_array).is_some_and(|a| {
            a.iter().any(|o| o.get("category").and_then(Value::as_str) == Some("model") || o.get("id").and_then(Value::as_str) == Some(MODEL_OPTION))
        })
    }

    /// Models come through the session models API (and a real option, if
    /// the agent also has one, wins).
    fn uses_session_models(&self) -> bool {
        !self.has_model_option() && self.models.as_ref().and_then(|m| m.get("availableModels")).and_then(Value::as_array).is_some_and(|a| !a.is_empty())
    }

    /// The config options, plus the session models as a `model` select option.
    fn options(&self) -> Option<Value> {
        if !self.uses_session_models() {
            return self.config_options.clone();
        }
        let m = self.models.as_ref()?;
        let choices: Vec<Value> = m
            .get("availableModels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|x| {
                let id = x.get("modelId").and_then(Value::as_str)?;
                let mut c = json!({ "value": id, "name": x.get("name").and_then(Value::as_str).unwrap_or(id) });
                if let Some(d) = x.get("description").and_then(Value::as_str) {
                    c["description"] = json!(d);
                }
                Some(c)
            })
            .collect();
        let model = json!({ "id": MODEL_OPTION, "name": "Model", "category": "model", "type": "select", "currentValue": m.get("currentModelId").cloned().unwrap_or(Value::Null), "options": choices });
        let mut all = vec![model];
        all.extend(self.config_options.as_ref().and_then(Value::as_array).cloned().unwrap_or_default());
        Some(Value::Array(all))
    }

    /// The id of the agent's model setting, if it has one.
    fn model_id(&self) -> Option<String> {
        self.options()?.as_array()?.iter().find(|o| o.get("category").and_then(Value::as_str) == Some("model") || o.get("id").and_then(Value::as_str) == Some("model"))?.get("id")?.as_str().map(str::to_owned)
    }

    /// The current value of setting `id`.
    fn current(&self, id: &str) -> Option<Value> {
        self.options()?.as_array()?.iter().find(|o| o.get("id").and_then(Value::as_str) == Some(id))?.get("currentValue").cloned()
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
            Some("current_model_update") => {
                let id = u.get("currentModelId").or_else(|| u.get("modelId")).cloned().unwrap_or(Value::Null);
                match self.models.as_mut().and_then(Value::as_object_mut) {
                    Some(m) => {
                        m.insert("currentModelId".into(), id);
                        true
                    }
                    None => false,
                }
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

    fn set_mode(&mut self, mode: String) {
        if let Some(m) = self.modes.as_mut().and_then(Value::as_object_mut) {
            m.insert("currentModeId".into(), Value::String(mode));
        }
    }

    /// Records a value we set when the agent didn't echo its options back.
    fn set_value(&mut self, id: &str, value: &Value) {
        if id == MODEL_OPTION
            && self.uses_session_models()
            && let Some(m) = self.models.as_mut().and_then(Value::as_object_mut)
        {
            m.insert("currentModelId".into(), value.clone());
            return;
        }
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

    /// Applies the result of a change; returns an error message for the chat.
    fn apply(&mut self, done: Changed) -> Option<String> {
        match done {
            Changed::Mode(mode, Ok(())) => {
                self.set_mode(mode);
                None
            }
            Changed::Mode(_, Err(e)) => Some(format!("couldn't switch mode: {e}")),
            Changed::Config(_, _, Ok(Some(opts))) => {
                self.config_options = Some(opts);
                None
            }
            Changed::Config(id, value, Ok(None)) => {
                self.set_value(&id, &value);
                None
            }
            Changed::Config(id, _, Err(e)) => Some(format!("couldn't change {id}: {e}")),
        }
    }
}

/// A mode or option change and what the agent said.
enum Changed {
    Mode(String, Result<(), String>),
    Config(String, Value, Result<Option<Value>, String>),
}

/// Asks the agent for a change. `session_models`: the `model` option is the
/// session models API (`session/set_model`).
async fn change(agent: &Agent, sid: &SessionId, what: Change, session_models: bool) -> Changed {
    match what {
        Change::Mode(m) => {
            let r = agent.set_mode(sid, &m).await;
            Changed::Mode(m, r)
        }
        Change::Config(id, value) if session_models && id == MODEL_OPTION => {
            let r = match value.as_str() {
                Some(model) => agent.set_model(sid, model).await.map(|()| None),
                None => Err("a model id is needed".into()),
            };
            Changed::Config(id, value, r)
        }
        Change::Config(id, value) => {
            let r = agent.set_config_option(sid, &id, &value).await;
            Changed::Config(id, value, r)
        }
    }
}

enum Change {
    Mode(String),
    Config(String, Value),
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
    /// Mode and model to set before the first message (after a restart: the
    /// session's settings when it stopped).
    #[serde(default)]
    pub initial: Option<volery_protocol::payload::StartChoices>,
    /// Started only to learn the agent's models: never resumed after a restart.
    #[serde(default)]
    pub probe: bool,
    /// A read-only chat: starts in the agent's read-only mode, where it has one.
    #[serde(default)]
    pub read_only: bool,
}

fn ask_token() -> String {
    volery_core::new_id().map(|id| volery_core::id_hex(&id)).unwrap_or_else(|_| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()).to_string())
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
    /// Ends every agent process at once: sessiond is being stopped.
    #[cfg(unix)]
    pub fn kill_all(&self) {
        for (agent, _) in self.agents.lock().unwrap_or_else(|e| e.into_inner()).values() {
            agent.kill_now();
        }
    }

    /// The running process for `argv`, or a new one started in `cwd`.
    pub fn get(&self, argv: &[String], cwd: &std::path::Path) -> std::io::Result<Arc<Agent>> {
        // Sessions only share a process that was started the same way.
        let env = crate::config::ask_env(argv, cwd);
        let key: Vec<String> = argv.iter().cloned().chain(env.iter().map(|(k, v)| format!("{k}={v}"))).collect();
        let mut m = self.agents.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((a, users)) = m.get_mut(&key)
            && a.alive()
        {
            *users += 1;
            return Ok(a.clone());
        }
        let a = Arc::new(Agent::spawn(argv, cwd, &env)?);
        m.insert(key, (a.clone(), 1));
        Ok(a)
    }

    /// Done with `agent` for `session`; stops the process if nobody else uses it.
    pub async fn release(&self, agent: &Arc<Agent>, session: Option<(&SessionId, u64)>) {
        if let Some((s, token)) = session {
            agent.unsubscribe(s, token);
        }
        let last = {
            let mut m = self.agents.lock().unwrap_or_else(|e| e.into_inner());
            let key = m.iter().find(|(_, (a, _))| Arc::ptr_eq(a, agent)).map(|(k, _)| k.clone());
            match key.as_ref().and_then(|k| m.get_mut(k)) {
                Some((_, users)) => {
                    *users = users.saturating_sub(1);
                    if *users == 0 {
                        if let Some(k) = &key {
                            m.remove(k);
                        }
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
    let records = |rs: Vec<Payload>| {
        for payload in rs {
            let _ = ev.send(SessEvent::Record { payload });
        }
    };

    // Starting can take long (a first `npx` run downloads the agent) or hang
    // (an agent waiting for a sign-in): keep listening, so Close still works.
    let starting = async {
        let st = match &start.resume {
            Some(id) => agent.resume_session(&start.cwd, start.mcp.clone(), id, aev_tx).await,
            None => agent.start_session(&start.cwd, start.mcp.clone(), aev_tx).await,
        }?;
        let _ = ev.send(SessEvent::Started { agent_name: st.name.clone(), acp_session: st.id.to_string(), resumable: Some(st.resumable) });
        let mut controls = Controls { modes: st.modes.clone(), config_options: st.config_options.clone(), models: st.models.clone(), commands: None };
        // A read-only chat starts in the agent's read-only mode (Codex's
        // "read-only", Claude Code's "plan"); otherwise a new chat starts in the
        // agent's asking mode, where it has one (before the first report, so
        // that's the default people see).
        let read_only_mode = if start.read_only { controls.read_only_mode() } else { None };
        // Without such a mode nothing stops the agent from changing things it
        // doesn't ask about, so a chat that promises read-only doesn't start.
        if start.read_only && !start.probe && read_only_mode.is_none() {
            return Err("this agent has no read-only or plan mode, so it can't be held to read-only. Start the chat without Read-only, or choose an agent that has one, such as Claude Code or Codex.".to_owned());
        }
        if start.resume.is_none()
            && let Some(mode) = read_only_mode.as_deref().or_else(|| crate::config::ask_mode(&start.spec.id))
            && controls.should_switch_to(mode)
        {
            let done = change(&agent, &st.id, Change::Mode(mode.to_owned()), controls.uses_session_models()).await;
            if let Some(e) = controls.apply(done) {
                records(vec![Payload::Error { message: e }]);
            }
        }
        // A new chat starts on Volery's pick of model (the newest main model of
        // the agent's provider), unless the person picked one.
        let model_option = controls.model_id();
        let person_picked = start.initial.as_ref().is_some_and(|i| i.config.iter().any(|(id, _)| Some(id) == model_option.as_ref()));
        let preferred = if start.resume.is_none() && !start.probe && !person_picked {
            let c = crate::config::caps_from_controls(controls.modes.as_ref(), controls.options().as_ref());
            crate::config::preferred_model(&c.models, c.default_model.as_deref()).filter(|m| Some(m) != c.default_model.as_ref())
        } else {
            None
        };
        // First report: the agent's own defaults, before anyone's choices.
        if (start.initial.is_some() || preferred.is_some())
            && let Some(p) = controls.payload()
        {
            records(vec![p]);
        }
        if let (Some(id), Some(m)) = (&model_option, &preferred) {
            let done = change(&agent, &st.id, Change::Config(id.clone(), json!(m)), controls.uses_session_models()).await;
            if let Some(e) = controls.apply(done) {
                records(vec![Payload::Error { message: e }]);
            }
        }
        // The person's choices (from the new-chat form, or the session's
        // settings before a restart), before the first prompt.
        if let Some(init) = &start.initial {
            // A read-only chat takes no mode from the form or from before a restart.
            let mut wanted: Vec<Change> = init.mode.iter().filter(|_| !start.read_only).map(|m| Change::Mode(m.clone())).collect();
            wanted.extend(init.config.iter().filter(|(id, _)| !(start.read_only && controls.is_mode_option(id))).map(|(id, v)| Change::Config(id.clone(), v.clone())));
            for w in wanted {
                let done = change(&agent, &st.id, w, controls.uses_session_models()).await;
                if let Some(e) = controls.apply(done) {
                    records(vec![Payload::Error { message: e }]);
                }
            }
        }
        // Last, whatever came before (and on a resumed session): the read-only mode, confirmed.
        if let Some(mode) = &read_only_mode
            && controls.current_mode() != Some(mode.as_str())
        {
            let done = change(&agent, &st.id, Change::Mode(mode.clone()), controls.uses_session_models()).await;
            if let Some(e) = controls.apply(done) {
                return Err(format!("the agent didn't switch to its read-only mode, so the chat wasn't started: {e}"));
            }
        }
        if let Some(p) = controls.payload() {
            records(vec![p]);
        }
        Ok::<_, String>((st, controls, preferred))
    };
    tokio::pin!(starting);
    let mut early: std::collections::VecDeque<Cmd> = Default::default();
    let mut first_prompt = start.prompt.clone();
    let started = loop {
        tokio::select! {
            r = &mut starting => break Some(r),
            c = cmd_rx.recv() => match c {
                Some(Cmd::Close) | None => break None,
                Some(Cmd::Cancel) => {
                    let had = early.len();
                    early.retain(|c| !matches!(c, Cmd::Prompt(..)));
                    // Stopped before its turn ran: that turn is over (voleryd and
                    // sessiond would otherwise think the session works forever).
                    if first_prompt.take().is_some() || early.len() < had {
                        let _ = ev.send(SessEvent::TurnEnd { stop: "cancelled".into(), queued: 0 });
                    }
                }
                Some(c) => early.push_back(c),
            },
        }
    };
    let (st, mut controls, preferred) = match started {
        Some(Ok(x)) => x,
        Some(Err(e)) => {
            let e = crate::config::heal_npx_cache(e);
            let _ = ev.send(if start.resume.is_some() { SessEvent::Ended { reason: format!("couldn't continue after a restart: {e}") } } else { SessEvent::Failed { error: e } });
            pool.release(&agent, None).await;
            return;
        }
        None => {
            // Given up while starting. A session the agent may still create is
            // never subscribed; the process stops if nobody else uses it.
            pool.release(&agent, None).await;
            let _ = ev.send(SessEvent::Ended { reason: "closed".into() });
            return;
        }
    };
    let (token, acp_sid) = (st.token, st.id);

    let (turn_tx, mut turn_rx) = mpsc::unbounded_channel::<Result<String, String>>();
    let (ctl_tx, mut ctl_rx) = mpsc::unbounded_channel::<Changed>();
    let mut queue: std::collections::VecDeque<(String, Vec<Attachment>)> = first_prompt.map(|p| (p, vec![])).into_iter().collect();
    let mut busy = false;
    // The model the person picked. Some agents switch model by themselves when
    // the mode changes (Claude Code goes back to its default): after a mode
    // change, the picked model is set again, so the choice sticks.
    let model_id = controls.model_id();
    // (Or Volery's pick, when nobody chose.)
    let mut chosen_model: Option<Value> =
        start.initial.as_ref().and_then(|i| i.config.iter().find(|(id, _)| Some(id) == model_id.as_ref()).map(|(_, v)| v.clone())).or_else(|| preferred.map(Value::String));
    let mut mode_changed = start.initial.as_ref().is_some_and(|i| i.mode.is_some()) || crate::config::ask_mode(&start.spec.id).is_some();
    // At most this many corrections per mode change (an agent that insists wins).
    let mut corrections = 0u8;
    // Mode/option changes in flight: the next prompt waits for them, so it
    // runs with the settings the person chose.
    let mut changing = 0usize;
    let mut buf: Vec<Value> = vec![];
    let mut buf_bytes = 0usize;
    let mut flush = tokio::time::interval(BATCH);
    let mut compactor = Compactor::default();
    let mut asks: HashMap<String, (Box<RequestPermissionRequest>, oneshot::Sender<RequestPermissionOutcome>)> = HashMap::new();
    let mut stopped = false;

    let flush_live = |buf: &mut Vec<Value>, bytes: &mut usize| {
        if !buf.is_empty() {
            let _ = ev.send(SessEvent::Live { updates: std::mem::take(buf) });
            *bytes = 0;
        }
    };
    // Questions nobody needs to answer any more: the agent hears "cancelled".
    let drop_asks = |asks: &mut HashMap<String, (Box<RequestPermissionRequest>, oneshot::Sender<RequestPermissionOutcome>)>, reason: &str| {
        if asks.is_empty() {
            return;
        }
        let mut ask_ids = vec![];
        for (id, (_, reply)) in asks.drain() {
            let _ = reply.send(RequestPermissionOutcome::Cancelled);
            ask_ids.push(id);
        }
        ask_ids.sort();
        let _ = ev.send(SessEvent::PermissionGone { ask_ids, reason: reason.into() });
    };

    // Sets the picked model again after a mode change: right away (`force`, the
    // next message waits for it), and if the agent then reports another model.
    macro_rules! keep_model {
        ($force:expr) => {
            if mode_changed
                && corrections < 2
                && let (Some(id), Some(want)) = (&model_id, &chosen_model)
                && ($force || controls.current(id).is_some_and(|now| &now != want))
            {
                corrections += 1;
                changing += 1;
                let (agent, sid, tx, session_models, what) = (agent.clone(), acp_sid.clone(), ctl_tx.clone(), controls.uses_session_models(), Change::Config(id.clone(), want.clone()));
                tokio::spawn(async move {
                    let _ = tx.send(change(&agent, &sid, what, session_models).await);
                });
            }
        };
    }
    keep_model!(false);

    loop {
        if !busy
            && changing == 0
            && let Some((text, images)) = queue.pop_front()
        {
            busy = true;
            stopped = false;
            // The prompt is written before anything else is handled, so a Stop
            // right after it reaches the agent after it, not before.
            match agent.start_prompt(&acp_sid, &text, &images).await {
                Ok(done) => {
                    let tx = turn_tx.clone();
                    tokio::spawn(async move {
                        let _ = tx.send(done.await);
                    });
                }
                Err(e) => {
                    let _ = turn_tx.send(Err(e));
                }
            }
        }
        let next_cmd = async {
            match early.pop_front() {
                Some(c) => Some(c),
                None => cmd_rx.recv().await,
            }
        };
        tokio::select! {
            c = next_cmd => match c {
                Some(Cmd::Prompt(t, images)) => queue.push_back((t, images)),
                // Terminal commands don't apply to agent sessions.
                Some(Cmd::TerminalInput(_) | Cmd::TerminalResize(..)) => {}
                // Asked in the background: a slow agent mustn't freeze the
                // session (approvals and Stop keep working meanwhile).
                // A read-only chat keeps its mode, however a change is asked for.
                Some(Cmd::SetMode(_)) if start.read_only => {}
                Some(Cmd::SetConfig(id, _)) if start.read_only && controls.is_mode_option(&id) => {}
                Some(c @ (Cmd::SetMode(_) | Cmd::SetConfig(..))) => {
                    let what = match c {
                        Cmd::SetMode(m) => {
                            mode_changed = true;
                            corrections = 0;
                            Change::Mode(m)
                        }
                        Cmd::SetConfig(id, v) => {
                            if Some(&id) == model_id.as_ref() {
                                chosen_model = Some(v.clone());
                            }
                            Change::Config(id, v)
                        }
                        _ => unreachable!(),
                    };
                    changing += 1;
                    let (agent, sid, tx, session_models) = (agent.clone(), acp_sid.clone(), ctl_tx.clone(), controls.uses_session_models());
                    tokio::spawn(async move {
                        let _ = tx.send(change(&agent, &sid, what, session_models).await);
                    });
                }
                Some(Cmd::Cancel) => {
                    // Prompts waiting for a settings change, with no turn running:
                    // no turn will end on its own, so end theirs here.
                    let waiting = !busy && !queue.is_empty();
                    queue.clear();
                    if waiting {
                        let _ = ev.send(SessEvent::TurnEnd { stop: "cancelled".into(), queued: 0 });
                    }
                    stopped = true;
                    let _ = agent.cancel(&acp_sid).await;
                    // ACP: after session/cancel, every open question is answered "cancelled".
                    drop_asks(&mut asks, "stopped");
                }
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
                    pool.release(&agent, Some((&acp_sid, token))).await;
                    let _ = ev.send(SessEvent::Ended { reason: "closed".into() });
                    return;
                }
            },
            Some(done) = ctl_rx.recv() => {
                changing -= 1;
                let mode_done = matches!(done, Changed::Mode(_, Ok(())));
                if let Some(e) = controls.apply(done) {
                    records(vec![Payload::Error { message: e }]);
                }
                if let Some(p) = controls.payload() { records(vec![p]); }
                keep_model!(mode_done);
            }
            a = aev_rx.recv() => match a {
                Some(AgentEvent::Update(u)) => {
                    if controls.on_update(&u) {
                        if let Some(p) = controls.payload() {
                            records(vec![p]);
                        }
                        keep_model!(false);
                        // The agent left its read-only mode by itself: put it back.
                        if start.read_only
                            && let Some(mode) = controls.read_only_mode()
                            && controls.current_mode().is_some_and(|now| now != mode)
                        {
                            changing += 1;
                            let (agent, sid, tx, session_models) = (agent.clone(), acp_sid.clone(), ctl_tx.clone(), controls.uses_session_models());
                            tokio::spawn(async move {
                                let _ = tx.send(change(&agent, &sid, Change::Mode(mode), session_models).await);
                            });
                        }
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
                    if stopped {
                        // Asked after the person pressed Stop: no.
                        let _ = reply.send(RequestPermissionOutcome::Cancelled);
                        continue;
                    }
                    flush_live(&mut buf, &mut buf_bytes);
                    records(compactor.before_question());
                    // Random, so an old signed answer can never match a later question.
                    let ask_id = format!("a{}", ask_token());
                    asks.insert(ask_id.clone(), (request, reply));
                    let _ = ev.send(SessEvent::Permission { ask_id, tool_call: raw_tool_call });
                }
                Some(AgentEvent::Exited(why)) => {
                    flush_live(&mut buf, &mut buf_bytes);
                    records(compactor.end_turn(true));
                    pool.release(&agent, Some((&acp_sid, token))).await;
                    let _ = ev.send(SessEvent::Ended { reason: why });
                    return;
                }
                None => {
                    flush_live(&mut buf, &mut buf_bytes);
                    pool.release(&agent, Some((&acp_sid, token))).await;
                    let _ = ev.send(SessEvent::Ended { reason: "agent stopped".into() });
                    return;
                }
            },
            Some(r) = turn_rx.recv() => {
                // What the agent said before it finished is already queued: record that first.
                if !aev_rx.is_empty() {
                    let _ = turn_tx.send(r);
                    continue;
                }
                busy = false;
                // Model changes after a finished turn are the agent's (or a `/model` typed in the chat).
                mode_changed = false;
                flush_live(&mut buf, &mut buf_bytes);
                let stop = match r {
                    Ok(s) => s,
                    Err(e) => {
                        records(compactor.before_question());
                        records(vec![Payload::Error { message: format!("The agent reported an error: {e}") }]);
                        "error".into()
                    }
                };
                records(compactor.end_turn(stopped || stop == "cancelled"));
                // The turn is over: the agent can't be waiting for these any more.
                drop_asks(&mut asks, "the turn ended");
                let _ = ev.send(SessEvent::TurnEnd { stop, queued: queue.len() });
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
        assert_eq!(r, vec![Payload::AgentMessage { parent: None, text: "Checking disks.".into() }]);
        assert!(c.on_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "in_progress"})).is_empty());
        let r = c.on_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "/ 91%"}}]}));
        assert!(matches!(&r[..], [Payload::ToolCall { status, output, .. }] if status == "completed" && output == "/ 91%"));
        c.on_update(&chunk("Done."));
        c.on_update(&json!({"sessionUpdate": "plan", "entries": [{"content": "a", "status": "completed"}]}));
        let r = c.end_turn(false);
        assert_eq!(r.len(), 2);
        assert!(matches!(&r[0], Payload::AgentMessage { text, .. } if text == "Done."));
        assert!(matches!(&r[1], Payload::Plan { .. }));
    }

    #[test]
    fn subagents_keep_their_own_notes_and_tool_calls() {
        let mut c = Compactor::default();
        let meta = |p: &str| json!({"claudeCode": {"parentToolUseId": p}});
        let say = |t: &str, p: Option<&str>| {
            let mut u = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}});
            if let Some(p) = p {
                u["_meta"] = meta(p);
            }
            u
        };
        c.on_update(&say("Splitting the work.", None));
        let r = c.on_update(&json!({"sessionUpdate": "tool_call", "toolCallId": "task1", "title": "Find callers", "kind": "think", "status": "in_progress", "rawInput": {"subagent_type": "Explore"}}));
        assert_eq!(r, vec![Payload::AgentMessage { parent: None, text: "Splitting the work.".into() }]);
        // Interleaved: the subagent's notes don't land in the agent's reply.
        assert!(c.on_update(&say("Searching ", Some("task1"))).is_empty());
        assert!(c.on_update(&say("Still thinking", None)).is_empty());
        assert!(c.on_update(&say("src/.", Some("task1"))).is_empty());
        let r = c.on_update(&json!({"sessionUpdate": "tool_call", "toolCallId": "g1", "title": "grep", "kind": "search", "status": "pending", "_meta": meta("task1")}));
        assert_eq!(r, vec![Payload::AgentMessage { parent: Some("task1".into()), text: "Searching src/.".into() }]);
        let r = c.on_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "g1", "status": "completed", "_meta": meta("task1")}));
        assert!(matches!(&r[..], [Payload::ToolCall { tool_call_id, parent: Some(p), .. }] if tool_call_id == "g1" && p == "task1"));
        c.on_update(&say("Found 3.", Some("task1")));
        let r = c.on_update(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "task1", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "3 callers"}}]}));
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], Payload::AgentMessage { parent: Some("task1".into()), text: "Found 3.".into() });
        assert!(matches!(&r[1], Payload::ToolCall { tool_call_id, parent: None, output, .. } if tool_call_id == "task1" && output == "3 callers"));
        let r = c.end_turn(false);
        assert_eq!(r, vec![Payload::AgentMessage { parent: None, text: "Still thinking".into() }]);
    }

    #[test]
    fn session_models_show_as_a_model_option() {
        let models = json!({"currentModelId": "gemini-2.5-pro", "availableModels": [
            {"modelId": "gemini-2.5-pro", "name": "Gemini 2.5 Pro"},
            {"modelId": "gemini-2.5-flash", "name": "Gemini 2.5 Flash", "description": "Faster"}
        ]});
        let mut c = Controls { models: Some(models.clone()), ..Default::default() };
        assert!(c.uses_session_models());
        let Some(Payload::SessionControls { config_options: Some(o), .. }) = c.payload() else { panic!("no controls") };
        assert_eq!(o[0]["id"], MODEL_OPTION);
        assert_eq!(o[0]["category"], "model");
        assert_eq!(o[0]["currentValue"], "gemini-2.5-pro");
        assert_eq!(o[0]["options"][1], json!({"value": "gemini-2.5-flash", "name": "Gemini 2.5 Flash", "description": "Faster"}));
        let caps = crate::config::caps_from_controls(None, Some(&o));
        assert_eq!(caps.models.len(), 2);
        assert_eq!(caps.model_option.as_deref(), Some(MODEL_OPTION));

        c.set_value(MODEL_OPTION, &json!("gemini-2.5-flash"));
        assert!(c.on_update(&json!({"sessionUpdate": "current_model_update", "currentModelId": "gemini-2.5-flash"})));
        let Some(Payload::SessionControls { config_options: Some(o), .. }) = c.payload() else { panic!("no controls") };
        assert_eq!(o[0]["currentValue"], "gemini-2.5-flash");

        // A real model option wins over the session models API.
        let c = Controls { models: Some(models), config_options: Some(json!([{"id": "model", "type": "select", "currentValue": "x", "options": []}])), ..Default::default() };
        assert!(!c.uses_session_models());
        assert_eq!(c.options().unwrap().as_array().unwrap().len(), 1);
    }
}

//! A minimal ACP *client*: spawns an agent and speaks JSON-RPC 2.0 over its
//! stdio (newline-delimited), using the official schema types for every
//! message we construct or interpret (ADR 0003).
//!
//! The daemon advertises **no** client filesystem or terminal capabilities:
//! agents use their own tools, and every tool use they want permission for
//! comes to us as `session/request_permission`.
//!
//! One process can host many sessions (ACP allows it): `initialize` runs once,
//! and updates and permission requests are routed to each session's own
//! channel by `sessionId`.
//!
//! Agents run in their own process group, so stopping one also stops what it
//! started (an `npx` wrapper's real agent, its shells, MCP and dev servers).

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use agent_client_protocol_schema::{
    ProtocolVersion,
    v1::{
        ClientCapabilities, ContentBlock, ImageContent, Implementation, InitializeRequest, McpServer, NewSessionRequest, NewSessionResponse,
        PromptRequest, PromptResponse, RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
        SelectedPermissionOutcome, SessionId, TextContent,
    },
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{Mutex, mpsc, oneshot},
};

/// How long starting (`initialize`, `session/new`, `session/resume`,
/// `session/load`) may take: generous, as a first `npx` run downloads the agent.
pub const START_TIMEOUT: Duration = Duration::from_secs(120);
/// How long changing a mode, model or option may take.
pub const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
/// Lines of the agent's stderr kept to explain failures.
const STDERR_LINES: usize = 20;
/// Events for a session nobody registered (yet) are kept this long.
const EARLY_TTL: Duration = Duration::from_secs(120);
/// Ended session ids remembered so late messages for them are refused.
const ENDED_MEMORY: usize = 256;

/// Something the agent told us, unprompted.
#[derive(Debug)]
pub enum AgentEvent {
    /// `session/update` notification body (`update` field, raw).
    Update(Value),
    /// The agent asks for permission; answer through `reply`. Dropping
    /// `reply` answers "cancelled".
    Permission { request: Box<RequestPermissionRequest>, raw_tool_call: Value, reply: oneshot::Sender<RequestPermissionOutcome> },
    /// The process exited.
    Exited(String),
}

type Waiters = Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;
type Stdin = Arc<Mutex<Option<ChildStdin>>>;
type Tail = Arc<std::sync::Mutex<VecDeque<String>>>;

/// Where each session's events go; events for a session that hasn't
/// registered yet (they can race its `session/new` reply) wait in `early`.
#[derive(Default)]
struct Routes {
    /// Session id -> (registration token, channel).
    sessions: HashMap<String, (u64, mpsc::UnboundedSender<AgentEvent>)>,
    next_token: u64,
    early: HashMap<String, (Instant, Vec<AgentEvent>)>,
    /// Sessions that ended here: late events for them are dropped, and late
    /// permission questions answered "cancelled", instead of waiting forever.
    ended: HashSet<String>,
    ended_order: VecDeque<String>,
    exited: Option<String>,
}

type SharedRoutes = Arc<std::sync::Mutex<Routes>>;

fn route(routes: &SharedRoutes, session: &str, ev: AgentEvent) {
    let mut r = routes.lock().unwrap_or_else(|e| e.into_inner());
    if r.ended.contains(session) {
        // Dropping a permission event drops its reply: the agent hears "cancelled".
        return;
    }
    match r.sessions.get(session) {
        Some((_, tx)) => {
            let _ = tx.send(ev);
        }
        None => {
            r.early.retain(|_, (t, _)| t.elapsed() < EARLY_TTL);
            let (_, q) = r.early.entry(session.to_owned()).or_insert_with(|| (Instant::now(), vec![]));
            if q.len() < 1000 {
                q.push(ev);
            }
        }
    }
}

/// What `initialize` told us.
#[derive(Clone)]
struct Init {
    name: Option<String>,
    can_resume: bool,
    can_load: bool,
    images: bool,
}

/// A started (or resumed) session: its id, the agent's name, and its
/// controls as the agent first described them.
pub struct Started {
    pub id: SessionId,
    /// Registration token (for [`Agent::unsubscribe`]).
    pub token: u64,
    pub name: Option<String>,
    /// The agent can continue this session in a new process.
    pub resumable: bool,
    pub modes: Option<Value>,
    pub config_options: Option<Value>,
    /// The older session models API: `{currentModelId, availableModels}`.
    pub models: Option<Value>,
}

impl Started {
    fn new(id: SessionId, token: u64, init: Init, resp: &Value) -> Self {
        let (name, resumable) = (init.name, init.can_resume || init.can_load);
        let field = |k: &str| resp.get(k).filter(|v| !v.is_null()).cloned();
        Self { id, token, name, resumable, modes: field("modes"), config_options: field("configOptions"), models: field("models") }
    }
}

/// A running agent process (possibly shared by several sessions).
pub struct Agent {
    child: Mutex<Child>,
    /// The agent and everything it started (a process group, or a Windows job).
    tree: crate::procs::Tree,
    killed: AtomicBool,
    stdin: Stdin,
    waiters: Waiters,
    next: AtomicU64,
    routes: SharedRoutes,
    init: Mutex<Option<Init>>,
    stderr: Tail,
}

async fn write_line(stdin: &Mutex<Option<ChildStdin>>, v: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(v)?;
    line.push(b'\n');
    let mut s = stdin.lock().await;
    let s = s.as_mut().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the agent is stopping"))?;
    s.write_all(&line).await?;
    s.flush().await
}

/// The last few stderr lines, for an error message.
fn tail_text(tail: &Tail) -> String {
    let t = tail.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = t.iter().rev().take(6).cloned().collect::<Vec<_>>();
    s.reverse();
    let mut out = s.join(" / ");
    if out.len() > 600 {
        let mut cut = out.len() - 600;
        while !out.is_char_boundary(cut) {
            cut += 1;
        }
        out = format!("…{}", &out[cut..]);
    }
    out
}

fn with_tail(msg: &str, tail: &Tail) -> String {
    match tail_text(tail) {
        t if t.is_empty() => msg.to_owned(),
        t => format!("{msg} (its last output: {t})"),
    }
}

/// A JSON-RPC error as a person should read it: the message plus whatever
/// detail the agent put in `data` (the ACP SDKs report the real reason there,
/// under a generic "Internal error").
pub fn rpc_error_text(e: &Value) -> String {
    let code = e.get("code").and_then(Value::as_i64);
    let message = e.get("message").and_then(Value::as_str).unwrap_or("agent error").trim();
    let data = e.get("data");
    let detail = data
        .and_then(|d| d.get("details").or_else(|| d.get("message")).or_else(|| d.get("error")))
        .and_then(Value::as_str)
        .or_else(|| data.and_then(Value::as_str))
        .map(str::trim)
        .filter(|d| !d.is_empty() && *d != message);
    if code == Some(-32000) {
        // ACP `auth_required`.
        return "Not signed in: sign in to this agent from the device's settings, then try again.".into();
    }
    match detail {
        Some(d) if message.is_empty() || message == "Internal error" || message == "agent error" => d.chars().take(1000).collect(),
        Some(d) => format!("{message}: {}", d.chars().take(1000).collect::<String>()),
        None => message.to_owned(),
    }
}

impl Agent {
    /// Spawns `argv` in `cwd` (in a process group of its own) and starts reading its output.
    pub fn spawn(argv: &[String], cwd: &Path, env: &[(String, String)]) -> std::io::Result<Self> {
        let (prog, args) = argv.split_first().ok_or_else(|| std::io::Error::other("empty agent command"))?;
        let mut cmd = Command::new(prog);
        cmd.args(args).envs(env.iter().map(|(k, v)| (k, v))).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        crate::procs::own_group(&mut cmd);
        let mut child = cmd.spawn()?;
        let tree = crate::procs::Tree::of(&child);
        let stdin: Stdin = Arc::new(Mutex::new(child.stdin.take()));
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let waiters: Waiters = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let tail: Tail = Arc::default();

        let name = prog.clone();
        let t = tail.clone();
        let stderr_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                tracing::debug!(agent = %name, "stderr: {l}");
                let l = l.trim();
                if l.is_empty() {
                    continue;
                }
                let mut t = t.lock().unwrap_or_else(|e| e.into_inner());
                if t.len() >= STDERR_LINES {
                    t.pop_front();
                }
                t.push_back(l.chars().take(300).collect());
            }
        });

        let routes: SharedRoutes = Arc::default();
        let w = waiters.clone();
        let st = stdin.clone();
        let rt = routes.clone();
        let t = tail.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            loop {
                let line = match lines.next_line().await {
                    Ok(Some(l)) => l,
                    Ok(None) => break,
                    Err(e) => {
                        tracing::warn!("agent stdout: {e}");
                        break;
                    }
                };
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    tracing::debug!("agent wrote non-JSON line: {line}");
                    continue;
                };
                handle_incoming(msg, &w, &st, &rt);
            }
            // Let stderr catch up: its last lines usually say why.
            let _ = tokio::time::timeout(Duration::from_millis(500), stderr_task).await;
            let why = with_tail("the agent exited", &t);
            for (_, tx) in w.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                let _ = tx.send(Err(why.clone()));
            }
            let mut r = rt.lock().unwrap_or_else(|e| e.into_inner());
            r.exited = Some(why.clone());
            for (_, tx) in r.sessions.values() {
                let _ = tx.send(AgentEvent::Exited(why.clone()));
            }
        });

        Ok(Self {
            child: Mutex::new(child),
            tree,
            killed: AtomicBool::new(false),
            stdin,
            waiters,
            next: AtomicU64::new(1),
            routes,
            init: Mutex::new(None),
            stderr: tail,
        })
    }

    /// Is the process still running?
    /// Ends the agent and everything it started, now.
    #[cfg(unix)]
    pub fn kill_now(&self) {
        self.signal_group(Signal::Kill);
    }

    pub fn alive(&self) -> bool {
        !self.killed.load(Ordering::Relaxed) && self.routes.lock().unwrap_or_else(|e| e.into_inner()).exited.is_none()
    }

    /// Sends this session's events to `events` (including any that arrived early).
    /// Returns the registration token needed to unsubscribe.
    fn subscribe(&self, session: &str, events: mpsc::UnboundedSender<AgentEvent>) -> u64 {
        let mut r = self.routes.lock().unwrap_or_else(|e| e.into_inner());
        r.ended.remove(session);
        for ev in r.early.remove(session).map(|(_, q)| q).unwrap_or_default() {
            let _ = events.send(ev);
        }
        if let Some(why) = &r.exited {
            let _ = events.send(AgentEvent::Exited(why.clone()));
        }
        r.next_token += 1;
        let token = r.next_token;
        if r.sessions.insert(session.to_owned(), (token, events)).is_some() {
            tracing::warn!(session, "agent reused a session id; the newer session takes it");
        }
        token
    }

    /// Stops routing a session's events (it ended; the process may live on).
    /// Only the registration with `token` is removed: a newer session that
    /// reused the id keeps its channel.
    pub fn unsubscribe(&self, session: &SessionId, token: u64) {
        let mut r = self.routes.lock().unwrap_or_else(|e| e.into_inner());
        let id = session.to_string();
        if r.sessions.get(&id).is_some_and(|(t, _)| *t == token) {
            r.sessions.remove(&id);
            r.early.remove(&id);
            if r.ended.insert(id.clone()) {
                r.ended_order.push_back(id);
                if r.ended_order.len() > ENDED_MEMORY
                    && let Some(old) = r.ended_order.pop_front()
                {
                    r.ended.remove(&old);
                }
            }
        }
    }

    /// `initialize`, once per process.
    async fn initialize(&self) -> Result<Init, String> {
        let mut g = self.init.lock().await;
        if let Some(i) = g.as_ref() {
            return Ok(i.clone());
        }
        let init = InitializeRequest::new(ProtocolVersion::V1)
            .client_capabilities(ClientCapabilities::new())
            .client_info(Implementation::new("voleryd", env!("CARGO_PKG_VERSION")));
        let resp = match self.request_within("initialize", serde_json::to_value(init).map_err(|e| e.to_string())?, START_TIMEOUT).await {
            Ok(r) => r,
            Err(e) => {
                // A process that can't even initialize is no use to anyone: stop
                // it, so the next session starts a fresh one.
                drop(g);
                self.kill().await;
                return Err(e);
            }
        };
        let i = Init {
            name: resp.pointer("/agentInfo/title").or_else(|| resp.pointer("/agentInfo/name")).and_then(Value::as_str).map(str::to_owned),
            can_resume: resp.pointer("/agentCapabilities/sessionCapabilities/resume").is_some_and(|v| !v.is_null()),
            can_load: resp.pointer("/agentCapabilities/loadSession").and_then(Value::as_bool).unwrap_or(false),
            images: resp.pointer("/agentCapabilities/promptCapabilities/image").and_then(Value::as_bool).unwrap_or(false),
        };
        *g = Some(i.clone());
        Ok(i)
    }

    async fn request_within(&self, method: &str, params: Value, limit: Duration) -> Result<Value, String> {
        self.request_opt(method, params, Some(limit)).await
    }

    /// Writes a request; the receiver gets its answer.
    async fn send_request(&self, method: &str, params: Value) -> Result<(u64, oneshot::Receiver<Result<Value, String>>), String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        if let Err(e) = write_line(&self.stdin, &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await {
            self.waiters.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            return Err(with_tail(&format!("couldn't talk to the agent: {e}"), &self.stderr));
        }
        Ok((id, rx))
    }

    async fn request_opt(&self, method: &str, params: Value, limit: Option<Duration>) -> Result<Value, String> {
        let (id, rx) = self.send_request(method, params).await?;
        let forget = || {
            self.waiters.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        };
        let answer = match limit {
            None => rx.await,
            Some(d) => match tokio::time::timeout(d, rx).await {
                Ok(a) => a,
                Err(_) => {
                    forget();
                    return Err(with_tail(&format!("the agent didn't answer within {} s ({method})", d.as_secs()), &self.stderr));
                }
            },
        };
        answer.map_err(|_| with_tail("the agent exited", &self.stderr))?
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        write_line(&self.stdin, &json!({"jsonrpc": "2.0", "method": method, "params": params})).await.map_err(|e| format!("couldn't send to the agent: {e}"))
    }

    /// `session/new`; its events go to `events`.
    pub async fn start_session(&self, cwd: &Path, mcp_servers: Vec<McpServer>, events: mpsc::UnboundedSender<AgentEvent>) -> Result<Started, String> {
        let init = self.initialize().await?;
        let new = NewSessionRequest::new(cwd.to_path_buf()).mcp_servers(mcp_servers);
        let resp = self.request_within("session/new", serde_json::to_value(new).map_err(|e| e.to_string())?, START_TIMEOUT).await?;
        let r: NewSessionResponse = serde_json::from_value(resp.clone()).map_err(|e| format!("the agent's reply when starting the chat couldn't be read: {e}"))?;
        let token = self.subscribe(&r.session_id.to_string(), events);
        Ok(Started::new(r.session_id, token, init, &resp))
    }

    /// Continues a session after the supervisor restarted: ACP `session/resume`
    /// where the agent supports it, else `session/load` (whose replay of the
    /// history we already recorded is thrown away).
    pub async fn resume_session(&self, cwd: &Path, mcp_servers: Vec<McpServer>, session_id: &str, events: mpsc::UnboundedSender<AgentEvent>) -> Result<Started, String> {
        let init = self.initialize().await?;
        let servers = serde_json::to_value(mcp_servers).map_err(|e| e.to_string())?;
        let params = json!({ "sessionId": session_id, "cwd": cwd, "mcpServers": servers });
        let sid = SessionId::new(session_id);
        if init.can_resume {
            let token = self.subscribe(session_id, events);
            return match self.request_within("session/resume", params, START_TIMEOUT).await {
                Ok(resp) => Ok(Started::new(sid, token, init, &resp)),
                Err(e) => {
                    self.unsubscribe(&sid, token);
                    Err(e)
                }
            };
        }
        if !init.can_load {
            return Err("this agent can't continue earlier chats".into());
        }
        // During the load the agent replays the conversation: route it into a
        // closed channel, so it is dropped (and any permission question in it
        // answered "cancelled").
        let (sink, _) = mpsc::unbounded_channel();
        let replay = self.subscribe(session_id, sink);
        let resp = self.request_within("session/load", params, START_TIMEOUT).await;
        self.unsubscribe(&sid, replay);
        let resp = resp?;
        let token = self.subscribe(session_id, events);
        Ok(Started::new(sid, token, init, &resp))
    }

    /// `session/set_mode`.
    pub async fn set_mode(&self, session: &SessionId, mode_id: &str) -> Result<(), String> {
        self.request_within("session/set_mode", json!({ "sessionId": session, "modeId": mode_id }), CONTROL_TIMEOUT).await.map(|_| ())
    }

    /// `session/set_model` (the older session models API).
    pub async fn set_model(&self, session: &SessionId, model_id: &str) -> Result<(), String> {
        self.request_within("session/set_model", json!({ "sessionId": session, "modelId": model_id }), CONTROL_TIMEOUT).await.map(|_| ())
    }

    /// `session/set_config_option`. Returns the agent's updated options, if it sent them.
    pub async fn set_config_option(&self, session: &SessionId, config_id: &str, value: &Value) -> Result<Option<Value>, String> {
        let params = match value {
            Value::Bool(b) => json!({ "sessionId": session, "configId": config_id, "type": "boolean", "value": b }),
            v => json!({ "sessionId": session, "configId": config_id, "value": v }),
        };
        let resp = self.request_within("session/set_config_option", params, CONTROL_TIMEOUT).await?;
        Ok(resp.get("configOptions").filter(|v| !v.is_null()).cloned())
    }

    /// `session/prompt`; resolves when the turn ends. Returns the stop reason.
    /// Sends `session/prompt` and returns the wait for its stop reason. Once
    /// this returns, the agent has the prompt: a `session/cancel` sent after
    /// it can't overtake it (and leave the turn running to the end).
    pub async fn start_prompt(
        &self,
        session: &SessionId,
        text: &str,
        images: &[volery_protocol::payload::Attachment],
    ) -> Result<impl std::future::Future<Output = Result<String, String>> + Send + 'static, String> {
        let mut blocks = vec![ContentBlock::Text(TextContent::new(text))];
        if !images.is_empty() {
            if !self.initialize().await?.images {
                return Err("this agent doesn't accept images".into());
            }
            blocks.extend(images.iter().map(|i| ContentBlock::Image(ImageContent::new(i.data.clone(), i.mime_type.clone()))));
        }
        let req = PromptRequest::new(session.clone(), blocks);
        let (_, rx) = self.send_request("session/prompt", serde_json::to_value(req).map_err(|e| e.to_string())?).await?;
        let tail = self.stderr.clone();
        Ok(async move {
            let resp = rx.await.map_err(|_| with_tail("the agent exited", &tail))??;
            let r: PromptResponse = serde_json::from_value(resp).map_err(|e| format!("the agent's reply couldn't be read: {e}"))?;
            Ok(serde_json::to_value(r.stop_reason).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| "end_turn".into()))
        })
    }

    /// `session/cancel` notification.
    pub async fn cancel(&self, session: &SessionId) -> Result<(), String> {
        self.notify("session/cancel", json!({ "sessionId": session })).await
    }

    /// Stops the process and everything it started: closes its input (a
    /// chance to exit cleanly), asks the process group to terminate, and kills
    /// it if it is still there after two seconds.
    pub async fn kill(&self) {
        if self.killed.swap(true, Ordering::Relaxed) {
            return;
        }
        drop(self.stdin.lock().await.take());
        let mut child = self.child.lock().await;
        self.signal_group(Signal::Term);
        if tokio::time::timeout(Duration::from_secs(2), child.wait()).await.is_err() {
            let _ = child.start_kill();
        }
        // Whatever it started may outlive it: the group goes too.
        self.signal_group(Signal::Kill);
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
    }

    fn signal_group(&self, sig: Signal) {
        match sig {
            Signal::Term => self.tree.terminate(),
            Signal::Kill => self.tree.kill(),
        }
    }
}

#[derive(Clone, Copy)]
enum Signal {
    Term,
    Kill,
}

impl Drop for Agent {
    fn drop(&mut self) {
        if !self.killed.load(Ordering::Relaxed) {
            self.signal_group(Signal::Kill);
        }
    }
}

fn handle_incoming(msg: Value, waiters: &Waiters, stdin: &Stdin, routes: &SharedRoutes) {
    let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
    let id = msg.get("id").cloned();
    let session = msg.pointer("/params/sessionId").and_then(Value::as_str).unwrap_or_default().to_owned();
    match (method, id) {
        // Response to one of our requests.
        (None, Some(id)) => {
            let Some(n) = id.as_u64() else { return };
            if let Some(tx) = waiters.lock().unwrap_or_else(|e| e.into_inner()).remove(&n) {
                let r = match (msg.get("result"), msg.get("error")) {
                    (Some(r), _) => Ok(r.clone()),
                    (_, Some(e)) => Err(rpc_error_text(e)),
                    _ => Ok(Value::Null),
                };
                let _ = tx.send(r);
            }
        }
        // Notification.
        (Some(m), None) => {
            if m == "session/update"
                && let Some(u) = msg.pointer("/params/update")
            {
                route(routes, &session, AgentEvent::Update(u.clone()));
            }
        }
        // Request from the agent.
        (Some(m), Some(id)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let stdin = stdin.clone();
            if m == "session/request_permission" {
                let raw_tool_call = params.get("toolCall").cloned().unwrap_or(Value::Null);
                match serde_json::from_value::<RequestPermissionRequest>(params) {
                    Ok(request) => {
                        // Answered later by a person: never block reading the
                        // agent's output (other sessions share this process).
                        let (tx, rx) = oneshot::channel();
                        route(routes, &session, AgentEvent::Permission { request: Box::new(request), raw_tool_call, reply: tx });
                        tokio::spawn(async move {
                            let outcome = rx.await.unwrap_or(RequestPermissionOutcome::Cancelled);
                            let result = serde_json::to_value(RequestPermissionResponse::new(outcome)).unwrap_or(Value::Null);
                            let _ = write_line(&stdin, &json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
                        });
                    }
                    Err(e) => {
                        tokio::spawn(async move {
                            let _ = write_line(&stdin, &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": format!("invalid params: {e}")}})).await;
                        });
                    }
                }
            } else {
                // We advertise no fs/terminal capabilities; anything else is unsupported.
                tokio::spawn(async move {
                    let _ = write_line(&stdin, &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not supported by voleryd: {m}")}})).await;
                });
            }
        }
        _ => {}
    }
}

/// Picks the option id matching our decision, by option *kind* (never by position).
pub fn choose(request: &RequestPermissionRequest, allow: bool) -> RequestPermissionOutcome {
    let wanted: &[&str] = if allow { &["allow_once", "allow_always"] } else { &["reject_once", "reject_always"] };
    for k in wanted {
        for o in &request.options {
            if serde_json::to_value(o.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).as_deref() == Some(k) {
                return RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(o.option_id.clone()));
            }
        }
    }
    RequestPermissionOutcome::Cancelled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_text_keeps_the_real_reason() {
        let e = json!({"code": -32603, "message": "Internal error", "data": {"details": "OPENAI_API_KEY is not set"}});
        assert_eq!(rpc_error_text(&e), "OPENAI_API_KEY is not set");
        let e = json!({"code": -32602, "message": "Invalid params", "data": "cwd must be absolute"});
        assert_eq!(rpc_error_text(&e), "Invalid params: cwd must be absolute");
        let e = json!({"code": -32603, "message": "Model not found"});
        assert_eq!(rpc_error_text(&e), "Model not found");
        let e = json!({"code": -32000, "message": "Authentication required"});
        assert!(rpc_error_text(&e).contains("sign in"));
    }

    #[test]
    fn late_events_for_ended_sessions_are_dropped() {
        let routes: SharedRoutes = Arc::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        {
            let mut r = routes.lock().unwrap();
            r.sessions.insert("s1".into(), (1, tx));
        }
        route(&routes, "s1", AgentEvent::Update(json!({})));
        assert!(rx.try_recv().is_ok());
        {
            let mut r = routes.lock().unwrap();
            r.sessions.remove("s1");
            r.ended.insert("s1".into());
        }
        let (reply, answer) = oneshot::channel();
        let request = serde_json::from_value(json!({"sessionId": "s1", "toolCall": {"toolCallId": "t"}, "options": []})).unwrap();
        route(&routes, "s1", AgentEvent::Permission { request: Box::new(request), raw_tool_call: Value::Null, reply });
        // The reply was dropped (so the agent is told "cancelled"), nothing was buffered.
        assert!(answer.blocking_recv().is_err());
        assert!(routes.lock().unwrap().early.is_empty());
    }
}

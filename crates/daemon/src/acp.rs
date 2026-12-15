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

use std::{collections::HashMap, path::Path, process::Stdio, sync::Arc};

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

/// Something the agent told us, unprompted.
#[derive(Debug)]
pub enum AgentEvent {
    /// `session/update` notification body (`update` field, raw).
    Update(Value),
    /// The agent asks for permission; answer through `reply`.
    Permission { request: Box<RequestPermissionRequest>, raw_tool_call: Value, reply: oneshot::Sender<RequestPermissionOutcome> },
    /// The process exited.
    Exited(String),
}

type Waiters = Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// Where each session's events go; events for a session that hasn't
/// registered yet (they can race its `session/new` reply) wait in `early`.
#[derive(Default)]
struct Routes {
    /// Session id -> (registration token, channel).
    sessions: HashMap<String, (u64, mpsc::UnboundedSender<AgentEvent>)>,
    next_token: u64,
    early: HashMap<String, Vec<AgentEvent>>,
    exited: Option<String>,
}

type SharedRoutes = Arc<std::sync::Mutex<Routes>>;

fn route(routes: &SharedRoutes, session: &str, ev: AgentEvent) {
    let mut r = routes.lock().unwrap_or_else(|e| e.into_inner());
    match r.sessions.get(session) {
        Some((_, tx)) => {
            let _ = tx.send(ev);
        }
        None => {
            let q = r.early.entry(session.to_owned()).or_default();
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
    images: bool,
}

/// A started (or resumed) session: its id, the agent's name, and its
/// controls as the agent first described them.
pub struct Started {
    pub id: SessionId,
    /// Registration token (for [`Agent::unsubscribe`]).
    pub token: u64,
    pub name: Option<String>,
    pub modes: Option<Value>,
    pub config_options: Option<Value>,
}

/// A running agent process (possibly shared by several sessions).
pub struct Agent {
    child: Mutex<Child>,
    stdin: Arc<Mutex<ChildStdin>>,
    waiters: Waiters,
    next: std::sync::atomic::AtomicU64,
    routes: SharedRoutes,
    init: Mutex<Option<Init>>,
}

async fn write_line(stdin: &Mutex<ChildStdin>, v: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(v)?;
    line.push(b'\n');
    let mut s = stdin.lock().await;
    s.write_all(&line).await?;
    s.flush().await
}

impl Agent {
    /// Spawns `argv` in `cwd` and starts reading its output.
    pub fn spawn(argv: &[String], cwd: &Path) -> std::io::Result<Self> {
        let (prog, args) = argv.split_first().ok_or_else(|| std::io::Error::other("empty agent command"))?;
        let mut child = Command::new(prog)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().expect("piped")));
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let waiters: Waiters = Arc::new(std::sync::Mutex::new(HashMap::new()));

        let name = prog.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                tracing::debug!(agent = %name, "stderr: {l}");
            }
        });

        let routes: SharedRoutes = Arc::default();
        let w = waiters.clone();
        let st = stdin.clone();
        let rt = routes.clone();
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
            for (_, tx) in w.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                let _ = tx.send(Err("agent exited".into()));
            }
            let mut r = rt.lock().unwrap_or_else(|e| e.into_inner());
            r.exited = Some("agent process exited".into());
            for (_, tx) in r.sessions.values() {
                let _ = tx.send(AgentEvent::Exited("agent process exited".into()));
            }
        });

        Ok(Self { child: Mutex::new(child), stdin, waiters, next: std::sync::atomic::AtomicU64::new(1), routes, init: Mutex::new(None) })
    }

    /// Is the process still running?
    pub fn alive(&self) -> bool {
        self.routes.lock().unwrap_or_else(|e| e.into_inner()).exited.is_none()
    }

    /// Sends this session's events to `events` (including any that arrived early).
    /// Returns the registration token needed to unsubscribe.
    fn subscribe(&self, session: &str, events: mpsc::UnboundedSender<AgentEvent>) -> u64 {
        let mut r = self.routes.lock().unwrap_or_else(|e| e.into_inner());
        for ev in r.early.remove(session).unwrap_or_default() {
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
        let resp = self.request("initialize", serde_json::to_value(init).map_err(|e| e.to_string())?).await?;
        let i = Init {
            name: resp.pointer("/agentInfo/title").or_else(|| resp.pointer("/agentInfo/name")).and_then(Value::as_str).map(str::to_owned),
            can_resume: resp.pointer("/agentCapabilities/sessionCapabilities/resume").is_some(),
            images: resp.pointer("/agentCapabilities/promptCapabilities/image").and_then(Value::as_bool).unwrap_or(false),
        };
        *g = Some(i.clone());
        Ok(i)
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        write_line(&self.stdin, &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await
            .map_err(|e| format!("write to agent: {e}"))?;
        rx.await.map_err(|_| "agent exited".to_string())?
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        write_line(&self.stdin, &json!({"jsonrpc": "2.0", "method": method, "params": params})).await.map_err(|e| format!("write to agent: {e}"))
    }

    /// `session/new`; its events go to `events`.
    pub async fn start_session(&self, cwd: &Path, mcp_servers: Vec<McpServer>, events: mpsc::UnboundedSender<AgentEvent>) -> Result<Started, String> {
        let init = self.initialize().await?;
        let new = NewSessionRequest::new(cwd.to_path_buf()).mcp_servers(mcp_servers);
        let resp = self.request("session/new", serde_json::to_value(new).map_err(|e| e.to_string())?).await?;
        let r: NewSessionResponse = serde_json::from_value(resp.clone()).map_err(|e| format!("bad session/new response: {e}"))?;
        let token = self.subscribe(&r.session_id.to_string(), events);
        Ok(Started { id: r.session_id, token, name: init.name, modes: resp.get("modes").filter(|v| !v.is_null()).cloned(), config_options: resp.get("configOptions").filter(|v| !v.is_null()).cloned() })
    }

    /// `session/resume` (ACP), for continuing a session after the supervisor
    /// restarted. Fails if the agent doesn't support resuming (we don't use
    /// `session/load`: it replays history we've already recorded).
    pub async fn resume_session(&self, cwd: &Path, mcp_servers: Vec<McpServer>, session_id: &str, events: mpsc::UnboundedSender<AgentEvent>) -> Result<Started, String> {
        let init = self.initialize().await?;
        if !init.can_resume {
            return Err("this agent can't resume sessions".into());
        }
        let token = self.subscribe(session_id, events);
        let servers = serde_json::to_value(mcp_servers).map_err(|e| e.to_string())?;
        let resp = match self.request("session/resume", json!({ "sessionId": session_id, "cwd": cwd, "mcpServers": servers })).await {
            Ok(r) => r,
            Err(e) => {
                self.unsubscribe(&SessionId::new(session_id), token);
                return Err(e);
            }
        };
        Ok(Started {
            id: SessionId::new(session_id),
            token,
            name: init.name,
            modes: resp.get("modes").filter(|v| !v.is_null()).cloned(),
            config_options: resp.get("configOptions").filter(|v| !v.is_null()).cloned(),
        })
    }

    /// `session/set_mode`.
    pub async fn set_mode(&self, session: &SessionId, mode_id: &str) -> Result<(), String> {
        self.request("session/set_mode", json!({ "sessionId": session, "modeId": mode_id })).await.map(|_| ())
    }

    /// `session/set_config_option`. Returns the agent's updated options, if it sent them.
    pub async fn set_config_option(&self, session: &SessionId, config_id: &str, value: &Value) -> Result<Option<Value>, String> {
        let params = match value {
            Value::Bool(b) => json!({ "sessionId": session, "configId": config_id, "type": "boolean", "value": b }),
            v => json!({ "sessionId": session, "configId": config_id, "value": v }),
        };
        let resp = self.request("session/set_config_option", params).await?;
        Ok(resp.get("configOptions").filter(|v| !v.is_null()).cloned())
    }

    /// `session/prompt`; resolves when the turn ends. Returns the stop reason.
    pub async fn prompt(&self, session: &SessionId, text: &str, images: &[volery_protocol::payload::Attachment]) -> Result<String, String> {
        let mut blocks = vec![ContentBlock::Text(TextContent::new(text))];
        if !images.is_empty() {
            if !self.initialize().await?.images {
                return Err("this agent doesn't accept images".into());
            }
            blocks.extend(images.iter().map(|i| ContentBlock::Image(ImageContent::new(i.data.clone(), i.mime_type.clone()))));
        }
        let req = PromptRequest::new(session.clone(), blocks);
        let resp = self.request("session/prompt", serde_json::to_value(req).map_err(|e| e.to_string())?).await?;
        let r: PromptResponse = serde_json::from_value(resp).map_err(|e| format!("bad session/prompt response: {e}"))?;
        Ok(serde_json::to_value(r.stop_reason).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| "end_turn".into()))
    }

    /// `session/cancel` notification.
    pub async fn cancel(&self, session: &SessionId) -> Result<(), String> {
        self.notify("session/cancel", json!({ "sessionId": session })).await
    }

    /// Stops the process.
    pub async fn kill(&self) {
        let _ = self.child.lock().await.kill().await;
    }
}

fn handle_incoming(msg: Value, waiters: &Waiters, stdin: &Arc<Mutex<ChildStdin>>, routes: &SharedRoutes) {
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
                    (_, Some(e)) => Err(e.get("message").and_then(Value::as_str).unwrap_or("agent error").to_owned()),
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

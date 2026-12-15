//! A minimal ACP *client*: spawns an agent and speaks JSON-RPC 2.0 over its
//! stdio (newline-delimited), using the official schema types for every
//! message we construct or interpret (ADR 0003).
//!
//! The daemon advertises **no** client filesystem or terminal capabilities:
//! agents use their own tools, and every tool use they want permission for
//! comes to us as `session/request_permission`.

use std::{collections::HashMap, path::Path, process::Stdio, sync::Arc};

use agent_client_protocol_schema::{
    ProtocolVersion,
    v1::{
        ClientCapabilities, ContentBlock, Implementation, InitializeRequest, McpServer, NewSessionRequest, NewSessionResponse,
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

/// A running agent process.
pub struct Agent {
    child: Mutex<Child>,
    stdin: Arc<Mutex<ChildStdin>>,
    waiters: Waiters,
    next: std::sync::atomic::AtomicU64,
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
    pub fn spawn(argv: &[String], cwd: &Path, events: mpsc::UnboundedSender<AgentEvent>) -> std::io::Result<Self> {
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

        let w = waiters.clone();
        let st = stdin.clone();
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
                handle_incoming(msg, &w, &st, &events).await;
            }
            for (_, tx) in w.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                let _ = tx.send(Err("agent exited".into()));
            }
            let _ = events.send(AgentEvent::Exited("agent process exited".into()));
        });

        Ok(Self { child: Mutex::new(child), stdin, waiters, next: std::sync::atomic::AtomicU64::new(1) })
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

    /// `initialize` then `session/new`. Returns the agent's session id and name.
    pub async fn start_session(&self, cwd: &Path, mcp_servers: Vec<McpServer>) -> Result<(SessionId, Option<String>), String> {
        let init = InitializeRequest::new(ProtocolVersion::V1)
            .client_capabilities(ClientCapabilities::new())
            .client_info(Implementation::new("voleryd", env!("CARGO_PKG_VERSION")));
        let resp = self.request("initialize", serde_json::to_value(init).map_err(|e| e.to_string())?).await?;
        let agent_name = resp.pointer("/agentInfo/title").or_else(|| resp.pointer("/agentInfo/name")).and_then(Value::as_str).map(str::to_owned);
        let new = NewSessionRequest::new(cwd.to_path_buf()).mcp_servers(mcp_servers);
        let resp = self.request("session/new", serde_json::to_value(new).map_err(|e| e.to_string())?).await?;
        let r: NewSessionResponse = serde_json::from_value(resp).map_err(|e| format!("bad session/new response: {e}"))?;
        Ok((r.session_id, agent_name))
    }

    /// `initialize` then `session/resume` (ACP), for continuing a session after
    /// the supervisor restarted. Fails if the agent doesn't support resuming
    /// (we don't use `session/load`: it replays history we've already recorded).
    pub async fn resume_session(&self, cwd: &Path, mcp_servers: Vec<McpServer>, session_id: &str) -> Result<Option<String>, String> {
        let init = InitializeRequest::new(ProtocolVersion::V1)
            .client_capabilities(ClientCapabilities::new())
            .client_info(Implementation::new("voleryd", env!("CARGO_PKG_VERSION")));
        let resp = self.request("initialize", serde_json::to_value(init).map_err(|e| e.to_string())?).await?;
        if resp.pointer("/agentCapabilities/sessionCapabilities/resume").is_none() {
            return Err("this agent can't resume sessions".into());
        }
        let name = resp.pointer("/agentInfo/title").or_else(|| resp.pointer("/agentInfo/name")).and_then(Value::as_str).map(str::to_owned);
        let servers = serde_json::to_value(mcp_servers).map_err(|e| e.to_string())?;
        self.request("session/resume", json!({ "sessionId": session_id, "cwd": cwd, "mcpServers": servers })).await?;
        Ok(name)
    }

    /// `session/prompt`; resolves when the turn ends. Returns the stop reason.
    pub async fn prompt(&self, session: &SessionId, text: &str) -> Result<String, String> {
        let req = PromptRequest::new(session.clone(), vec![ContentBlock::Text(TextContent::new(text))]);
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

async fn handle_incoming(msg: Value, waiters: &Waiters, stdin: &Mutex<ChildStdin>, events: &mpsc::UnboundedSender<AgentEvent>) {
    let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
    let id = msg.get("id").cloned();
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
                let _ = events.send(AgentEvent::Update(u.clone()));
            }
        }
        // Request from the agent.
        (Some(m), Some(id)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            if m == "session/request_permission" {
                let raw_tool_call = params.get("toolCall").cloned().unwrap_or(Value::Null);
                match serde_json::from_value::<RequestPermissionRequest>(params) {
                    Ok(request) => {
                        let (tx, rx) = oneshot::channel();
                        let _ = events.send(AgentEvent::Permission { request: Box::new(request), raw_tool_call, reply: tx });
                        let outcome = rx.await.unwrap_or(RequestPermissionOutcome::Cancelled);
                        let result = serde_json::to_value(RequestPermissionResponse::new(outcome)).unwrap_or(Value::Null);
                        let _ = write_line(stdin, &json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
                    }
                    Err(e) => {
                        let _ = write_line(stdin, &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": format!("invalid params: {e}")}})).await;
                    }
                }
            } else {
                // We advertise no fs/terminal capabilities; anything else is unsupported.
                let _ = write_line(stdin, &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not supported by voleryd: {m}")}})).await;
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

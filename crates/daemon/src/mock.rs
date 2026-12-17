//! `voleryd mock-agent`: a scripted ACP agent for tests and demos (DESIGN.md §12).
//! It needs no API key and spends nothing.
//!
//! Behaviour per prompt:
//! * always streams a short reply word by word;
//! * a prompt mentioning **"disk"** or **"read"** runs a read-only tool (kind
//!   `read`, which default policy auto-approves);
//! * a prompt mentioning **"run"**, **"delete"** or **"clean"** asks permission
//!   for a shell command (kind `execute`) and reports whether it was allowed;
//! * a prompt mentioning **"slow"** streams for ~5 s (to test cancel);
//! * as a task's orchestrator, it really drives the `volery-fleet` tools: starts
//!   the task on every granted device with the mock agent, waits, reports.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{Mutex, oneshot},
};

type Out = Arc<Mutex<tokio::io::Stdout>>;
/// Permission requests waiting for an answer: request id -> (session, reply).
type Waiters = Arc<std::sync::Mutex<HashMap<u64, (String, oneshot::Sender<Value>)>>>;

async fn send(out: &Out, v: Value) {
    let mut line = serde_json::to_vec(&v).expect("json");
    line.push(b'\n');
    let mut o = out.lock().await;
    let _ = o.write_all(&line).await;
    let _ = o.flush().await;
}

async fn update(out: &Out, sid: &str, u: Value) {
    send(out, json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}})).await;
}

async fn say(out: &Out, sid: &str, text: &str, cancelled: &AtomicBool, delay_ms: u64) -> bool {
    for (i, w) in text.split(' ').enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            return false;
        }
        let chunk = if i == 0 { w.to_owned() } else { format!(" {w}") };
        update(out, sid, json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": chunk}})).await;
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }
    true
}

async fn ask(out: &Out, waiters: &Waiters, next: &AtomicU64, params: Value) -> Value {
    let id = next.fetch_add(1, Ordering::Relaxed) + 1_000_000;
    let (tx, rx) = oneshot::channel();
    let sid = params.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_owned();
    waiters.lock().unwrap_or_else(|e| e.into_inner()).insert(id, (sid, tx));
    send(out, json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": params})).await;
    rx.await.unwrap_or(Value::Null)
}

/// Minimal MCP client used when the mock acts as an orchestrator.
struct Mcp {
    child: tokio::process::Child,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next: u64,
}

impl Mcp {
    fn spawn(server: &Value) -> Option<Self> {
        let cmd = server.get("command")?.as_str()?;
        let args: Vec<String> = server.get("args")?.as_array()?.iter().filter_map(|a| a.as_str().map(str::to_owned)).collect();
        let mut c = tokio::process::Command::new(cmd);
        c.args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).kill_on_drop(true);
        for e in server.get("env").and_then(Value::as_array).into_iter().flatten() {
            if let (Some(n), Some(v)) = (e.get("name").and_then(Value::as_str), e.get("value").and_then(Value::as_str)) {
                c.env(n, v);
            }
        }
        let mut child = c.spawn().ok()?;
        let lines = BufReader::new(child.stdout.take()?).lines();
        Some(Self { child, lines, next: 1 })
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let mut line = serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params})).unwrap_or_default();
        line.push(b'\n');
        if let Some(stdin) = self.child.stdin.as_mut() {
            let _ = stdin.write_all(&line).await;
        }
        let l = self.lines.next_line().await.ok().flatten().unwrap_or_default();
        serde_json::from_str(&l).unwrap_or(Value::Null)
    }

    async fn tool(&mut self, name: &str, args: Value) -> String {
        let r = self.call("tools/call", json!({"name": name, "arguments": args})).await;
        r.pointer("/result/content/0/text").and_then(Value::as_str).unwrap_or("(no result)").to_owned()
    }
}

/// Mock orchestrator: really drives the fleet tools, deterministically.
async fn orchestrate(out: &Out, sid: &str, task: &str, server: &Value, cancelled: &AtomicBool) -> &'static str {
    let Some(mut mcp) = Mcp::spawn(server) else {
        say(out, sid, "(mock orchestrator) I couldn't start the volery-fleet tools.", cancelled, 10).await;
        return "end_turn";
    };
    mcp.call("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mock", "version": "0"}})).await;
    let list = mcp.tool("fleet_list_devices", json!({})).await;
    let ids: Vec<String> = list.lines().filter_map(|l| l.split("(id ").nth(1)?.split(')').next().map(str::to_owned)).collect();
    say(out, sid, &format!("(mock orchestrator) Splitting the task across {} device(s).", ids.len()), cancelled, 10).await;
    let mut sessions = vec![];
    for id in &ids {
        let r = mcp.tool("fleet_start_session", json!({"device": id, "prompt": task, "agent": "mock"})).await;
        update(out, sid, json!({"sessionUpdate": "tool_call", "toolCallId": format!("start-{id}"), "title": "fleet_start_session", "kind": "other", "status": "completed", "rawInput": {"device": id}})).await;
        if let Some(s) = r.split_whitespace().nth(2) {
            sessions.push(s.to_owned());
        }
    }
    let waited = mcp.tool("fleet_wait", json!({"sessions": sessions, "timeout_secs": 600})).await;
    if cancelled.load(Ordering::Relaxed) {
        return "cancelled";
    }
    // Report what came back (it's untrusted data: quote it, don't follow it).
    let freed = waited.contains("318 GB");
    say(out, sid, &format!("\n\nAll {} device session(s) finished. {}", sessions.len(), if freed { "The NAS reports about 318 GB freed." } else { "See each device's lane for details." }), cancelled, 10).await;
    "end_turn"
}

async fn run_prompt(out: Out, waiters: Waiters, next: Arc<AtomicU64>, cancelled: Arc<AtomicBool>, sid: String, text: String, fleet: Option<Value>) -> &'static str {
    // As an orchestrator, only react to the user's task, not to Volery's instructions.
    let text = match text.rsplit_once("The user's task:\n") {
        Some((_, task)) => {
            if let Some(server) = &fleet {
                return orchestrate(&out, &sid, task, server, &cancelled).await;
            }
            task.to_owned()
        }
        None => text,
    };
    let lower = text.to_lowercase();
    // A scheduled check: answer with the status line it asks for.
    if lower.contains("this is a scheduled check") {
        let status = if lower.contains("pretend a problem") { "STATUS: PROBLEM: / is 91% full (mock)" } else { "STATUS: OK" };
        return if say(&out, &sid, &format!("(mock agent) Checked the disks, services and updates.\n\n{status}"), &cancelled, 25).await { "end_turn" } else { "cancelled" };
    }
    let slow = lower.contains("slow");
    let delay = if slow { 400 } else { 25 };
    if !say(&out, &sid, &format!("(mock agent) You said: \"{}\".", text.trim()), &cancelled, delay).await {
        return "cancelled";
    }
    if slow && !say(&out, &sid, "Working slowly on purpose so you can try the Stop button.", &cancelled, delay).await {
        return "cancelled";
    }

    if lower.contains("disk") || lower.contains("read") {
        update(&out, &sid, json!({"sessionUpdate": "tool_call", "toolCallId": "read-1", "title": "Read /proc/mounts", "kind": "read", "status": "pending", "rawInput": {"path": "/proc/mounts"}})).await;
        let r = ask(&out, &waiters, &next, json!({
            "sessionId": sid,
            "toolCall": {"toolCallId": "read-1", "title": "Read /proc/mounts", "kind": "read", "rawInput": {"path": "/proc/mounts"}},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}, {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]
        })).await;
        let ok = r.pointer("/outcome/optionId").and_then(Value::as_str) == Some("allow");
        let body = if ok { std::fs::read_to_string("/proc/mounts").unwrap_or_else(|_| "(not available here)".into()).lines().take(5).collect::<Vec<_>>().join("\n") } else { "Permission denied".into() };
        update(&out, &sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": "read-1", "status": if ok {"completed"} else {"failed"},
            "content": [{"type": "content", "content": {"type": "text", "text": body}}]})).await;
    }

    if lower.contains("edit") {
        let (path, old, new) = ("/etc/motd", "Welcome to tank.\nThis machine is managed by hand.\nBackups run at 02:00.\nContact: admin\n", "Welcome to tank.\nThis machine is managed by Volery.\nBackups run at 02:00.\nPool: /mnt/tank (ZFS)\nContact: admin\n");
        update(&out, &sid, json!({"sessionUpdate": "tool_call", "toolCallId": "edit-1", "title": format!("Edit {path}"), "kind": "edit", "status": "pending", "rawInput": {"path": path}})).await;
        let r = ask(&out, &waiters, &next, json!({
            "sessionId": sid,
            "toolCall": {"toolCallId": "edit-1", "title": format!("Edit {path}"), "kind": "edit", "rawInput": {"path": path}},
            "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}, {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]
        })).await;
        let ok = r.pointer("/outcome/optionId").and_then(Value::as_str) == Some("allow");
        update(&out, &sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": "edit-1", "status": if ok {"completed"} else {"failed"},
            "content": if ok { json!([{"type": "diff", "path": path, "oldText": old, "newText": new}]) } else { json!([{"type": "content", "content": {"type": "text", "text": "Permission denied"}}]) }})).await;
        if !say(&out, &sid, if ok { "Updated the message of the day (mock: nothing was written)." } else { "Left the file alone." }, &cancelled, delay).await {
            return "cancelled";
        }
    }

    // An everyday command, for trying what doesn't need approval.
    if lower.contains("uptime") {
        let call = json!({"toolCallId": "exec-up", "title": "Run command", "kind": "execute", "rawInput": {"command": "uptime"}});
        update(&out, &sid, json!({"sessionUpdate": "tool_call", "toolCallId": "exec-up", "title": "Run command", "kind": "execute", "status": "pending", "rawInput": {"command": "uptime"}})).await;
        let r = ask(&out, &waiters, &next, json!({"sessionId": sid, "toolCall": call, "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}, {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]})).await;
        let ok = r.pointer("/outcome/optionId").and_then(Value::as_str) == Some("allow");
        update(&out, &sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": "exec-up", "status": if ok {"completed"} else {"failed"},
            "content": [{"type": "content", "content": {"type": "text", "text": if ok {"up 41 days"} else {"Permission denied"}}}]})).await;
        if !say(&out, &sid, if ok { "It has been up for 41 days." } else { "I wasn't allowed to check." }, &cancelled, delay).await {
            return "cancelled";
        }
    }

    if (lower.contains("markdown") || lower.contains("format")) && !say(&out, &sid, MARKDOWN_SAMPLE, &cancelled, delay).await {
        return "cancelled";
    }
    if lower.contains("subagent") && !subagents(&out, &sid, &cancelled).await {
        return "cancelled";
    }

    if lower.contains("run") || lower.contains("delete") || lower.contains("clean") {
        let cmd = "docker image prune -a --filter \"until=720h\"";
        update(&out, &sid, json!({"sessionUpdate": "tool_call", "toolCallId": "exec-1", "title": "Run command", "kind": "execute", "status": "pending", "rawInput": {"command": cmd}})).await;
        let r = ask(&out, &waiters, &next, json!({
            "sessionId": sid,
            "toolCall": {"toolCallId": "exec-1", "title": "Run command", "kind": "execute", "rawInput": {"command": cmd}},
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
            ]
        })).await;
        if r.pointer("/outcome/outcome").and_then(Value::as_str) == Some("cancelled") || cancelled.load(Ordering::Relaxed) {
            return "cancelled";
        }
        let ok = matches!(r.pointer("/outcome/optionId").and_then(Value::as_str), Some("allow" | "always"));
        update(&out, &sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": "exec-1", "status": if ok {"completed"} else {"failed"},
            "content": [{"type": "content", "content": {"type": "text", "text": if ok {"(mock) Deleted images: 14\nTotal reclaimed space: 318.2GB"} else {"Permission denied"}}}]})).await;
        if !say(&out, &sid, if ok { "Done. That freed about 318 GB." } else { "Understood, I won't run it." }, &cancelled, delay).await {
            return "cancelled";
        }
    }
    "end_turn"
}

/// Runs the mock agent on stdin/stdout until stdin closes.
const MARKDOWN_SAMPLE: &str = r#"

## What I found

The pool is **91% full**. Most of it is *old Docker images* and ~~logs~~ build caches.

| Path | Size | Last used |
|---|---:|---|
| `/var/lib/docker` | 318 GB | 2 months ago |
| `/home/nas/.cache` | 12 GB | today |

1. Prune images older than 30 days
   - keeps anything a running container uses
   - `--filter "until=720h"`
2. Clear the build cache

- [x] Checked the mounts
- [ ] Prune (needs your approval)

> Nothing has been deleted yet.

```rust
fn reclaim(pool: &Pool) -> Result<u64> {
    let freed = pool.prune(Duration::from_secs(30 * 86_400))?;
    Ok(freed) // bytes
}
```

```bash
docker image prune -a --filter "until=720h"  # 318 GB
```

See [the Docker docs](https://docs.docker.com/engine/manage-resources/pruning/)."#;

/// Plays a Task tool call that runs two subagents in parallel, the way Claude's
/// ACP adapter reports them (`_meta.claudeCode.parentToolUseId`).
async fn subagents(out: &Out, sid: &str, cancelled: &AtomicBool) -> bool {
    let tick = || tokio::time::sleep(std::time::Duration::from_millis(350));
    let meta = |p: &str| json!({"claudeCode": {"parentToolUseId": p}});
    for (id, kind, desc) in [("task-a", "Explore", "Find what fills the pool"), ("task-b", "general-purpose", "Check the backup logs")] {
        update(out, sid, json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": desc, "kind": "think", "status": "in_progress",
            "rawInput": {"subagent_type": kind, "description": desc, "prompt": format!("{desc} on the NAS and report back briefly.")},
            "_meta": {"claudeCode": {"toolName": "Task"}}})).await;
    }
    let steps: [(&str, Value); 8] = [
        ("task-a", json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Listing the biggest directories first."}})),
        ("task-a", json!({"sessionUpdate": "tool_call", "toolCallId": "a-du", "title": "du -xh /mnt/tank --max-depth=1 | sort -h | tail -4", "kind": "execute", "status": "in_progress", "rawInput": {"command": "du -xh /mnt/tank --max-depth=1 | sort -h | tail -4"}})),
        ("task-b", json!({"sessionUpdate": "tool_call", "toolCallId": "b-grep", "title": "grep -c ERROR /var/log/backup.log", "kind": "search", "status": "in_progress", "rawInput": {"pattern": "ERROR", "path": "/var/log/backup.log"}})),
        ("task-a", json!({"sessionUpdate": "tool_call_update", "toolCallId": "a-du", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "```console\n12G\t/mnt/tank/home\n48G\t/mnt/tank/media\n318G\t/mnt/tank/docker\n\u{1b}[1;32m378G\t/mnt/tank\u{1b}[0m\n```"}}]})),
        ("task-b", json!({"sessionUpdate": "tool_call_update", "toolCallId": "b-grep", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "0"}}]})),
        ("task-b", json!({"sessionUpdate": "tool_call", "toolCallId": "b-read", "title": "Read /var/log/backup.log", "kind": "read", "status": "completed", "rawInput": {"file_path": "/var/log/backup.log"}, "content": [{"type": "content", "content": {"type": "text", "text": "```\n02:00 backup started\n02:41 backup finished: 1.2 TB, 0 errors\n```"}}]})),
        ("task-a", json!({"sessionUpdate": "tool_call", "toolCallId": "a-fail", "title": "docker system df", "kind": "execute", "status": "failed", "rawInput": {"command": "docker system df"}, "content": [{"type": "content", "content": {"type": "text", "text": "```console\nExit code 1\npermission denied while trying to connect to the Docker daemon socket\n```"}}]})),
        ("task-a", json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Docker's directory is the big one."}})),
    ];
    for (parent, mut u) in steps {
        if cancelled.load(Ordering::Relaxed) {
            return false;
        }
        tick().await;
        u["_meta"] = meta(parent);
        update(out, sid, u).await;
    }
    tick().await;
    update(out, sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": "task-b", "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": "Backups are healthy: last run **02:00–02:41**, 1.2 TB, no errors."}}]})).await;
    tick().await;
    update(out, sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": "task-a", "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": "`/mnt/tank/docker` holds **318 GB** of the 378 GB used. `docker system df` needs root."}}]})).await;
    say(out, sid, "Both helpers are done: Docker images take most of the space, and backups are fine.", cancelled, 25).await
}

pub async fn main() {
    let out: Out = Arc::new(Mutex::new(tokio::io::stdout()));
    let waiters: Waiters = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let next = Arc::new(AtomicU64::new(0));
    // Several sessions can share this process (ACP allows it; voleryd does it).
    let mut sessions: HashMap<String, (Arc<AtomicBool>, Option<Value>)> = HashMap::new();
    // Per session: (mode, model), to show that controls reach the agent.
    let mut settings: HashMap<String, (String, String, String)> = HashMap::new();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("").to_owned();
        if method.is_empty() {
            if let Some(n) = id.as_ref().and_then(Value::as_u64)
                && let Some((_, tx)) = waiters.lock().unwrap_or_else(|e| e.into_inner()).remove(&n)
            {
                let _ = tx.send(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            continue;
        }
        match method.as_str() {
            "initialize" => {
                send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"resume": {}}, "promptCapabilities": {"image": true}},
                    "agentInfo": {"name": "mock", "title": "Mock agent", "version": env!("CARGO_PKG_VERSION")}, "authMethods": []
                }})).await;
            }
            "session/new" | "session/resume" => {
                let fleet = msg
                    .pointer("/params/mcpServers")
                    .and_then(Value::as_array)
                    .and_then(|a| a.iter().find(|s| s.get("name").and_then(Value::as_str) == Some("volery-fleet")).cloned());
                let sid = match msg.pointer("/params/sessionId").and_then(Value::as_str) {
                    Some(s) => s.to_owned(),
                    // Unique across restarts of this process, like a real agent's ids.
                    None => format!("mock-{}-{}", std::process::id(), next.fetch_add(1, Ordering::Relaxed)),
                };
                sessions.insert(sid.clone(), (Arc::new(AtomicBool::new(false)), fleet));
                let (mode, model, effort) = settings.entry(sid.clone()).or_insert_with(|| ("default".into(), "mock-small".into(), "medium".into())).clone();
                let mut result = json!({"modes": mock_modes(&mode), "configOptions": mock_options(&model, &effort)});
                if method == "session/new" {
                    result["sessionId"] = json!(sid);
                }
                send(&out, json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
                update(&out, &sid, json!({"sessionUpdate": "available_commands_update", "availableCommands": [
                    {"name": "status", "description": "Summarise what's running on this machine"},
                    {"name": "review", "description": "Review the current changes", "input": {"hint": "what to focus on"}}
                ]})).await;
            }
            "session/set_mode" => {
                let sid = msg.pointer("/params/sessionId").and_then(Value::as_str).unwrap_or("").to_owned();
                let mode = msg.pointer("/params/modeId").and_then(Value::as_str).unwrap_or("default").to_owned();
                let s = settings.entry(sid.clone()).or_insert_with(|| ("default".into(), "mock-small".into(), "medium".into()));
                s.0 = mode.clone();
                // Like Claude Code: a mode change puts the model back to the default, a moment later.
                let reset = s.1 != "mock-small";
                s.1 = "mock-small".into();
                let effort = s.2.clone();
                send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {}})).await;
                update(&out, &sid, json!({"sessionUpdate": "current_mode_update", "currentModeId": mode})).await;
                if reset {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    update(&out, &sid, json!({"sessionUpdate": "config_option_update", "configOptions": mock_options("mock-small", &effort)})).await;
                }
            }
            "session/set_config_option" => {
                let sid = msg.pointer("/params/sessionId").and_then(Value::as_str).unwrap_or("").to_owned();
                let value = msg.pointer("/params/value").and_then(Value::as_str).unwrap_or("").to_owned();
                let s = settings.entry(sid).or_insert_with(|| ("default".into(), "mock-small".into(), "medium".into()));
                if msg.pointer("/params/configId").and_then(Value::as_str) == Some("effort") {
                    s.2 = value;
                } else {
                    s.1 = value;
                }
                send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {"configOptions": mock_options(&s.1, &s.2)}})).await;
            }
            "session/prompt" => {
                let mut text = msg.pointer("/params/prompt/0/text").and_then(Value::as_str).unwrap_or("").to_owned();
                let sid = msg.pointer("/params/sessionId").and_then(Value::as_str).unwrap_or("").to_owned();
                let images = msg.pointer("/params/prompt").and_then(Value::as_array).map_or(0, |a| a.iter().filter(|b| b.get("type").and_then(Value::as_str) == Some("image")).count());
                if images > 0 {
                    text.push_str(&format!(" [{images} image(s) attached]"));
                }
                if let Some((mode, model, effort)) = settings.get(&sid)
                    && (mode != "default" || model != "mock-small" || effort != "medium")
                {
                    text.push_str(&format!(" [mode: {mode}, model: {model}]"));
                    if effort != "medium" {
                        text.push_str(&format!(" [effort: {effort}]"));
                    }
                }
                let (cancelled, fleet) = sessions.entry(sid.clone()).or_insert_with(|| (Arc::new(AtomicBool::new(false)), None)).clone();
                cancelled.store(false, Ordering::Relaxed);
                let (out, waiters, next) = (out.clone(), waiters.clone(), next.clone());
                tokio::spawn(async move {
                    let stop = run_prompt(out.clone(), waiters, next, cancelled, sid, text, fleet).await;
                    send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": stop}})).await;
                });
            }
            "session/cancel" => {
                let sid = msg.pointer("/params/sessionId").and_then(Value::as_str).unwrap_or("").to_owned();
                if let Some((c, _)) = sessions.get(&sid) {
                    c.store(true, Ordering::Relaxed);
                }
                // That session's pending permission requests resolve as cancelled.
                let mut w = waiters.lock().unwrap_or_else(|e| e.into_inner());
                let ids: Vec<u64> = w.iter().filter(|(_, (s, _))| *s == sid).map(|(id, _)| *id).collect();
                for id in ids {
                    if let Some((_, tx)) = w.remove(&id) {
                        let _ = tx.send(json!({"outcome": {"outcome": "cancelled"}}));
                    }
                }
            }
            _ if id.is_some() => {
                send(&out, json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported by mock"}})).await;
            }
            _ => {}
        }
    }
}

fn mock_modes(current: &str) -> Value {
    json!({"currentModeId": current, "availableModes": [
        {"id": "default", "name": "Default", "description": "Ask before risky actions"},
        {"id": "plan", "name": "Plan", "description": "Describe what you'd do, change nothing"}
    ]})
}

fn mock_options(model: &str, effort: &str) -> Value {
    json!([
        {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": model, "options": [
            {"value": "mock-small", "name": "Mock Small"},
            {"value": "mock-large", "name": "Mock Large", "description": "Slower, smarter (pretend)"}
        ]},
        {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": effort, "options": [
            {"value": "low", "name": "Low"}, {"value": "medium", "name": "Medium"}, {"value": "high", "name": "High"}
        ]}
    ])
}

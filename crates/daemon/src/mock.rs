//! `voleryd mock-agent`: a scripted ACP agent for tests and demos (DESIGN.md §12).
//! It needs no API key and spends nothing.
//!
//! Behaviour per prompt:
//! * always streams a short reply word by word;
//! * a prompt mentioning **"disk"** or **"read"** runs a read-only tool (kind
//!   `read`, which default policy auto-approves);
//! * a prompt mentioning **"run"**, **"delete"** or **"clean"** asks permission
//!   for a shell command (kind `execute`) and reports whether it was allowed;
//! * a prompt mentioning **"slow"** streams for ~5 s (to test cancel).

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
type Waiters = Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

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
    waiters.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
    send(out, json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": params})).await;
    rx.await.unwrap_or(Value::Null)
}

async fn run_prompt(out: Out, waiters: Waiters, next: Arc<AtomicU64>, cancelled: Arc<AtomicBool>, sid: String, text: String) -> &'static str {
    // As an orchestrator, only react to the user's task, not to Volery's instructions.
    let text = match text.rsplit_once("The user's task:\n") {
        Some((_, task)) => {
            if !say(&out, &sid, "(mock orchestrator) I have the volery-fleet tools, but I'm a mock and won't call them.\n\n", &cancelled, 10).await {
                return "cancelled";
            }
            task.to_owned()
        }
        None => text,
    };
    let lower = text.to_lowercase();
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
pub async fn main() {
    let out: Out = Arc::new(Mutex::new(tokio::io::stdout()));
    let waiters: Waiters = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let next = Arc::new(AtomicU64::new(0));
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("").to_owned();
        if method.is_empty() {
            if let Some(n) = id.as_ref().and_then(Value::as_u64)
                && let Some(tx) = waiters.lock().unwrap_or_else(|e| e.into_inner()).remove(&n)
            {
                let _ = tx.send(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            continue;
        }
        match method.as_str() {
            "initialize" => {
                send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": 1, "agentCapabilities": {},
                    "agentInfo": {"name": "mock", "title": "Mock agent", "version": env!("CARGO_PKG_VERSION")}, "authMethods": []
                }})).await;
            }
            "session/new" => send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "mock-session"}})).await,
            "session/prompt" => {
                cancelled.store(false, Ordering::Relaxed);
                let text = msg.pointer("/params/prompt/0/text").and_then(Value::as_str).unwrap_or("").to_owned();
                let sid = msg.pointer("/params/sessionId").and_then(Value::as_str).unwrap_or("mock-session").to_owned();
                let (out, waiters, next, cancelled) = (out.clone(), waiters.clone(), next.clone(), cancelled.clone());
                tokio::spawn(async move {
                    let stop = run_prompt(out.clone(), waiters, next, cancelled, sid, text).await;
                    send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": stop}})).await;
                });
            }
            "session/cancel" => {
                cancelled.store(true, Ordering::Relaxed);
                // Pending permission requests must resolve as cancelled.
                for (_, tx) in waiters.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                    let _ = tx.send(json!({"outcome": {"outcome": "cancelled"}}));
                }
            }
            _ if id.is_some() => {
                send(&out, json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported by mock"}})).await;
            }
            _ => {}
        }
    }
}

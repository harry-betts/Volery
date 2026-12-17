//! What agents did on this device: every command run, file changed, deleted
//! or moved, and every approval decision, with the chat it happened in.
//! Kept on the device (`activity.jsonl`, the newest [`KEEP`] entries) and read
//! by browsers over RPC (`activity.list`), so it covers every chat and task,
//! including ones nobody opened.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use volery_protocol::payload::{Decision, Payload};

const FILE: &str = "activity.jsonl";
/// Entries kept; the file is trimmed back to this once it's half as long again.
const KEEP: usize = 2000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds.
    pub at: u64,
    /// The chat (session id, hex).
    pub session: String,
    /// The chat's title, when known.
    #[serde(default)]
    pub chat: String,
    /// `command`, `edit`, `delete`, `move` or `approval`.
    pub kind: String,
    /// The command, or the files.
    pub summary: String,
    /// `completed`, `failed`, `cancelled`, `allowed` or `denied`.
    pub status: String,
    /// For approvals: why ("approved by Laptop", "denied by device policy", …).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// The activity entry for a record, if it's one worth keeping. `asked` is the
/// summary of the approval request `PermissionResolved` refers to.
pub fn entry_for(payload: &Payload, asked: Option<&str>) -> Option<(String, String, String, String)> {
    match payload {
        Payload::ToolCall { kind, status, input, diffs, title, .. } => {
            let kind = match kind.as_str() {
                "execute" => "command",
                "edit" | "delete" | "move" => kind.as_str(),
                _ => return None,
            };
            let summary = if kind == "command" {
                input.get("command").map(command_text).unwrap_or_else(|| title.clone())
            } else if !diffs.is_empty() {
                diffs.iter().map(|d| d.path.as_str()).collect::<Vec<_>>().join(", ")
            } else {
                ["path", "file_path", "abs_path", "source", "destination"]
                    .iter()
                    .filter_map(|k| input.get(*k).and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(" → ")
                    .chars()
                    .collect::<String>()
            };
            let summary = if summary.is_empty() { title.clone() } else { summary };
            Some((kind.to_owned(), summary, status.clone(), String::new()))
        }
        Payload::PermissionResolved { decision, reason, .. } => {
            let status = if *decision == Decision::Allow { "allowed" } else { "denied" };
            Some(("approval".into(), asked.unwrap_or("a request").to_owned(), status.into(), reason.clone()))
        }
        _ => None,
    }
}

fn command_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

/// Appends one entry (best effort: the log never gets in the way of a chat).
pub fn append(dir: &Path, e: &Entry) {
    let p = path(dir);
    let Ok(line) = serde_json::to_string(e) else { return };
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    if let Ok(mut f) = o.open(&p) {
        let _ = writeln!(f, "{line}");
    }
    // Trim now and then, not on every write.
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 600 * KEEP as u64) {
        let all = read(dir);
        if all.len() > KEEP * 3 / 2 {
            let keep = &all[all.len() - KEEP..];
            let text: String = keep.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
            let _ = crate::config::Paths::new(dir.to_owned()).write_secret(FILE, text.as_bytes());
        }
    }
}

/// Every entry, oldest first.
fn read(dir: &Path) -> Vec<Entry> {
    std::fs::read_to_string(path(dir)).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// The newest entries first, at most `limit`, older than `before` (Unix seconds) if given.
pub fn list(dir: &Path, limit: usize, before: Option<u64>) -> Value {
    let mut all = read(dir);
    all.reverse();
    let limit = limit.clamp(1, 500);
    let mut entries: Vec<Entry> = vec![];
    for e in all.into_iter().filter(|e| before.is_none_or(|b| e.at < b)) {
        // A page ends between seconds: the next one asks for "before" the last second shown.
        if entries.len() >= limit && entries.last().is_some_and(|l| l.at != e.at) {
            break;
        }
        entries.push(e);
    }
    serde_json::json!({ "entries": entries })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_commands_changes_and_decisions_newest_first() {
        let dir = std::env::temp_dir().join(format!("volery-activity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = Payload::ToolCall {
            tool_call_id: "1".into(),
            title: "Run command".into(),
            kind: "execute".into(),
            status: "completed".into(),
            input: json!({ "command": "df -h" }),
            output: String::new(),
            diffs: vec![],
            parent: None,
        };
        let read = Payload::ToolCall {
            tool_call_id: "2".into(),
            title: "Read".into(),
            kind: "read".into(),
            status: "completed".into(),
            input: json!({ "path": "/etc/hosts" }),
            output: String::new(),
            diffs: vec![],
            parent: None,
        };
        assert!(entry_for(&read, None).is_none(), "reading isn't activity worth a line");
        let (kind, summary, status, _) = entry_for(&run, None).unwrap();
        assert_eq!((kind.as_str(), summary.as_str(), status.as_str()), ("command", "df -h", "completed"));
        let denied = Payload::PermissionResolved { request_id: "r".into(), decision: Decision::Deny, reason: "this chat is read-only".into() };
        let (kind, summary, status, detail) = entry_for(&denied, Some("rm -rf /tmp/x")).unwrap();
        assert_eq!((kind.as_str(), summary.as_str(), status.as_str(), detail.as_str()), ("approval", "rm -rf /tmp/x", "denied", "this chat is read-only"));

        for i in 0..3 {
            append(&dir, &Entry { at: 100 + i, session: "s".into(), chat: "c".into(), kind: "command".into(), summary: format!("cmd {i}"), status: "completed".into(), detail: String::new() });
        }
        let v = list(&dir, 2, None);
        let got: Vec<&str> = v["entries"].as_array().unwrap().iter().map(|e| e["summary"].as_str().unwrap()).collect();
        assert_eq!(got, ["cmd 2", "cmd 1"]);
        let older = list(&dir, 10, Some(102));
        assert_eq!(older["entries"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Encrypted browser → device requests (ADR 0006): directory picker, git
//! status/diff for coding sessions, installed agents. Only signed requests from
//! the account's browsers are answered; replies go to the asking browser only
//! and are never stored. Paths are confined to the device policy's folders.

use std::{path::Path, time::Duration};

use serde_json::{Value, json};
use volery_core::session::{self, Unwrapper};
use volery_protocol::{Envelope, Id, Kind, Payload, Recipients};

use crate::{
    config,
    run::{Daemon, Ev},
};

const MAX_ENTRIES: usize = 500;
const MAX_DIFF: usize = 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(15);

impl Daemon {
    pub(crate) async fn on_rpc(&mut self, env: Envelope) {
        let unwrap = Unwrapper::Endpoint(self.me.id, &self.me.kem);
        let (from, payload) = match session::open_direct(&env, &unwrap, &self.roster) {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("bad RPC envelope: {e}");
                return;
            }
        };
        let Payload::RpcRequest { id, method, params } = payload else { return };
        let allowed = self.policy().allowed_cwds;
        let admin = self.roster.is_admin(&from);
        let agents = config::agent_infos(&self.agents);
        let ev = self.ev_tx.clone();
        // Work happens off the main loop; the reply comes back as an event.
        tokio::spawn(async move {
            let result = match method.as_str() {
                "fs.list" => fs_list(&params, &allowed),
                "git.status" => git_status(&params, &allowed).await,
                "git.diff" => git_diff(&params, &allowed).await,
                "agents.list" => Ok(json!({ "agents": agents })),
                "orchestrator.get" => Ok(crate::byok::public_config()),
                // Holds the model API key: admins only. The key never leaves the device again.
                "orchestrator.set" if admin => crate::byok::save_config(&params),
                "orchestrator.set" => Err("only admin browsers can change the orchestrator".into()),
                m => Err(format!("unknown method {m:?}")),
            };
            let redetect = method == "orchestrator.set";
            let _ = ev.send(Ev::RpcDone { to: from, id, result, redetect });
        });
    }

    pub(crate) async fn rpc_reply(&mut self, to: Id, id: String, result: Result<Value, String>, redetect: bool) {
        let redetect = redetect && result.is_ok();
        let (result, error) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        let p = Payload::RpcReply { id, result, error };
        match session::seal_direct(self.account, &self.me, Recipients { endpoints: vec![to], clients: false }, Kind::RpcReply, &self.client_targets(), &p) {
            Ok(env) => {
                self.outbox.push_back(env);
                self.flush().await;
            }
            Err(e) => tracing::error!("RPC reply: {e}"),
        }
        if redetect {
            // The orchestrator agent appears (or goes) with its configuration.
            self.agents = config::detect_agents(&self.paths);
            self.publish_status().await;
        }
    }
}

fn str_param<'a>(p: &'a Value, k: &str) -> &'a str {
    p.get(k).and_then(Value::as_str).unwrap_or("")
}

fn fs_list(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = config::resolve_cwd(str_param(params, "path"), allowed)?;
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut entries: Vec<(String, bool)> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (!name.starts_with('.')).then(|| (name, e.file_type().map(|t| t.is_dir()).unwrap_or(false)))
        })
        .collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    let truncated = entries.len() > MAX_ENTRIES;
    entries.truncate(MAX_ENTRIES);
    let git = dir.join(".git").exists();
    Ok(json!({
        "path": dir,
        "parent": dir.parent().filter(|p| config::resolve_cwd(&p.to_string_lossy(), allowed).is_ok()),
        "git": git,
        "truncated": truncated,
        "entries": entries.iter().map(|(n, d)| json!({ "name": n, "dir": d })).collect::<Vec<_>>(),
    }))
}

async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = tokio::time::timeout(
        GIT_TIMEOUT,
        tokio::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0").kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| "git took too long".to_string())?
    .map_err(|e| format!("git: {e}"))?;
    // `git diff --no-index` exits 1 when files differ.
    if !out.status.success() && out.status.code() != Some(1) {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn git_status(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = config::resolve_cwd(str_param(params, "cwd"), allowed)?;
    let out = git(&dir, &["status", "--porcelain=v1", "--branch", "--untracked-files=all"]).await?;
    let mut branch = None;
    let mut files = vec![];
    for line in out.lines() {
        if let Some(b) = line.strip_prefix("## ") {
            branch = Some(b.to_owned());
        } else if line.len() > 3 {
            files.push(json!({ "status": line[..2].trim(), "path": &line[3..] }));
        }
    }
    Ok(json!({ "branch": branch, "files": files }))
}

async fn git_diff(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = config::resolve_cwd(str_param(params, "cwd"), allowed)?;
    let mut diff = git(&dir, &["diff", "HEAD", "--no-color", "--no-ext-diff"]).await.or_else(|_| futures_none())?;
    let untracked = git(&dir, &["ls-files", "--others", "--exclude-standard"]).await?;
    for f in untracked.lines().take(200) {
        if diff.len() > MAX_DIFF {
            break;
        }
        if let Ok(d) = git(&dir, &["diff", "--no-color", "--no-index", "--", "/dev/null", f]).await {
            diff.push_str(&d);
        }
    }
    let truncated = diff.len() > MAX_DIFF;
    if truncated {
        let mut cut = MAX_DIFF;
        while !diff.is_char_boundary(cut) {
            cut -= 1;
        }
        diff.truncate(cut);
    }
    Ok(json!({ "diff": diff, "truncated": truncated }))
}

/// A repository without commits has no HEAD: show only untracked files then.
fn futures_none() -> Result<String, String> {
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn status_and_diff_in_a_repo() {
        let dir = std::env::temp_dir().join(format!("volery-rpc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let allowed = vec![dir.to_string_lossy().into_owned()];
        let run = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap();
        run(&["init", "-q"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        run(&["add", "."]);
        run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"]);
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("new.txt"), "fresh\n").unwrap();
        let p = json!({ "cwd": dir });
        let s = git_status(&p, &allowed).await.unwrap();
        assert_eq!(s["files"].as_array().unwrap().len(), 2, "{s}");
        let d = git_diff(&p, &allowed).await.unwrap();
        let d = d["diff"].as_str().unwrap();
        assert!(d.contains("-one") && d.contains("+two") && d.contains("+fresh"), "{d}");
        let l = fs_list(&json!({ "path": dir }), &allowed).unwrap();
        assert_eq!(l["git"], true);
        assert!(fs_list(&json!({ "path": "/etc" }), &allowed).is_err(), "outside policy folders");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

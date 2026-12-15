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
const MAX_OUTPUT: usize = 64 * 1024;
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
        // Learning an agent's models needs the supervisor: answered here.
        // "Check again": finds agents installed since, and re-checks sign-ins.
        if method == "agents.refresh" {
            let found = config::detect_agents(&self.paths);
            if found != self.agents {
                self.agents = found;
                self.publish_status().await;
            }
            self.refresh_sign_in();
            let agents = self.agent_list();
            self.rpc_reply(from, id, Ok(json!({ "agents": agents })), false).await;
            return;
        }
        if method == "agents.probe" {
            let agent = params.get("agent").and_then(Value::as_str).unwrap_or_default().to_owned();
            let result = self.probe(&agent).map(|_| json!({ "probing": true }));
            self.rpc_reply(from, id, result, false).await;
            return;
        }
        let allowed = self.policy().allowed_cwds;
        let admin = self.roster.is_admin(&from);
        let agents = self.agent_list();
        let ev = self.ev_tx.clone();
        // Work happens off the main loop; the reply comes back as an event.
        tokio::spawn(async move {
            let result = match method.as_str() {
                "fs.list" => fs_list(&params, &allowed),
                "git.status" => git_status(&params, &allowed).await,
                "git.diff" => git_diff(&params, &allowed).await,
                "workspace.list" => Ok(workspace_list().await),
                // Changing things on the device: admins only.
                "workspace.archive" | "git.commit" | "git.push" | "gh.pr_create" | "shell.run" if !admin => Err("only admin browsers can do this".into()),
                "workspace.archive" => crate::workspaces::archive(str_param(&params, "id"), params.get("force").and_then(Value::as_bool).unwrap_or(false)).await.map(|_| json!({})),
                "git.commit" => git_commit(&params, &allowed).await,
                "git.push" => git_push(&params, &allowed).await,
                "gh.pr_create" => gh_pr_create(&params, &allowed).await,
                "gh.pr_status" => gh_pr_status(&params, &allowed).await,
                "shell.run" => shell_run(&params, &allowed).await,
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

/// A directory the browser may act on: inside the policy's folders, or a live workspace.
fn dir_for(params: &Value, allowed: &[String]) -> Result<std::path::PathBuf, String> {
    let p = str_param(params, "cwd");
    match config::resolve_cwd(p, allowed) {
        Ok(d) => Ok(d),
        Err(e) => crate::workspaces::containing(Path::new(p)).map(|w| std::path::PathBuf::from(w.path)).ok_or(e),
    }
}

async fn workspace_list() -> Value {
    let mut out = vec![];
    for w in crate::workspaces::load().into_iter().filter(|w| !w.archived) {
        let dir = Path::new(&w.path);
        let changed = git(dir, &["status", "--porcelain"]).await.map(|s| s.lines().count()).unwrap_or(0);
        let commits = git(dir, &["rev-list", "--count", &format!("{}..HEAD", w.base)]).await.ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
        out.push(json!({ "workspace": w, "changed": changed, "commits": commits }));
    }
    json!({ "workspaces": out })
}

fn text(params: &Value, key: &str, max: usize) -> Result<String, String> {
    let t = str_param(params, key).trim();
    if t.is_empty() || t.len() > max {
        return Err(format!("{key} is required (at most {max} characters)"));
    }
    Ok(t.to_owned())
}

async fn run_in(dir: &Path, prog: &str, args: &[&str], secs: u64) -> Result<(i32, String), String> {
    let out = tokio::time::timeout(
        Duration::from_secs(secs),
        tokio::process::Command::new(prog).current_dir(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| format!("{prog} took longer than {secs}s"))?
    .map_err(|e| format!("{prog}: {e}"))?;
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    if s.len() > MAX_OUTPUT {
        let mut cut = s.len() - MAX_OUTPUT;
        while !s.is_char_boundary(cut) {
            cut += 1;
        }
        s = format!("[… earlier output cut …]\n{}", &s[cut..]);
    }
    Ok((out.status.code().unwrap_or(-1), s))
}

async fn git_commit(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
    let msg = text(params, "message", 5000)?;
    git(&dir, &["add", "-A"]).await?;
    let (code, out) = run_in(&dir, "git", &["commit", "-m", &msg], 60).await?;
    if code != 0 {
        if out.contains("Author identity unknown") || out.contains("Please tell me who you are") {
            return Err("git on this device has no author set. Run `git config --global user.name \"Your Name\"` and `git config --global user.email you@example.com` there, then commit again.".into());
        }
        return Err(out.trim().to_owned());
    }
    Ok(json!({ "commit": git(&dir, &["rev-parse", "--short", "HEAD"]).await?.trim(), "output": out }))
}

async fn git_push(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
    let (code, out) = run_in(&dir, "git", &["push", "-u", "origin", "HEAD"], 120).await?;
    if code != 0 {
        return Err(out.trim().to_owned());
    }
    Ok(json!({ "output": out }))
}

/// Opens a pull request with the device's own `gh` (no forge credentials in Volery).
async fn gh_pr_create(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
    let title = text(params, "title", 300)?;
    let body = str_param(params, "body").to_owned();
    let (code, out) = run_in(&dir, "gh", &["pr", "create", "--title", &title, "--body", &body], 120).await?;
    if code != 0 {
        return Err(out.trim().to_owned());
    }
    let url = out.lines().rev().find(|l| l.starts_with("https://")).unwrap_or("").to_owned();
    Ok(json!({ "url": url, "output": out }))
}

async fn gh_pr_status(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
    let (code, out) = run_in(&dir, "gh", &["pr", "view", "--json", "url,state,title,statusCheckRollup"], 60).await?;
    if code != 0 {
        // No PR for this branch yet (or gh isn't set up): not an error for the UI.
        return Ok(json!({ "pr": null, "message": out.trim() }));
    }
    let v: Value = serde_json::from_str(&out).map_err(|_| "unexpected gh output".to_string())?;
    let checks: Vec<Value> = v["statusCheckRollup"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| json!({ "name": c["name"].as_str().or(c["context"].as_str()).unwrap_or("check"), "status": c["status"].as_str().unwrap_or(""), "conclusion": c["conclusion"].as_str().or(c["state"].as_str()).unwrap_or("") }))
        .collect();
    Ok(json!({ "pr": { "url": v["url"], "state": v["state"], "title": v["title"], "checks": checks } }))
}

/// Runs a command in a workspace or policy folder (the person's own browser asked).
async fn shell_run(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
    let cmd = text(params, "command", 4000)?;
    let secs = params.get("timeoutSecs").and_then(Value::as_u64).unwrap_or(120).clamp(1, 600);
    let started = std::time::Instant::now();
    let (code, out) = run_in(&dir, "sh", &["-c", &cmd], secs).await?;
    Ok(json!({ "exitCode": code, "output": out, "ms": started.elapsed().as_millis() as u64 }))
}

async fn git_status(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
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
    let dir = dir_for(params, allowed)?;
    // Against the workspace's base (everything the agent did), or HEAD.
    let base = match (str_param(params, "base"), crate::workspaces::containing(&dir)) {
        ("workspace", Some(w)) => w.base,
        ("" | "HEAD" | "workspace", _) => "HEAD".to_owned(),
        (b, _) => git(&dir, &["rev-parse", "--verify", &format!("{b}^{{commit}}")]).await.map_err(|_| format!("unknown base {b:?}"))?.trim().to_owned(),
    };
    let mut diff = git(&dir, &["diff", &base, "--no-color", "--no-ext-diff"]).await.or_else(|_| futures_none())?;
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
        let r = shell_run(&json!({ "cwd": dir, "command": "echo hi; exit 3" }), &allowed).await.unwrap();
        assert_eq!((r["exitCode"].as_i64(), r["output"].as_str()), (Some(3), Some("hi\n")));
        let c = git_commit(&json!({ "cwd": dir, "message": "agent work" }), &allowed).await;
        // A machine without a git identity can't commit; either way nothing is left half-done.
        if let Ok(c) = c {
            assert!(!c["commit"].as_str().unwrap().is_empty());
            assert!(git_status(&p, &allowed).await.unwrap()["files"].as_array().unwrap().is_empty());
        }
        assert!(shell_run(&json!({ "cwd": "/etc", "command": "true" }), &allowed).await.is_err(), "outside policy folders");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

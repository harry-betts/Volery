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
/// New files larger than this are listed in a review, not shown.
const MAX_NEW_FILE: u64 = 256 * 1024;
/// New files shown in a review at most.
const MAX_NEW_FILES: usize = 200;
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
        self.seen.note(&env.header);
        // Newer browsers can read an answer meant only for them.
        if params.get("_private").and_then(Value::as_bool) == Some(true) {
            if self.private_replies.len() > 100_000 {
                self.private_replies.clear();
            }
            self.private_replies.insert((env.header.from, id.clone()));
        }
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
        let admin = self.roster.is_admin(&from);
        if method.starts_with("update.") {
            let result = self.update_rpc(&method, &params, admin);
            self.rpc_reply(from, id, result, false).await;
            return;
        }
        if method.starts_with("schedule.") {
            let dir = self.paths.dir.clone();
            let result = match method.as_str() {
                "schedule.list" => Ok(json!({ "schedules": crate::schedules::load(&dir), "utcOffset": crate::schedules::local_offset() })),
                "schedule.save" | "schedule.remove" | "schedule.run" if !admin => Err("Only an admin can change scheduled checks.".into()),
                "schedule.save" => crate::schedules::upsert(&dir, params.get("schedule").unwrap_or(&Value::Null), crate::run::now_secs()).map(|s| json!({ "schedule": s })),
                "schedule.remove" => crate::schedules::remove(&dir, str_param(&params, "id")).map(|_| json!({})),
                "schedule.run" => self.run_schedule(str_param(&params, "id")).await.map(|session| json!({ "session": session })),
                m => Err(format!("This device's voleryd doesn't support {m:?} yet. Update voleryd on the device.")),
            };
            if method != "schedule.list" && result.is_ok() {
                self.publish_status().await;
            }
            self.rpc_reply(from, id, result, false).await;
            return;
        }
        // What a person does on the device from the app belongs in its log too.
        if admin && method == "shell.run" {
            let e = crate::activity::Entry { at: crate::run::now_secs(), session: String::new(), chat: "Run a command".into(), kind: "command".into(), summary: str_param(&params, "command").chars().take(4000).collect(), status: "completed".into(), detail: "run by an admin from the app".into() };
            crate::activity::append(&self.paths.dir, &e);
        }
        if method == "activity.list" {
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
            let before = params.get("before").and_then(Value::as_u64);
            let result = Ok(crate::activity::list(&self.paths.dir, limit, before));
            self.rpc_reply(from, id, result, false).await;
            return;
        }
        if method.starts_with("always_allow.") {
            let dir = &self.paths.dir;
            let result = match method.as_str() {
                "always_allow.list" => Ok(crate::allowlist::list(dir)),
                "always_allow.remove" if admin => crate::allowlist::remove(dir, str_param(&params, "kind"), str_param(&params, "summary")),
                "always_allow.remove" => Err("Only an admin can change this.".into()),
                m => Err(format!("This device's voleryd doesn't support {m:?} yet. Update voleryd on the device.")),
            };
            self.rpc_reply(from, id, result.map(|entries| json!({ "entries": entries })), false).await;
            return;
        }
        let allowed = self.policy().allowed_cwds;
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
                "workspace.archive" | "git.commit" | "git.push" | "gh.pr_create" | "shell.run" if !admin => Err("Only an admin can do this. Ask an admin of this account, or ask them to make this browser an admin.".into()),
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
                "orchestrator.set" => Err("Only an admin can change the built-in orchestrator.".into()),
                m => Err(format!("This device's voleryd doesn't support {m:?} yet. Update voleryd on the device.")),
            };
            let redetect = method == "orchestrator.set";
            let _ = ev.send(Ev::RpcDone { to: from, id, result, redetect });
        });
    }

    fn update_rpc(&mut self, method: &str, params: &Value, admin: bool) -> Result<Value, String> {
        if method != "update.status" && !admin {
            return Err("Only an admin can change how this device updates.".into());
        }
        match method {
            "update.status" => {}
            "update.set" => {
                use crate::update::Mode;
                let mode = match (params.get("mode"), params.get("auto").and_then(Value::as_bool)) {
                    (Some(m), _) => serde_json::from_value::<Mode>(m.clone()).map_err(|_| "mode must be patch, server or never")?,
                    // A web app from 0.1.2.
                    (None, Some(auto)) => if auto { Mode::Patch } else { Mode::Never },
                    (None, None) => return Err("mode must be patch, server or never".into()),
                };
                self.updater.set_mode(mode)?;
                if mode != Mode::Never {
                    self.updater.check(false, self.ev_tx.clone());
                }
            }
            "update.now" => self.updater.check(true, self.ev_tx.clone()),
            // Pin (or unpin) the key releases must be signed by: from then on,
            // updates come only from the server's signed downloads.
            "update.set_release_key" => {
                let key = params.get("key").and_then(Value::as_str).filter(|k| !k.trim().is_empty()).map(str::to_owned);
                let mut state = self.paths.state().ok_or("The device couldn't read its settings.")?;
                self.updater.set_release_key(key.clone())?;
                state.release_key = self.updater.release_key();
                self.paths.save_state(&state).map_err(|e| format!("The device couldn't save the key: {e}"))?;
                if key.is_some() {
                    self.updater.check(false, self.ev_tx.clone());
                }
            }
            "update.restart_chats" => {
                if self.agents_busy() {
                    return Err("An agent on this device is in the middle of something. Wait for it to finish, then try again.".into());
                }
                crate::sessiond::restart();
            }
            m => return Err(format!("This device's voleryd doesn't support {m:?} yet. Update voleryd on the device.")),
        }
        Ok(self.updater.status())
    }

    pub(crate) async fn rpc_reply(&mut self, to: Id, id: String, result: Result<Value, String>, redetect: bool) {
        let redetect = redetect && result.is_ok();
        let (result, error) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        let targets = if self.private_replies.remove(&(to, id.clone())) { session::endpoint_targets(&self.roster, &[to]).unwrap_or_default() } else { self.client_targets() };
        let p = Payload::RpcReply { id, result, error };
        match session::seal_direct(self.account, &self.me, Recipients { endpoints: vec![to], clients: false }, Kind::RpcReply, &targets, &p) {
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

/// Like [`git`], but reads at most `limit` bytes of output (then stops git), so
/// a huge diff can't fill the device's memory. Returns the output and whether it was cut.
async fn git_limited(dir: &Path, args: &[&str], limit: usize) -> Result<(String, bool), String> {
    use tokio::io::AsyncReadExt;
    let mut child = tokio::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("git: {e}"))?;
    let (stdout, stderr) = (child.stdout.take().ok_or("git: no output")?, child.stderr.take().ok_or("git: no output")?);
    // stderr on the side: it ends when git does (also when it is stopped early).
    let err = tokio::spawn(async move {
        let mut e = Vec::new();
        let _ = stderr.take(64 * 1024).read_to_end(&mut e).await;
        e
    });
    let work = async {
        let mut out = Vec::new();
        stdout.take(limit as u64 + 1).read_to_end(&mut out).await.map_err(|e| format!("git: {e}"))?;
        if out.len() > limit {
            out.truncate(limit);
            let _ = child.start_kill();
            return Ok((out, true));
        }
        let status = child.wait().await.map_err(|e| format!("git: {e}"))?;
        let err = err.await.unwrap_or_default();
        // `git diff --no-index` exits 1 when files differ.
        if !status.success() && status.code() != Some(1) {
            return Err(String::from_utf8_lossy(&err).trim().to_owned());
        }
        Ok((out, false))
    };
    let (out, cut) = tokio::time::timeout(GIT_TIMEOUT, work).await.map_err(|_| "git took too long".to_string())??;
    Ok((String::from_utf8_lossy(&out).into_owned(), cut))
}

fn human_size(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n => format!("{} KB", n.div_ceil(1024)),
    }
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
        return Err(format!("A {key} is needed (at most {max} characters)."));
    }
    Ok(t.to_owned())
}

async fn run_in(dir: &Path, prog: &str, args: &[&str], secs: u64) -> Result<(i32, String), String> {
    let mut cmd = tokio::process::Command::new(prog);
    cmd.current_dir(dir).args(args);
    run_cmd(cmd, prog, secs).await
}

/// A command line typed by the person, run by the device's shell: `sh -c`,
/// or `cmd /C` on Windows (where `&&` works; Windows PowerShell's doesn't).
async fn run_shell(dir: &Path, line: &str, secs: u64) -> Result<(i32, String), String> {
    #[cfg(windows)]
    {
        let mut cmd = tokio::process::Command::new(std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()));
        // As typed: cmd.exe doesn't follow the usual argument quoting.
        cmd.current_dir(dir).raw_arg("/d /s /c \"").raw_arg(line).raw_arg("\"");
        run_cmd(cmd, "cmd", secs).await
    }
    #[cfg(not(windows))]
    {
        run_in(dir, "sh", &["-c", line], secs).await
    }
}

async fn run_cmd(mut cmd: tokio::process::Command, prog: &str, secs: u64) -> Result<(i32, String), String> {
    crate::procs::own_group(&mut cmd);
    let mut child = cmd.env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true).spawn().map_err(|e| format!("{prog}: {e}"))?;
    let tree = crate::procs::Tree::of(&child);
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let run = async { tokio::join!(child.wait(), tail_of(out), tail_of(err)) };
    let Ok((status, (out, cut_out), (err, cut_err))) = tokio::time::timeout(Duration::from_secs(secs), run).await else {
        tree.kill();
        return Err(format!("{prog} took longer than {secs}s"));
    };
    let status = status.map_err(|e| format!("{prog}: {e}"))?;
    let mut bytes = out;
    bytes.extend(err);
    let mut cut = cut_out || cut_err;
    if bytes.len() > MAX_OUTPUT {
        bytes.drain(..bytes.len() - MAX_OUTPUT);
        cut = true;
    }
    let s = String::from_utf8_lossy(&bytes);
    let s = if cut { format!("[… earlier output cut …]\n{s}") } else { s.into_owned() };
    Ok((status.code().unwrap_or(-1), s))
}

/// The end of a command's output, however much it prints, and whether anything was dropped.
async fn tail_of(pipe: Option<impl tokio::io::AsyncRead + Unpin>) -> (Vec<u8>, bool) {
    use tokio::io::AsyncReadExt;
    let Some(mut pipe) = pipe else { return (vec![], false) };
    let (mut kept, mut cut, mut chunk) = (Vec::new(), false, [0u8; 8192]);
    while let Ok(n @ 1..) = pipe.read(&mut chunk).await {
        kept.extend_from_slice(&chunk[..n]);
        if kept.len() > MAX_OUTPUT * 2 {
            kept.drain(..kept.len() - MAX_OUTPUT);
            cut = true;
        }
    }
    (kept, cut)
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
    let v: Value = serde_json::from_str(&out).map_err(|_| "The GitHub CLI (gh) gave an answer Volery couldn't read.".to_string())?;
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
    let (code, out) = run_shell(&dir, &cmd, secs).await?;
    Ok(json!({ "exitCode": code, "output": out, "ms": started.elapsed().as_millis() as u64 }))
}

async fn git_status(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
    // -z: paths come unquoted (spaces, accents) and a rename's old path separately.
    let out = git(&dir, &["status", "--porcelain=v1", "-z", "--branch", "--untracked-files=all"]).await?;
    let mut branch = None;
    let mut files = vec![];
    let mut entries = out.split('\0');
    while let Some(e) = entries.next() {
        if let Some(b) = e.strip_prefix("## ") {
            branch = Some(b.to_owned());
            continue;
        }
        let (Some(xy), Some(path)) = (e.get(..2), e.get(3..)) else { continue };
        if path.is_empty() {
            continue;
        }
        let from = if xy.contains(['R', 'C']) { entries.next() } else { None };
        files.push(json!({ "status": xy.trim(), "path": path, "from": from }));
    }
    Ok(json!({ "branch": branch, "files": files }))
}

async fn git_diff(params: &Value, allowed: &[String]) -> Result<Value, String> {
    let dir = dir_for(params, allowed)?;
    // Against the workspace's base (everything the agent did), or HEAD.
    let base = match (str_param(params, "base"), crate::workspaces::containing(&dir)) {
        ("workspace", Some(w)) => w.base,
        ("" | "HEAD" | "workspace", _) => "HEAD".to_owned(),
        (b, _) => git(&dir, &["rev-parse", "--verify", &format!("{b}^{{commit}}")]).await.map_err(|_| format!("{b:?} isn't a branch or commit in this repository."))?.trim().to_owned(),
    };
    // Paths unquoted (accents) in the diff headers.
    let q = ["-c", "core.quotePath=false"];
    let (mut diff, mut truncated) = git_limited(&dir, &[&q[..], &["diff", &base, "--no-color", "--no-ext-diff"]].concat(), MAX_DIFF).await.or_else(|_| futures_none().map(|d| (d, false)))?;
    let untracked = git(&dir, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;
    let untracked: Vec<&str> = untracked.split('\0').filter(|f| !f.is_empty()).collect();
    truncated |= untracked.len() > MAX_NEW_FILES;
    for f in untracked.into_iter().take(MAX_NEW_FILES) {
        if truncated || diff.len() >= MAX_DIFF {
            truncated = true;
            break;
        }
        let size = std::fs::symlink_metadata(dir.join(f)).map(|m| m.len()).unwrap_or(0);
        if size > MAX_NEW_FILE {
            // Listed, not read: a huge generated file mustn't fill the device's memory.
            diff.push_str(&format!("diff --git a/{f} b/{f}\nnew file mode 100644\n (new file, {}: too large to show)\n", human_size(size)));
            continue;
        }
        if let Ok((d, cut)) = git_limited(&dir, &[&q[..], &["diff", "--no-color", "--no-index", "--", "/dev/null", f]].concat(), MAX_DIFF - diff.len()).await {
            diff.push_str(&d);
            truncated |= cut;
        }
    }
    if diff.len() > MAX_DIFF {
        truncated = true;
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
        std::fs::write(dir.join("café notes.md"), "accent\n").unwrap();
        std::fs::write(dir.join("big.log"), vec![b'x'; MAX_NEW_FILE as usize + 1]).unwrap();
        let p = json!({ "cwd": dir });
        let s = git_status(&p, &allowed).await.unwrap();
        let files = s["files"].as_array().unwrap();
        assert_eq!(files.len(), 4, "{s}");
        assert!(files.iter().any(|f| f["path"] == "café notes.md" && f["status"] == "??"), "{s}");
        let d = git_diff(&p, &allowed).await.unwrap();
        assert_eq!(d["truncated"], false);
        let d = d["diff"].as_str().unwrap();
        assert!(d.contains("-one") && d.contains("+two") && d.contains("+fresh"), "{d}");
        assert!(d.contains("b/café notes.md") && d.contains("+accent"), "{d}");
        assert!(d.contains("b/big.log\nnew file mode 100644\n (new file, 257 KB: too large to show)"), "{d}");
        assert!(!d.contains("xxxx"), "large new files aren't read");
        let (head, cut) = git_limited(&dir, &["diff", "HEAD"], 10).await.unwrap();
        assert_eq!((head.as_str(), cut), ("diff --git", true), "output is cut at the limit");
        std::fs::remove_file(dir.join("big.log")).unwrap();
        std::fs::remove_file(dir.join("café notes.md")).unwrap();
        // A rename reports both paths.
        run(&["mv", "a.txt", "b.txt"]);
        let s = git_status(&p, &allowed).await.unwrap();
        assert!(s["files"].as_array().unwrap().iter().any(|f| f["path"] == "b.txt" && f["from"] == "a.txt" && f["status"].as_str().is_some_and(|s| s.starts_with('R'))), "{s}");
        run(&["mv", "b.txt", "a.txt"]);
        let l = fs_list(&json!({ "path": dir }), &allowed).unwrap();
        assert_eq!(l["git"], true);
        assert!(fs_list(&json!({ "path": "/etc" }), &allowed).is_err(), "outside policy folders");
        // The device's own shell: sh, or cmd on Windows.
        let line = if cfg!(windows) { "echo hi& exit 3" } else { "echo hi; exit 3" };
        let r = shell_run(&json!({ "cwd": dir, "command": line }), &allowed).await.unwrap();
        assert_eq!((r["exitCode"].as_i64(), r["output"].as_str().map(str::trim_end)), (Some(3), Some("hi")));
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

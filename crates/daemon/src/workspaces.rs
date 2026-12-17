//! Coding workspaces (DESIGN.md §9): a `git worktree` of a repository on its
//! own branch, so parallel agents never edit the same checkout. The base commit
//! is recorded so reviews show exactly what the agent changed.
//!
//! Stored in `workspaces.json` in the state directory; worktrees live under
//! `worktrees/` there. Archiving removes the worktree (the branch stays).

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::config;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    /// Repository top-level directory.
    pub repo: String,
    pub branch: String,
    /// Commit the branch started from.
    pub base: String,
    /// The worktree.
    pub path: String,
    pub created: u64,
    #[serde(default)]
    pub archived: bool,
    /// Sessions opened in it (hex ids), oldest first.
    #[serde(default)]
    pub sessions: Vec<String>,
}

fn file() -> PathBuf {
    config::home().join("workspaces.json")
}

pub fn load() -> Vec<Workspace> {
    std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save(all: &[Workspace]) -> Result<(), String> {
    static WRITE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = file().with_extension(format!("{}-{n}.tmp", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let bytes = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
    o.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, &bytes)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file()).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Load, change and save `workspaces.json` as one step: changes from the main
/// loop and from RPC tasks (archiving) never overwrite each other.
fn update<R>(f: impl FnOnce(&mut Vec<Workspace>) -> R) -> Result<R, String> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load();
    let r = f(&mut all);
    save(&all)?;
    Ok(r)
}

pub async fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = tokio::time::timeout(
        Duration::from_secs(60),
        tokio::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| "git took too long".to_string())?
    .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Creates a workspace for `repo` on `branch` (from `base`, default HEAD).
pub async fn create(repo: &Path, branch: &str, base: Option<&str>) -> Result<Workspace, String> {
    let top = PathBuf::from(git(repo, &["rev-parse", "--show-toplevel"]).await.map_err(|_| format!("{} isn't a git repository", repo.display()))?);
    git(&top, &["check-ref-format", "--branch", branch]).await.map_err(|_| format!("{branch:?} isn't a valid branch name"))?;
    if branch.starts_with('-') {
        return Err(format!("{branch:?} isn't a valid branch name"));
    }
    let id = hex::encode(volery_crypto::rng::random_array::<6>().map_err(|e| e.to_string())?);
    let name = top.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
    let path = config::home().join("worktrees").join(format!("{name}-{id}"));
    std::fs::create_dir_all(path.parent().expect("has parent")).map_err(|e| e.to_string())?;
    let p = path.to_string_lossy().into_owned();
    let exists = git(&top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).await.is_ok();
    let base_commit = if exists {
        // Review against where the branch left its upstream (or the repo's HEAD).
        let head = git(&top, &["rev-parse", "HEAD"]).await?;
        git(&top, &["merge-base", &head, branch]).await.unwrap_or(head)
    } else {
        git(&top, &["rev-parse", "--verify", &format!("{}^{{commit}}", base.unwrap_or("HEAD"))]).await.map_err(|_| format!("{:?} isn't a branch or commit in this repository", base.unwrap_or("HEAD")))?
    };
    if exists {
        git(&top, &["worktree", "add", "--", &p, branch]).await?;
    } else {
        git(&top, &["worktree", "add", "-b", branch, "--", &p, &base_commit]).await?;
    }
    let ws = Workspace { id, repo: top.to_string_lossy().into_owned(), branch: branch.to_owned(), base: base_commit, path: p, created: volery_core::now_ms(), archived: false, sessions: vec![] };
    update(|all| all.push(ws.clone()))?;
    Ok(ws)
}

pub fn find(id: &str) -> Option<Workspace> {
    load().into_iter().find(|w| w.id == id && !w.archived)
}

/// The live workspace containing `dir`, if any.
pub fn containing(dir: &Path) -> Option<Workspace> {
    let dir = dir.canonicalize().ok()?;
    load().into_iter().find(|w| !w.archived && Path::new(&w.path).canonicalize().is_ok_and(|p| dir.starts_with(p)))
}

pub fn add_session(id: &str, session: &str) {
    let _ = update(|all| {
        if let Some(w) = all.iter_mut().find(|w| w.id == id) {
            w.sessions.push(session.to_owned());
        }
    });
}

/// Removes the worktree. Refuses uncommitted changes unless `force`. A
/// workspace whose repository or folder was deleted by hand can still be archived.
pub async fn archive(id: &str, force: bool) -> Result<(), String> {
    let w = load().into_iter().find(|w| w.id == id && !w.archived).ok_or("unknown workspace")?;
    let (repo, path) = (Path::new(&w.repo), Path::new(&w.path));
    if !repo.is_dir() {
        // The repository is gone: git can't help. Only our own worktree folder is removed, and only when asked.
        if path.exists() {
            let ours = path.canonicalize().ok().zip(config::home().join("worktrees").canonicalize().ok()).is_some_and(|(p, root)| p.starts_with(root));
            if !ours {
                return Err(format!("the repository {} was deleted, and Volery didn't create the folder {}, so it won't delete it. Delete or move it yourself, then archive again", w.repo, w.path));
            }
            if !force {
                return Err(format!("the repository {} no longer exists. Archive anyway to delete the workspace's folder {}", w.repo, w.path));
            }
            std::fs::remove_dir_all(path).map_err(|e| format!("{}: {e}", w.path))?;
        }
    } else if !path.exists() {
        // The worktree folder was deleted by hand: let git forget it.
        let _ = git(repo, &["worktree", "prune"]).await;
    } else {
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.extend(["--", &w.path]);
        git(repo, &args).await.map_err(|e| if e.contains("modified or untracked") { "the workspace has uncommitted changes (archive anyway to discard them)".into() } else { e })?;
    }
    // Reloaded: workspaces created meanwhile are kept.
    update(|all| {
        if let Some(w) = all.iter_mut().find(|w| w.id == id) {
            w.archived = true;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn worktree_lifecycle() {
        let root = std::env::temp_dir().join(format!("volery-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        // SAFETY of env: tests in this module run in one process; the state dir is per test run.
        unsafe { std::env::set_var("VOLERY_HOME", root.join("home")) };
        let g = |args: &[&str]| std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
        g(&["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"]);

        let w = create(&repo, "feature/x", None).await.unwrap();
        assert!(Path::new(&w.path).join("a.txt").exists());
        assert_eq!(git(Path::new(&w.path), &["branch", "--show-current"]).await.unwrap(), "feature/x");
        assert!(containing(&Path::new(&w.path).join(".")).is_some());
        assert!(create(&repo, "-evil", None).await.is_err());
        std::fs::write(Path::new(&w.path).join("b.txt"), "new\n").unwrap();
        assert!(archive(&w.id, false).await.is_err(), "dirty worktrees aren't removed silently");
        archive(&w.id, true).await.unwrap();
        assert!(!Path::new(&w.path).exists());
        assert!(find(&w.id).is_none());
        // The branch survives.
        assert!(git(&repo, &["rev-parse", "--verify", "refs/heads/feature/x"]).await.is_ok());

        // Folder deleted by hand: still archivable.
        let w2 = create(&repo, "feature/y", None).await.unwrap();
        add_session(&w2.id, "s1");
        assert_eq!(find(&w2.id).unwrap().sessions, ["s1"]);
        std::fs::remove_dir_all(&w2.path).unwrap();
        archive(&w2.id, false).await.unwrap();
        assert!(find(&w2.id).is_none());
        // Repository deleted: asks first, then removes our folder.
        let w3 = create(&repo, "feature/z", None).await.unwrap();
        std::fs::remove_dir_all(&repo).unwrap();
        assert!(archive(&w3.id, false).await.unwrap_err().contains("no longer exists"));
        archive(&w3.id, true).await.unwrap();
        assert!(!Path::new(&w3.path).exists() && find(&w3.id).is_none());
        assert_eq!(load().len(), 3, "every record kept");
        let _ = std::fs::remove_dir_all(&root);
    }
}

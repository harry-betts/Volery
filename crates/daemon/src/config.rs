//! On-disk state, agent detection and host facts.
//!
//! State directory: `$VOLERY_HOME`, else `$XDG_CONFIG_HOME/volery`, else
//! `~/.config/volery`. Secrets are written with mode 0600.

use std::{io::Write, path::PathBuf};

use serde::{Deserialize, Serialize};
use volery_core::keys::Identity;
use volery_protocol::{
    payload::{AgentInfo, DevicePolicy, Load},
    roster::SignedRoster,
};

pub fn home() -> PathBuf {
    if let Ok(h) = std::env::var("VOLERY_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config")
    });
    base.join("volery")
}

/// Joined-account state (non-secret).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub server: String,
    pub account: String,
    #[serde(alias = "ark_fpr")]
    pub account_fpr: String,
    pub name: String,
    /// Release signing key pinned from the join code (hex); updates must be signed by it.
    #[serde(default)]
    pub release_key: Option<String>,
}

pub struct Paths {
    pub dir: PathBuf,
}

impl Paths {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
    fn p(&self, f: &str) -> PathBuf {
        self.dir.join(f)
    }

    pub fn write_secret(&self, f: &str, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.p(f);
        let tmp = path.with_extension("tmp");
        {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            let mut file = o.open(&tmp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        std::fs::rename(tmp, path)
    }

    pub fn identity(&self) -> Option<Identity> {
        Identity::import(&std::fs::read(self.p("identity.cbor")).ok()?).ok()
    }
    pub fn save_identity(&self, id: &Identity) -> std::io::Result<()> {
        self.write_secret("identity.cbor", &id.export())
    }

    pub fn state(&self) -> Option<State> {
        serde_json::from_slice(&std::fs::read(self.p("state.json")).ok()?).ok()
    }
    pub fn save_state(&self, s: &State) -> std::io::Result<()> {
        self.write_secret("state.json", &serde_json::to_vec_pretty(s).expect("json"))
    }

    pub fn roster_chain(&self) -> Option<Vec<SignedRoster>> {
        let b = std::fs::read(self.p("roster.cbor")).ok()?;
        ciborium_from(&b)
    }
    pub fn save_roster_chain(&self, chain: &[SignedRoster]) -> std::io::Result<()> {
        self.write_secret("roster.cbor", &ciborium_to(&chain))
    }

    /// Policy last received from the account (already signature-checked).
    pub fn remote_policy(&self) -> DevicePolicy {
        std::fs::read(self.p("policy.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save_remote_policy(&self, p: &DevicePolicy) -> std::io::Result<()> {
        self.write_secret("policy.json", &serde_json::to_vec_pretty(p).expect("json"))
    }

    /// Local restrictions; only ever makes the remote policy stricter. Edit by hand.
    pub fn local_policy(&self) -> DevicePolicy {
        let p = self.p("policy.local.json");
        match std::fs::read(&p) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                tracing::error!("{}: {e}; refusing everything until fixed", p.display());
                DevicePolicy { allowed_agents: vec!["__none__".into()], max_sessions: 0, orchestrator_may_start: false, ..Default::default() }
            }),
            Err(_) => DevicePolicy {
                // Permissive local defaults: the account policy decides unless you write this file.
                allowed_agents: vec![],
                allowed_cwds: vec![],
                max_sessions: u32::MAX,
                orchestrator_may_start: true,
                default_permission: volery_protocol::payload::PermissionDefault::Allow,
                orchestrated_permission: volery_protocol::payload::PermissionDefault::Allow,
                auto_allow_kinds: ["read", "search", "think", "fetch", "edit", "execute", "delete", "move", "other"].map(String::from).to_vec(),
                approval_timeout_secs: u32::MAX,
            },
        }
    }

    pub fn agents_file(&self) -> PathBuf {
        self.p("agents.json")
    }
}

fn ciborium_to<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    // serde_json would also do; CBOR keeps signed roster bytes exact.
    serde_json::to_writer(&mut out, v).expect("json");
    out
}
fn ciborium_from<T: for<'de> Deserialize<'de>>(b: &[u8]) -> Option<T> {
    serde_json::from_slice(b).ok()
}

// ---- agents ----------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentSpec {
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct AgentsFile {
    #[serde(default)]
    agents: Vec<AgentSpec>,
    #[serde(default)]
    disable: Vec<String>,
}

pub fn which(prog: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(prog)).find(|p| p.is_file())
}

fn spec(id: &str, name: &str, cmd: &[&str]) -> AgentSpec {
    AgentSpec { id: id.into(), name: name.into(), command: cmd.iter().map(|s| s.to_string()).collect() }
}

/// Agents available on this machine: built-in detection, then `agents.json`
/// overrides (same id replaces), minus `disable`.
pub fn detect_agents(paths: &Paths) -> Vec<AgentSpec> {
    let npx = which("npx").is_some();
    let mut v = Vec::new();
    // npx versions are pinned: a fresh `@latest` on every session would let
    // whoever controls the package registry change what runs on your machine.
    if which("claude-agent-acp").is_some() {
        v.push(spec("claude-code", "Claude Code", &["claude-agent-acp"]));
    } else if which("claude").is_some() && npx {
        v.push(spec("claude-code", "Claude Code", &["npx", "-y", "@agentclientprotocol/claude-agent-acp@0.117.1"]));
    }
    if which("codex-acp").is_some() {
        v.push(spec("codex", "Codex", &["codex-acp"]));
    } else if which("codex").is_some() && npx {
        v.push(spec("codex", "Codex", &["npx", "-y", "@agentclientprotocol/codex-acp@2.15.0"]));
    }
    for (bin, id, name, args) in [
        ("hermes", "hermes", "Hermes", &["acp"][..]),
        ("opencode", "opencode", "OpenCode", &["acp"][..]),
        ("openclaw", "openclaw", "OpenClaw", &["acp"][..]),
        ("goose", "goose", "Goose", &["acp"][..]),
        ("gemini", "gemini", "Gemini CLI", &["--experimental-acp"][..]),
    ] {
        if which(bin).is_some() {
            let mut cmd = vec![bin];
            cmd.extend_from_slice(args);
            v.push(spec(id, name, &cmd));
        }
    }
    // The built-in orchestrator, once a model is configured (Device settings → Orchestrator).
    if let Some(c) = crate::byok::load_config() {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "voleryd".into());
        v.push(AgentSpec { id: crate::byok::AGENT_ID.into(), name: format!("Volery orchestrator ({})", c.model), command: vec![exe, "orchestrator-agent".into()] });
    }
    if std::env::var("VOLERY_MOCK_AGENT").is_ok_and(|v| v == "1") {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "voleryd".into());
        v.push(AgentSpec { id: "mock".into(), name: "Mock agent".into(), command: vec![exe, "mock-agent".into()] });
    }
    if let Ok(b) = std::fs::read(paths.agents_file()) {
        match serde_json::from_slice::<AgentsFile>(&b) {
            Ok(f) => {
                for a in f.agents {
                    v.retain(|x| x.id != a.id);
                    v.push(a);
                }
                v.retain(|x| !f.disable.contains(&x.id));
            }
            Err(e) => tracing::error!("{}: {e}", paths.agents_file().display()),
        }
    }
    v
}

pub fn agent_infos(specs: &[AgentSpec]) -> Vec<AgentInfo> {
    specs.iter().map(|s| AgentInfo { id: s.id.clone(), name: s.name.clone(), version: None }).collect()
}

// ---- host facts ------------------------------------------------------------

pub fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::process::Command::new("hostname").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()))
        .unwrap_or_else(|| "unknown".into())
}

pub fn os_name() -> String {
    if let Ok(s) = std::fs::read_to_string("/etc/os-release") {
        for l in s.lines() {
            if let Some(v) = l.strip_prefix("PRETTY_NAME=") {
                return v.trim_matches('"').to_owned();
            }
        }
    }
    std::env::consts::OS.to_owned()
}

pub fn load() -> Option<Load> {
    let la: f64 = std::fs::read_to_string("/proc/loadavg").ok()?.split_whitespace().next()?.parse().ok()?;
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
    let mem = std::fs::read_to_string("/proc/meminfo").ok()?;
    let field = |k: &str| mem.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok());
    let (total, avail) = (field("MemTotal:")?, field("MemAvailable:")?);
    let df = std::process::Command::new("df").args(["-P", "/"]).output().ok()?;
    let disk = String::from_utf8_lossy(&df.stdout).lines().nth(1)?.split_whitespace().nth(4)?.trim_end_matches('%').parse::<u8>().ok()?;
    Some(Load {
        cpu: ((la / cores) * 100.0).clamp(0.0, 100.0) as u8,
        mem: (((total - avail) / total) * 100.0).clamp(0.0, 100.0) as u8,
        disk,
    })
}

/// Resolves a requested working directory against policy. `allowed` empty means
/// "the home directory and below".
pub fn resolve_cwd(requested: &str, allowed: &[String]) -> Result<PathBuf, String> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()));
    let want = if requested.trim().is_empty() {
        home.clone()
    } else if let Some(rest) = requested.strip_prefix("~/") {
        home.join(rest)
    } else if requested == "~" {
        home.clone()
    } else {
        PathBuf::from(requested)
    };
    let want = want.canonicalize().map_err(|e| format!("{}: {e}", want.display()))?;
    let roots: Vec<PathBuf> = if allowed.is_empty() {
        vec![home]
    } else {
        allowed.iter().map(|a| if let Some(r) = a.strip_prefix("~/") { PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(r) } else { PathBuf::from(a) }).collect()
    };
    if roots.iter().filter_map(|r| r.canonicalize().ok()).any(|r| want.starts_with(&r)) {
        Ok(want)
    } else {
        Err(format!("{} is outside the folders this device allows", want.display()))
    }
}

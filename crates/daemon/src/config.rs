//! On-disk state, agent detection and host facts.
//!
//! State directory: `$VOLERY_HOME`, else `$XDG_CONFIG_HOME/volery`, else
//! `~/.config/volery` (Windows: `%APPDATA%\Volery`). Secrets are written with
//! mode 0600 (on Windows the user's profile folder keeps them private).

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
    #[cfg(windows)]
    if let Some(a) = std::env::var_os("APPDATA") {
        return PathBuf::from(a).join("Volery");
    }
    let base = std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config")
    });
    base.join("volery")
}

/// The user's home folder: `$HOME`, or `%USERPROFILE%` on Windows.
pub fn user_home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// A canonical path without Windows' `\\?\` prefix where it isn't needed
/// (`cmd.exe` and some tools can't use such a folder as their current one).
pub fn plain_path(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return PathBuf::from(rest);
        }
    }
    p
}

/// Creates the state folder, readable only by its owner.
pub fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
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

/// The state files that belong to the account this machine joined.
pub const ACCOUNT_FILES: &[&str] = &[
    "identity.cbor",
    "state.json",
    "sessions.json",
    "roster.cbor",
    "policy.json",
    "push.json",
    "join-pending.json",
    "schedules.json",
    "always-allow.json",
    "activity.jsonl",
    "orchestrator.json",
    "workspaces.json",
    "seen.json",
    "policy-time",
];

impl Paths {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
    fn p(&self, f: &str) -> PathBuf {
        self.dir.join(f)
    }

    pub fn write_secret(&self, f: &str, bytes: &[u8]) -> std::io::Result<()> {
        private_dir(&self.dir)?;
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

    /// Deletes everything tied to the account (keys, roster, policy, sessions,
    /// browsers' push subscriptions): the machine no longer belongs to it.
    /// `voleryd leave` and a removed device both use this one list.
    pub fn forget_account(&self) {
        for f in ACCOUNT_FILES {
            let _ = std::fs::remove_file(self.p(f));
        }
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

    /// Notes when the policy now arriving was made. False: one made later is already in force.
    pub fn note_policy_time(&self, ts: u64) -> bool {
        let newest = std::fs::read_to_string(self.p("policy-time")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
        // One dated in the future would lock out every policy made after it (and each
        // admin's copy is delivered again on every connect), so it doesn't count at all.
        if ts < newest || ts > volery_core::now_ms() + 24 * 60 * 60_000 {
            return false;
        }
        if ts > newest {
            let _ = self.write_secret("policy-time", ts.to_string().as_bytes());
        }
        true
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
            Ok(b) => serde_json::from_slice(&b).map(|mut policy: DevicePolicy| {
                // A file that says "ask" and was written before there were two kinds of asking means all of it.
                let said = serde_json::from_slice::<serde_json::Value>(&b).is_ok_and(|v| v.get("orchestrated_ask_all").is_some());
                if !said && policy.orchestrated_permission == volery_protocol::payload::PermissionDefault::Ask {
                    policy.orchestrated_ask_all = true;
                }
                policy
            }).unwrap_or_else(|e| {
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
                orchestrated_ask_all: false,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentSpec {
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
    /// Signs the agent in to its provider (run in a terminal from the web app).
    #[serde(default)]
    pub login: Option<Vec<String>>,
    /// How to tell whether the agent is signed in: a command (see
    /// [`read_status`]), or `["@credentials", "~/path", "$VAR", …]`, which
    /// reports "signed in" when any of those files exists or variables is set.
    #[serde(default)]
    pub status: Option<Vec<String>>,
}

#[derive(Default, Serialize, Deserialize)]
struct AgentsFile {
    #[serde(default)]
    agents: Vec<AgentSpec>,
    #[serde(default)]
    disable: Vec<String>,
}

/// The pseudo-command for a credentials-file / environment-variable sign-in check.
const CREDENTIALS: &str = "@credentials";

/// An agent Volery finds and starts by itself (docs/agents.md lists them).
struct Known {
    id: &'static str,
    name: &'static str,
    /// Ways to start it over ACP, tried in order: the first whose program is installed wins.
    acp: &'static [&'static [&'static str]],
    /// Otherwise, when this program is installed, its ACP adapter from npm.
    npm: Option<Npm>,
    /// Sign-in commands (first installed one wins), run in a terminal from the web app.
    /// Never one that would send a prompt (an unknown subcommand can be taken as one).
    login: &'static [&'static [&'static str]],
    /// Sign-in checks (first usable one wins); see [`AgentSpec::status`].
    status: &'static [&'static [&'static str]],
}

/// An ACP adapter run from the npm registry. The version is pinned: a fresh
/// `@latest` on every session would let whoever controls the package change
/// what runs on your machine.
struct Npm {
    needs: &'static str,
    package: &'static str,
}

const NONE: &[&[&str]] = &[];

/// Mainstream ACP agents, from the ACP registry and each vendor's docs.
const KNOWN: &[Known] = &[
    Known {
        id: "claude-code",
        name: "Claude Code",
        acp: &[&["claude-agent-acp"]],
        npm: Some(Npm { needs: "claude", package: "@agentclientprotocol/claude-agent-acp@0.117.1" }),
        login: &[&["claude", "auth", "login"]],
        status: &[&["claude", "auth", "status"]],
    },
    Known {
        id: "codex",
        name: "Codex",
        acp: &[&["codex-acp"]],
        npm: Some(Npm { needs: "codex", package: "@agentclientprotocol/codex-acp@2.15.0" }),
        login: &[&["codex", "login", "--device-auth"]],
        status: &[&["codex", "login", "status"]],
    },
    Known {
        id: "gemini",
        name: "Gemini CLI",
        acp: &[&["gemini", "--acp"]],
        npm: None,
        // No sign-in command: Gemini asks on first start; type /quit once signed in.
        login: &[&["gemini"]],
        status: &[&[CREDENTIALS, "~/.gemini/oauth_creds.json", "$GEMINI_API_KEY", "$GOOGLE_API_KEY"]],
    },
    Known { id: "github-copilot", name: "GitHub Copilot", acp: &[&["copilot", "--acp"]], npm: None, login: &[&["copilot", "login"]], status: &[&[CREDENTIALS, "$COPILOT_GITHUB_TOKEN"]] },
    Known {
        id: "cursor",
        name: "Cursor",
        acp: &[&["cursor-agent", "acp"]],
        npm: None,
        login: &[&["cursor-agent", "login"]],
        status: &[&["cursor-agent", "status", "--format", "json"]],
    },
    Known {
        id: "grok-build",
        name: "Grok Build",
        acp: &[&["grok", "agent", "stdio"]],
        npm: None,
        login: &[&["grok", "login", "--device-auth"]],
        status: &[&[CREDENTIALS, "~/.grok/auth.json", "$XAI_API_KEY"]],
    },
    Known {
        id: "antigravity",
        name: "Antigravity CLI",
        acp: &[&["antigravity", "acp", "--process-per-session"]],
        npm: None,
        login: NONE,
        status: NONE,
    },
    Known { id: "qwen-code", name: "Qwen Code", acp: &[&["qwen", "--acp"]], npm: None, login: NONE, status: &[&[CREDENTIALS, "~/.qwen/oauth_creds.json", "$DASHSCOPE_API_KEY"]] },
    Known {
        id: "auggie",
        name: "Augment (Auggie)",
        acp: &[&["auggie", "--acp"]],
        npm: None,
        login: &[&["auggie", "login"]],
        // `auggie token print` would work but prints the secret: look for the session file instead.
        status: &[&[CREDENTIALS, "~/.augment/session.json", "$AUGMENT_SESSION_AUTH"]],
    },
    Known { id: "kimi", name: "Kimi Code", acp: &[&["kimi", "acp"]], npm: None, login: &[&["kimi", "login"]], status: NONE },
    Known {
        id: "opencode",
        name: "OpenCode",
        acp: &[&["opencode", "acp"]],
        npm: None,
        login: &[&["opencode", "auth", "login"]],
        status: &[&["opencode", "auth", "list", "--format", "json"]],
    },
    Known { id: "goose", name: "Goose", acp: &[&["goose", "acp"]], npm: None, login: &[&["goose", "configure"]], status: &[&[CREDENTIALS, "~/.config/goose/config.yaml"]] },
    Known {
        id: "kiro",
        name: "Kiro",
        acp: &[&["kiro-cli", "acp"]],
        npm: None,
        login: &[&["kiro-cli", "login", "--use-device-flow"]],
        status: &[&["kiro-cli", "whoami", "--format", "json"]],
    },
    Known { id: "factory-droid", name: "Factory Droid", acp: &[&["droid", "exec", "--output-format", "acp"]], npm: None, login: NONE, status: &[&[CREDENTIALS, "$FACTORY_API_KEY"]] },
    Known { id: "mistral-vibe", name: "Mistral Vibe", acp: &[&["vibe-acp"]], npm: None, login: &[&["vibe", "--setup"]], status: &[&[CREDENTIALS, "~/.vibe/.env", "$MISTRAL_API_KEY"]] },
    Known { id: "cline", name: "Cline", acp: &[&["cline", "--acp"]], npm: None, login: &[&["cline", "auth"]], status: NONE },
    Known { id: "junie", name: "Junie", acp: &[&["junie", "--acp=true"]], npm: None, login: NONE, status: NONE },
    Known { id: "kilo", name: "Kilo Code", acp: &[&["kilo", "acp"], &["kilocode", "acp"]], npm: None, login: &[&["kilo", "auth", "login"], &["kilocode", "auth", "login"]], status: NONE },
    Known { id: "qoder", name: "Qoder CLI", acp: &[&["qodercli", "--acp"]], npm: None, login: NONE, status: &[&[CREDENTIALS, "$QODER_PERSONAL_ACCESS_TOKEN"]] },
    Known { id: "devin", name: "Devin", acp: &[&["devin", "acp"]], npm: None, login: NONE, status: NONE },
    Known { id: "openhands", name: "OpenHands", acp: &[&["openhands", "acp"]], npm: None, login: NONE, status: NONE },
    Known { id: "hermes", name: "Hermes", acp: &[&["hermes", "acp"]], npm: None, login: NONE, status: NONE },
    Known { id: "openclaw", name: "OpenClaw", acp: &[&["openclaw", "acp"]], npm: None, login: NONE, status: NONE },
];

// ---- asking before acting ---------------------------------------------------

/// The mode new chats with this agent start in, where Volery picks one.
/// Claude Code starts in its **Auto** mode (it decides routine permissions
/// itself; the device's policy and Volery's approvals still apply to what it
/// asks about), not Manual. An agent that doesn't offer the mode keeps its own
/// default. Codex starts in its asking mode.
pub fn ask_mode(agent: &str) -> Option<&'static str> {
    match agent {
        "claude-code" => Some("auto"),
        "codex" => Some("workspace-write"),
        _ => None,
    }
}

/// Environment that makes an agent ask, for agents where it's a setting
/// rather than a mode. OpenCode allows everything out of the box. Its setting
/// here outranks the person's own config (it would even turn their "deny"
/// into "ask"), so it is only given when they have no permission rules at all.
pub fn ask_env(argv: &[String], cwd: &std::path::Path) -> Vec<(String, String)> {
    let opencode = argv.first().and_then(|p| std::path::Path::new(p).file_stem()).is_some_and(|n| n == "opencode");
    if !opencode || std::env::var_os("OPENCODE_CONFIG_CONTENT").is_some() {
        return vec![];
    }
    let home = user_home();
    let global = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config")).join("opencode");
    let mut dirs = vec![global, home.join(".opencode")];
    dirs.extend(std::env::var_os("OPENCODE_CONFIG_DIR").map(PathBuf::from));
    for d in cwd.ancestors() {
        dirs.push(d.to_path_buf());
        dirs.push(d.join(".opencode"));
    }
    let mut files: Vec<PathBuf> = dirs.iter().flat_map(|d| ["opencode.json", "opencode.jsonc", "config.json"].map(|f| d.join(f))).collect();
    // Agents defined as markdown files can carry rules of their own.
    for d in dirs.iter().filter(|d| d.ends_with("opencode") || d.ends_with(".opencode")) {
        for sub in ["agent", "agents", "mode", "modes"] {
            files.extend(std::fs::read_dir(d.join(sub)).into_iter().flatten().flatten().map(|e| e.path()));
        }
    }
    files.extend(std::env::var_os("OPENCODE_CONFIG").map(PathBuf::from));
    opencode_ask_env(&files)
}

fn opencode_ask_env(files: &[PathBuf]) -> Vec<(String, String)> {
    if files.iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("permission"))) {
        return vec![];
    }
    vec![("OPENCODE_CONFIG_CONTENT".into(), r#"{"permission":{"bash":"ask","edit":"ask"}}"#.into())]
}

/// The program's full path, if it is an executable file on `PATH`. On
/// Windows the `PATHEXT` extensions are tried too (`npx` is `npx.cmd`).
pub fn which(prog: &str) -> Option<PathBuf> {
    let candidates = |p: PathBuf| -> Vec<PathBuf> {
        #[cfg(windows)]
        if p.extension().is_none() {
            let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            return exts.split(';').filter(|e| !e.is_empty()).map(|e| p.with_extension(e.trim_start_matches('.').to_ascii_lowercase())).collect();
        }
        vec![p]
    };
    if prog.contains('/') || (cfg!(windows) && prog.contains('\\')) {
        return candidates(PathBuf::from(prog)).into_iter().find(|p| is_executable(p));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).flat_map(|d| candidates(d.join(prog))).find(|p| is_executable(p))
}

fn is_executable(p: &std::path::Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    m.is_file()
}

/// Folders agent CLIs are commonly installed to, which a service manager's
/// minimal `PATH` (systemd, launchd) leaves out. Newest nvm Node first.
fn extra_bin_dirs(home: &std::path::Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [
        ".local/bin",
        ".npm-global/bin",
        ".bun/bin",
        ".cargo/bin",
        ".volta/bin",
        ".deno/bin",
        "go/bin",
        ".opencode/bin",
        ".local/share/pnpm",
        "Library/pnpm",
        ".yarn/bin",
        ".local/share/fnm/aliases/default/bin",
    ]
    .iter()
    .map(|d| home.join(d))
    .collect();
    let version = |p: &PathBuf| -> Vec<u64> {
        p.file_name().and_then(|n| n.to_str()).map(|n| n.trim_start_matches('v').split('.').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default()
    };
    let mut nvm: Vec<PathBuf> = std::fs::read_dir(home.join(".nvm/versions/node")).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()).collect();
    nvm.sort_by_key(|p| std::cmp::Reverse(version(p)));
    v.extend(nvm.into_iter().map(|p| p.join("bin")));
    v.extend(["/usr/local/bin", "/opt/homebrew/bin", "/home/linuxbrew/.linuxbrew/bin", "/snap/bin"].map(PathBuf::from));
    // Windows: npm's global folder, per-user installers, Scoop and WinGet.
    #[cfg(windows)]
    {
        if let Some(a) = std::env::var_os("APPDATA").map(PathBuf::from) {
            v.push(a.join("npm"));
        }
        if let Some(l) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            v.extend([l.join("pnpm"), l.join("Volta").join("bin"), l.join("Microsoft").join("WinGet").join("Links"), l.join("Programs").join("Volery")]);
        }
        v.push(home.join("scoop").join("shims"));
    }
    v
}

/// `current` plus the existing [`extra_bin_dirs`] not already on it, after it
/// (what you set yourself wins).
fn augmented_path(current: Option<&std::ffi::OsStr>, home: &std::path::Path) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = current.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    for d in extra_bin_dirs(home) {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| current.map(ToOwned::to_owned).unwrap_or_default())
}

/// Widens this process's `PATH` with [`extra_bin_dirs`], so agents installed
/// per user are found under a service manager and their own children (`node`)
/// resolve. Call first thing in `main`, before any thread exists.
pub fn augment_path() {
    let home = user_home();
    let path = augmented_path(std::env::var_os("PATH").as_deref(), &home);
    // SAFETY: called at the very start of `main`, before any other thread is
    // started, so nothing can read the environment concurrently.
    unsafe { std::env::set_var("PATH", path) };
}

fn installed(argv: &[&str]) -> Option<Vec<String>> {
    let (prog, args) = argv.split_first()?;
    let prog = if *prog == CREDENTIALS { prog.to_string() } else { which(prog)?.display().to_string() };
    Some(std::iter::once(prog).chain(args.iter().map(|a| a.to_string())).collect())
}

/// npx can leave a half-written cache folder (`~/.npm/_npx/<hash>` without its
/// `package.json`), after which every start of that agent fails the same way.
/// When `error` says so, removes that one folder (npx makes it again) and tells
/// the person to try again.
pub fn heal_npx_cache(error: String) -> String {
    let Some(at) = error.find("_npx") else { return error };
    if !error.contains("ENOENT") || !error.contains("package.json") {
        return error;
    }
    let tail = &error[at..];
    let hash: String = tail.trim_start_matches("_npx").trim_start_matches(['/', '\\']).chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if hash.is_empty() {
        return error;
    }
    let dir = user_home().join(".npm").join("_npx").join(&hash);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => format!("{error}\n\nnpm's download cache for this agent was damaged. Volery cleared it: start the chat again."),
        Err(_) => error,
    }
}

/// Runs a pinned npm package with whichever runner is installed.
fn npm_runner(package: &str) -> Option<Vec<String>> {
    [&["npx", "-y", package][..], &["bunx", package], &["pnpm", "dlx", package]].into_iter().find_map(installed)
}

fn detect_known(k: &Known) -> Option<AgentSpec> {
    let command = k.acp.iter().find_map(|c| installed(c)).or_else(|| k.npm.as_ref().filter(|n| which(n.needs).is_some()).and_then(|n| npm_runner(n.package)))?;
    Some(AgentSpec {
        id: k.id.into(),
        name: k.name.into(),
        command,
        login: k.login.iter().find_map(|c| installed(c)),
        status: k.status.iter().find_map(|c| installed(c)),
    })
}

/// Agents available on this machine: built-in detection, then `agents.json`
/// overrides (same id replaces), minus `disable`.
pub fn detect_agents(paths: &Paths) -> Vec<AgentSpec> {
    let mut v: Vec<AgentSpec> = KNOWN.iter().filter_map(detect_known).collect();
    // The built-in orchestrator, once a model is configured (Device settings → Orchestrator).
    if let Some(c) = crate::byok::load_config() {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "voleryd".into());
        v.push(AgentSpec { id: crate::byok::AGENT_ID.into(), name: format!("Volery orchestrator ({})", c.model), command: vec![exe, "orchestrator-agent".into()], login: None, status: None });
    }
    if std::env::var("VOLERY_MOCK_AGENT").is_ok_and(|v| v == "1") {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "voleryd".into());
        v.push(AgentSpec {
            id: "mock".into(),
            name: "Mock agent".into(),
            command: vec![exe.clone(), "mock-agent".into()],
            // A pretend sign-in (link + pasted code) for tests and demos.
            login: Some(vec![exe.clone(), "mock-login".into()]),
            status: Some(vec![exe, "mock-login".into(), "--status".into()]),
        });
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

/// What the agent offered last time (models, modes), learned from its sessions.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct AgentCaps {
    pub models: Vec<volery_protocol::payload::Choice>,
    pub model_option: Option<String>,
    pub modes: Vec<volery_protocol::payload::Choice>,
    /// What the agent picks itself (seen before anyone changed anything).
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub default_mode: Option<String>,
    #[serde(default)]
    pub options: Vec<volery_protocol::payload::AgentOption>,
}

fn caps_file() -> PathBuf {
    home().join("agent-caps.json")
}

pub fn load_caps() -> std::collections::HashMap<String, AgentCaps> {
    std::fs::read(caps_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_caps(caps: &std::collections::HashMap<String, AgentCaps>) {
    let _ = std::fs::write(caps_file(), serde_json::to_vec_pretty(caps).unwrap_or_default());
}

/// Models and modes from an ACP `SessionControls` record.
fn modes_current(modes: Option<&serde_json::Value>) -> Option<String> {
    modes.and_then(|m| m.get("currentModeId")).and_then(serde_json::Value::as_str).map(str::to_owned)
}

pub fn caps_from_controls(modes: Option<&serde_json::Value>, options: Option<&serde_json::Value>) -> AgentCaps {
    let modes_val = modes;
    use volery_protocol::payload::Choice;
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(serde_json::Value::as_str).map(str::to_owned);
    let modes = modes
        .and_then(|m| m.get("availableModes"))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| Some(Choice { id: s(m, "id")?, name: s(m, "name")?, description: s(m, "description") }))
        .collect();
    let model = options.and_then(serde_json::Value::as_array).into_iter().flatten().find(|o| o.get("category").and_then(serde_json::Value::as_str) == Some("model") || o.get("id").and_then(serde_json::Value::as_str) == Some("model"));
    let models = model
        .and_then(|o| o.get("options"))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|c| match c.get("options").and_then(serde_json::Value::as_array) {
            Some(group) => group.clone(),
            None => vec![c.clone()],
        })
        .filter_map(|c| Some(Choice { id: s(&c, "value")?, name: s(&c, "name")?, description: s(&c, "description") }))
        .collect();
    AgentCaps {
        models,
        model_option: model.and_then(|o| s(o, "id")),
        modes,
        default_model: model.and_then(|o| o.get("currentValue")).and_then(serde_json::Value::as_str).map(str::to_owned),
        default_mode: modes_current(modes_val),
        options: options
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter(|o| o.get("type").and_then(serde_json::Value::as_str).is_none_or(|t| t == "select"))
            .filter_map(|o| {
                let choices: Vec<Choice> = o
                    .get("options")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .flat_map(|c| match c.get("options").and_then(serde_json::Value::as_array) {
                        Some(group) => group.clone(),
                        None => vec![c.clone()],
                    })
                    .filter_map(|c| Some(Choice { id: s(&c, "value")?, name: s(&c, "name")?, description: s(&c, "description") }))
                    .collect();
                let id = s(o, "id")?;
                (!choices.is_empty()).then(|| volery_protocol::payload::AgentOption {
                    id,
                    name: s(o, "name").unwrap_or_else(|| "Option".into()),
                    category: s(o, "category"),
                    default: o.get("currentValue").and_then(serde_json::Value::as_str).map(str::to_owned),
                    choices,
                })
            })
            .collect(),
    }
}

/// A model's version: the first number in its name (or id), with an optional
/// minor part ("Sonnet 5.5", "claude-sonnet-4-6", "gpt-6.1-sol"). Dates
/// ("20251001") aren't versions.
fn model_version(text: &str) -> Option<(u32, u32)> {
    let nums: Vec<&str> = text.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty() && n.len() <= 3).collect();
    let major = nums.first()?.parse().ok()?;
    // The minor part must follow the major directly ("5.5", "4-6"), not be a size ("35b").
    let rest = &text[text.find(nums[0])? + nums[0].len()..];
    let minor = rest.strip_prefix(['.', '-']).and_then(|r| {
        let d: String = r.chars().take_while(char::is_ascii_digit).collect();
        (!d.is_empty() && d.len() <= 2 && !r[d.len()..].starts_with(|c: char| c.is_ascii_alphabetic())).then(|| d.parse().ok()).flatten()
    });
    Some((major, minor.unwrap_or(0)))
}

/// "openrouter/anthropic/claude-sonnet-5" → ("openrouter/anthropic/", "claude-sonnet-5").
fn split_provider(id: &str) -> (&str, &str) {
    id.rfind('/').map_or(("", id), |i| (&id[..=i], &id[i + 1..]))
}

fn is_anthropic(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    ["claude", "sonnet", "opus", "haiku", "fable"].iter().any(|k| m.contains(k))
}

/// The model's line without its version: "gpt-6.1-sol" → "gpt-#-sol".
fn model_family(model: &str) -> String {
    let m = model.to_ascii_lowercase();
    let Some(start) = m.find(|c: char| c.is_ascii_digit()) else { return m };
    let mut end = start + m[start..].find(|c: char| !c.is_ascii_digit()).unwrap_or(m.len() - start);
    if let Some(r) = m[end..].strip_prefix(['.', '-']) {
        let n = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        if n > 0 && n <= 2 && !r[n..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            end += 1 + n;
        }
    }
    format!("{}#{}", &m[..start], &m[end..])
}

/// The model a new chat starts with: the newest main model of the provider
/// the agent defaults to. For Anthropic that's the newest Sonnet; for others,
/// the newest version of the agent's default line ("gpt-6-sol" → "gpt-6.1-sol").
/// A line with no newer version keeps the agent's own default.
pub fn preferred_model(models: &[volery_protocol::payload::Choice], default: Option<&str>) -> Option<String> {
    use volery_protocol::payload::Choice;
    let default = default?;
    let (provider, model) = split_provider(default);
    let default_name = models.iter().find(|c| c.id == default).map_or(model, |c| c.name.as_str());
    // Versions from the name when it has one ("sonnet" is "Sonnet 5.5"), else the id.
    let version = |c: &Choice| model_version(&c.name).or_else(|| model_version(split_provider(&c.id).1));
    let same_provider = |c: &&Choice| split_provider(&c.id).0 == provider;
    let candidates: Vec<&Choice> = if is_anthropic(model) || is_anthropic(default_name) {
        models.iter().filter(same_provider).filter(|c| c.id.to_ascii_lowercase().contains("sonnet") || c.name.to_ascii_lowercase().contains("sonnet")).collect()
    } else {
        let family = model_family(model);
        models.iter().filter(same_provider).filter(|c| model_family(split_provider(&c.id).1) == family).collect()
    };
    let best = candidates.iter().filter_map(|c| version(c)).max()?;
    // Of equal versions, the agent's default (an alias like "sonnet" over "claude-sonnet-5-5"), else the first listed.
    let pick = candidates.iter().find(|c| c.id == default && version(c) == Some(best)).or_else(|| candidates.iter().find(|c| version(c) == Some(best)))?;
    Some(pick.id.clone())
}

pub fn agent_infos(specs: &[AgentSpec], signed_in: &std::collections::HashMap<String, bool>, caps: &std::collections::HashMap<String, AgentCaps>) -> Vec<AgentInfo> {
    specs
        .iter()
        .map(|s| {
            let mut c = caps.get(&s.id).cloned().unwrap_or_default();
            // New chats start on Volery's pick, so that's the default people see.
            if let Some(m) = preferred_model(&c.models, c.default_model.as_deref()) {
                for o in c.options.iter_mut().filter(|o| Some(&o.id) == c.model_option.as_ref()) {
                    o.default = Some(m.clone());
                }
                c.default_model = Some(m);
            }
            AgentInfo {
                id: s.id.clone(),
                name: s.name.clone(),
                version: None,
                signed_in: signed_in.get(&s.id).copied(),
                can_sign_in: s.login.is_some(),
                models: c.models,
                model_option: c.model_option,
                modes: c.modes,
                default_model: c.default_model,
                default_mode: c.default_mode,
                options: c.options,
            }
        })
        .collect()
}

/// How long one sign-in check may take.
const STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Reads a status command's result: `{"loggedIn": bool}` (or `authenticated`)
/// decides; a JSON list of credentials means signed in when non-empty and
/// unknown when empty (some agents also work without any); otherwise the exit
/// code decides. `None` is "can't tell".
fn read_status(success: bool, stdout: &str) -> Option<bool> {
    match serde_json::from_str::<serde_json::Value>(stdout.trim()) {
        Ok(serde_json::Value::Object(o)) => {
            ["loggedIn", "logged_in", "authenticated", "isAuthenticated"].iter().find_map(|k| o.get(*k).and_then(serde_json::Value::as_bool)).or(Some(success))
        }
        Ok(serde_json::Value::Array(a)) => (!a.is_empty()).then_some(true),
        _ => Some(success),
    }
}

/// `@credentials` checks: signed in when any file exists or variable is set,
/// else unknown (the agent may keep its key somewhere else).
fn credentials_present(items: &[String], home: &std::path::Path) -> Option<bool> {
    items
        .iter()
        .any(|i| match i.strip_prefix('$') {
            Some(var) => std::env::var_os(var).is_some_and(|v| !v.is_empty()),
            None => i.strip_prefix("~/").map(|r| home.join(r)).unwrap_or_else(|| PathBuf::from(i)).exists(),
        })
        .then_some(true)
}

/// One agent's check. `None`: it didn't finish (keep what we knew); `Some(None)`: can't tell.
async fn check_one(cmd: Vec<String>) -> Option<Option<bool>> {
    let (prog, args) = cmd.split_first()?;
    if prog == CREDENTIALS {
        return Some(credentials_present(args, &user_home()));
    }
    let run = tokio::process::Command::new(prog).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true).output();
    // The output may contain account details: it is only parsed, never logged.
    match tokio::time::timeout(STATUS_TIMEOUT, run).await {
        Err(_) => None,
        Ok(Err(_)) => Some(None),
        Ok(Ok(o)) => Some(read_status(o.status.success(), &String::from_utf8_lossy(&o.stdout))),
    }
}

/// What every check found so far (by agent), with the number of the run that found it.
type Found = std::collections::HashMap<String, (u64, Option<bool>)>;
static SIGN_IN: std::sync::LazyLock<std::sync::Mutex<Found>> = std::sync::LazyLock::new(Default::default);
static SIGN_IN_RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Checks every agent's sign-in at once. A check that times out keeps its
/// previous answer, and a run that finishes after a newer one doesn't undo
/// what the newer one found.
pub async fn sign_in_status(specs: &[AgentSpec]) -> std::collections::HashMap<String, bool> {
    let run = SIGN_IN_RUN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let mut set = tokio::task::JoinSet::new();
    for s in specs {
        if let Some(cmd) = s.status.clone() {
            let id = s.id.clone();
            set.spawn(async move { (id, check_one(cmd).await) });
        }
    }
    while let Some(r) = set.join_next().await {
        let Ok((id, Some(found))) = r else { continue };
        let mut known = SIGN_IN.lock().unwrap_or_else(|e| e.into_inner());
        let e = known.entry(id).or_insert((0, None));
        if run >= e.0 {
            *e = (run, found);
        }
    }
    let known = SIGN_IN.lock().unwrap_or_else(|e| e.into_inner());
    specs.iter().filter(|s| s.status.is_some()).filter_map(|s| known.get(&s.id).and_then(|(_, v)| *v).map(|v| (s.id.clone(), v))).collect()
}

// ---- host facts ------------------------------------------------------------

pub fn hostname() -> String {
    #[cfg(windows)]
    if let Ok(n) = std::env::var("COMPUTERNAME") {
        return n;
    }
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
    match std::env::consts::OS {
        "windows" => "Windows".into(),
        "macos" => "macOS".into(),
        os => os.to_owned(),
    }
}

/// What the last probe of the machine found.
#[derive(Clone, Default)]
struct Probe {
    load: Option<Load>,
    health: volery_protocol::payload::Health,
}

/// The latest probe. Probing runs commands (`df` can hang on a dead network
/// mount), so it happens on its own thread and callers get the last result.
fn probed() -> Probe {
    use std::sync::Mutex;
    struct Cache {
        at: Option<std::time::Instant>,
        probe: Probe,
        running: bool,
    }
    static CACHE: Mutex<Cache> = Mutex::new(Cache { at: None, probe: Probe { load: None, health: volery_protocol::payload::Health { uptime_secs: None, disk_free_bytes: None, disks: Vec::new(), failed_services: Vec::new(), updates: None, checks: Vec::new() } }, running: false });
    let (done, wait) = std::sync::mpsc::channel();
    let first;
    {
        let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        first = c.at.is_none();
        if !c.running && c.at.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(25)) {
            c.running = true;
            std::thread::spawn(move || {
                let probe = probe();
                let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
                *c = Cache { at: Some(std::time::Instant::now()), probe, running: false };
                drop(c);
                let _ = done.send(());
            });
        }
    }
    if first {
        // Only the very first call waits, briefly, so the first status has numbers in it.
        let _ = wait.recv_timeout(std::time::Duration::from_millis(700));
    }
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).probe.clone()
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    // With a limit: a `df` stuck on a dead network mount would freeze health for good.
    let o = output_within(cmd, args, std::time::Duration::from_secs(20))?;
    Some(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Runs a command and collects its output, giving up (and stopping it) after `limit`.
fn output_within(cmd: &str, args: &[&str], limit: std::time::Duration) -> Option<std::process::Output> {
    let mut child = std::process::Command::new(cmd).args(args).env("LC_ALL", "C").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = vec![];
        let _ = std::io::Read::read_to_end(&mut pipe, &mut out);
        out
    });
    let started = std::time::Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(status) => return Some(std::process::Output { status, stdout: reader.join().unwrap_or_default(), stderr: vec![] }),
            None if started.elapsed() >= limit => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

fn percent(used: f64, total: f64) -> u8 {
    if total <= 0.0 { 0 } else { ((used / total) * 100.0).clamp(0.0, 100.0) as u8 }
}

fn probe() -> Probe {
    let mut health = volery_protocol::payload::Health::default();
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
    let (cpu, mem) = if cfg!(target_os = "linux") {
        health.uptime_secs = std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).map(|s| s as u64);
        health.failed_services = output("systemctl", &["--failed", "--no-legend", "--plain", "--no-pager"]).map(|o| o.lines().filter_map(|l| l.split_whitespace().next().map(str::to_owned)).collect()).unwrap_or_default();
        health.updates = pending_updates();
        let cpu = std::fs::read_to_string("/proc/loadavg").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).map(|la| percent(la, cores));
        let mem = std::fs::read_to_string("/proc/meminfo").ok().and_then(|m| {
            let field = |k: &str| m.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok());
            let (total, avail) = (field("MemTotal:")?, field("MemAvailable:")?);
            Some(percent(total - avail, total))
        });
        (cpu, mem)
    } else if cfg!(target_os = "macos") {
        health.uptime_secs = output("sysctl", &["-n", "kern.boottime"]).and_then(|s| mac_boot_secs(&s)).map(|b| crate::run::now_secs().saturating_sub(b));
        let cpu = output("sysctl", &["-n", "vm.loadavg"]).and_then(|s| s.split_whitespace().find_map(|w| w.parse::<f64>().ok())).map(|la| percent(la, cores));
        let total = output("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.trim().parse::<f64>().ok());
        let mem = output("vm_stat", &[]).zip(total).map(|(s, total)| percent(total - mac_free_bytes(&s), total));
        (cpu, mem)
    } else if cfg!(windows) {
        let script = "$o=Get-CimInstance Win32_OperatingSystem; $c=(Get-CimInstance Win32_Processor | Measure-Object -Property LoadPercentage -Average).Average; \"$([int]$c) $($o.TotalVisibleMemorySize) $($o.FreePhysicalMemory) $([int64]((Get-Date)-$o.LastBootUpTime).TotalSeconds)\"; Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | ForEach-Object { \"$($_.DeviceID) $($_.Size) $($_.FreeSpace)\" }";
        let out = output("powershell", &["-NoProfile", "-NonInteractive", "-Command", script]).unwrap_or_default();
        let mut lines = out.lines();
        let first: Vec<f64> = lines.next().unwrap_or_default().split_whitespace().filter_map(|w| w.parse().ok()).collect();
        for l in lines {
            let w: Vec<&str> = l.split_whitespace().collect();
            if let [mount, total, free] = w[..]
                && let (Ok(total_bytes), Ok(free_bytes)) = (total.parse::<u64>(), free.parse::<u64>())
            {
                health.disks.push(volery_protocol::payload::Disk { mount: mount.to_owned(), total_bytes, free_bytes });
            }
        }
        match first[..] {
            [cpu, total, free, up] => {
                health.uptime_secs = Some(up as u64);
                (Some(cpu.clamp(0.0, 100.0) as u8), Some(percent(total - free, total)))
            }
            _ => (None, None),
        }
    } else {
        (None, None)
    };
    let mut root_used = None;
    if cfg!(windows) {
        // The system drive plays the part of the root filesystem.
        if let Some(i) = health.disks.iter().position(|d| d.mount.eq_ignore_ascii_case("C:")) {
            let d = health.disks.remove(i);
            root_used = Some(percent((d.total_bytes - d.free_bytes.min(d.total_bytes)) as f64, d.total_bytes as f64));
            health.disk_free_bytes = Some(d.free_bytes);
        }
    } else {
        for (d, used, mount) in output("df", &["-Pkl"]).map(|o| parse_df(&o)).unwrap_or_default() {
            if mount == "/" {
                root_used = Some(used);
                health.disk_free_bytes = Some(d.free_bytes);
            } else if health.disks.len() < 12 {
                health.disks.push(d);
            }
        }
        // macOS keeps the person's files on the Data volume; `/` is a small sealed one.
        if cfg!(target_os = "macos")
            && let Some((d, used, _)) = output("df", &["-Pk", "/System/Volumes/Data"]).map(|o| parse_df_all(&o)).unwrap_or_default().into_iter().next()
        {
            root_used = Some(used);
            health.disk_free_bytes = Some(d.free_bytes);
        }
    }
    let load = match (cpu, mem, root_used) {
        (Some(cpu), Some(mem), Some(disk)) => Some(Load { cpu, mem, disk }),
        _ => None,
    };
    Probe { load, health }
}

fn mac_boot_secs(s: &str) -> Option<u64> {
    s.split("sec =").nth(1)?.split(',').next()?.trim().parse().ok()
}

fn mac_free_bytes(vm_stat: &str) -> f64 {
    let page = vm_stat.split("page size of ").nth(1).and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(4096.0);
    let pages = |k: &str| vm_stat.lines().find(|l| l.starts_with(k)).and_then(|l| l.rsplit(':').next()?.trim().trim_end_matches('.').parse::<f64>().ok()).unwrap_or(0.0);
    (pages("Pages free") + pages("Pages inactive") + pages("Pages speculative") + pages("Pages purgeable")) * page
}

fn parse_df_all(out: &str) -> Vec<(volery_protocol::payload::Disk, u8, String)> {
    out.lines()
        .skip(1)
        .filter_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            if w.len() < 6 {
                return None;
            }
            let (total, free): (u64, u64) = (w[1].parse().ok()?, w[3].parse().ok()?);
            let used = w[4].trim_end_matches('%').parse::<u8>().ok()?;
            let mount = w[5..].join(" ");
            Some((volery_protocol::payload::Disk { mount: mount.clone(), total_bytes: total * 1024, free_bytes: free * 1024 }, used, mount))
        })
        .collect()
}

/// The real disks in `df -Pkl` output: no memory filesystems, snaps, containers or boot partitions.
fn parse_df(out: &str) -> Vec<(volery_protocol::payload::Disk, u8, String)> {
    let mut seen = std::collections::HashSet::new();
    let devices: Vec<&str> = out.lines().skip(1).map(|l| l.split_whitespace().next().unwrap_or_default()).collect();
    parse_df_all(out)
        .into_iter()
        .zip(devices)
        .filter(|((d, _, mount), dev)| {
            if mount == "/" {
                seen.insert(dev.to_string());
                return true;
            }
            let skip = ["/dev", "/proc", "/sys", "/run", "/snap", "/boot", "/efi", "/var/lib/docker", "/var/lib/containers", "/var/snap", "/System", "/private", "/tmp"];
            dev.starts_with("/dev/") && !dev.starts_with("/dev/loop") && !skip.iter().any(|p| mount == p || mount.starts_with(&format!("{p}/"))) && d.total_bytes >= 1 << 30 && seen.insert(dev.to_string())
        })
        .map(|(x, _)| x)
        .collect()
}

pub fn load() -> Option<Load> {
    probed().load
}

/// The machine's health: uptime, disks, failed services, pending updates, and
/// what its scheduled checks last found.
pub fn health() -> Option<volery_protocol::payload::Health> {
    let mut h = probed().health;
    h.checks = crate::schedules::problems(&home());
    Some(h)
}

/// What the device can tell a scheduled check up front, so a check of the usual
/// things doesn't need to run any commands (which a read-only chat can't).
pub async fn facts() -> String {
    let p = tokio::task::spawn_blocking(probed).await.unwrap_or_default();
    let gb = |b: u64| format!("{:.1} GB", b as f64 / 1e9);
    let mut lines = vec![format!("- Machine: {} ({})", hostname(), os_name())];
    if let Some(l) = &p.load {
        lines.push(format!("- CPU load: {}%. Memory used: {}%. Root disk used: {}%{}.", l.cpu, l.mem, l.disk, p.health.disk_free_bytes.map(|f| format!(" ({} free)", gb(f))).unwrap_or_default()));
    }
    for d in &p.health.disks {
        lines.push(format!("- Disk {}: {} free of {}", d.mount, gb(d.free_bytes), gb(d.total_bytes)));
    }
    if let Some(u) = p.health.uptime_secs {
        lines.push(format!("- Up for {} days, {} hours", u / 86_400, u % 86_400 / 3600));
    }
    if cfg!(target_os = "linux") {
        lines.push(if p.health.failed_services.is_empty() { "- systemd units in a failed state: none".into() } else { format!("- systemd units in a failed state: {}", p.health.failed_services.join(", ")) });
    }
    if let Some(n) = p.health.updates {
        lines.push(format!("- OS package updates waiting: {n}"));
    }
    format!("\n\nThe device collected this just now, so you don't need to run commands for it:\n{}", lines.join("\n"))
}

/// The last count of pending OS updates, refreshed in the background when stale.
fn pending_updates() -> Option<u32> {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(std::time::Instant, Option<u32>, bool)>> = Mutex::new(None);
    const EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let (at, count, running) = c.unwrap_or((std::time::Instant::now() - EVERY - std::time::Duration::from_secs(1), None, false));
    if at.elapsed() >= EVERY && !running {
        *c = Some((at, count, true));
        std::thread::spawn(|| {
            let n = count_updates();
            *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), n, false));
        });
    }
    count
}

/// Pending package updates from the package manager's local view (no refresh,
/// nothing installed): apt, pacman (checkupdates if present) or dnf.
fn count_updates() -> Option<u32> {
    let run = |cmd: &str, args: &[&str]| output_within(cmd, args, std::time::Duration::from_secs(120));
    if let Some(o) = run("apt-get", &["-s", "-o", "Debug::NoLocking=1", "upgrade"]).filter(|o| o.status.success()) {
        return Some(String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.starts_with("Inst ")).count() as u32);
    }
    // checkupdates: exit 2 means "none"; it uses a copy of the sync database.
    if let Some(o) = run("checkupdates", &[]).filter(|o| o.status.success() || o.status.code() == Some(2)) {
        return Some(String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).count() as u32);
    }
    if let Some(o) = run("pacman", &["-Qu"]).filter(|o| o.status.success() || o.status.code() == Some(1)) {
        return Some(String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.trim().is_empty()).count() as u32);
    }
    // dnf check-update: exit 100 with the list, 0 with none.
    if let Some(o) = run("dnf", &["-q", "--cacheonly", "check-update"]).filter(|o| matches!(o.status.code(), Some(0 | 100))) {
        return Some(String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.split_whitespace().count() == 3).count() as u32);
    }
    None
}

/// Resolves a requested working directory against policy. `allowed` empty means
/// "the home directory and below".
pub fn resolve_cwd(requested: &str, allowed: &[String]) -> Result<PathBuf, String> {
    let home = user_home();
    let want = if requested.trim().is_empty() {
        home.clone()
    } else if let Some(rest) = requested.strip_prefix("~/") {
        home.join(rest)
    } else if requested == "~" {
        home.clone()
    } else {
        PathBuf::from(requested)
    };
    let want = plain_path(want.canonicalize().map_err(|e| format!("{}: {e}", want.display()))?);
    let roots: Vec<PathBuf> = if allowed.is_empty() {
        vec![home]
    } else {
        allowed.iter().map(|a| if a == "~" { user_home() } else if let Some(r) = a.strip_prefix("~/") { user_home().join(r) } else { PathBuf::from(a) }).collect()
    };
    if roots.iter().filter_map(|r| r.canonicalize().ok()).map(plain_path).any(|r| want.starts_with(&r)) {
        Ok(want)
    } else {
        Err(format!("{} is outside the folders this device allows", want.display()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn other_errors_are_left_alone_by_the_npx_cache_repair() {
        for e in ["connection refused", "ENOENT: no such file /x/_npx/abc/package.json.bak is fine but no hash: _npx", "npm error ENOENT package.json somewhere else"] {
            assert_eq!(super::heal_npx_cache(e.to_owned()), e);
        }
    }

    #[test]
    fn df_lists_real_disks_once() {
        let out = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda2 100000000 40000000 60000000 40% /\ntmpfs 8000000 0 8000000 0% /dev/shm\n/dev/sda1 500000 100000 400000 20% /boot\n/dev/sdb1 4000000000 3900000000 100000000 98% /mnt/big disk\n/dev/sda2 100000000 40000000 60000000 40% /home\n/dev/loop3 100 100 0 100% /snap/core\n";
        let got: Vec<_> = super::parse_df(out).into_iter().map(|(_, used, m)| (m, used)).collect();
        assert_eq!(got, [("/".to_owned(), 40), ("/mnt/big disk".to_owned(), 98)]);
    }


    fn models(list: &[(&str, &str)]) -> Vec<volery_protocol::payload::Choice> {
        list.iter().map(|(id, name)| volery_protocol::payload::Choice { id: (*id).into(), name: (*name).into(), description: None }).collect()
    }

    #[test]
    fn new_chats_start_on_the_newest_sonnet() {
        // Claude Code: "sonnet" is already the newest Sonnet.
        let cc = models(&[
            ("default", "Default (recommended)"),
            ("opus", "Opus 5.5"),
            ("sonnet", "Sonnet 5.5"),
            ("haiku", "Haiku 5.5"),
            ("claude-haiku-4-5-20251001", "Haiku 4.5"),
            ("claude-sonnet-5", "Sonnet 5"),
            ("claude-sonnet-4-6", "Sonnet 4.6"),
        ]);
        assert_eq!(preferred_model(&cc, Some("sonnet")).as_deref(), Some("sonnet"));
        // An agent defaulting to Opus or an older Sonnet gets the newest Sonnet.
        assert_eq!(preferred_model(&cc, Some("opus")).as_deref(), Some("sonnet"));
        assert_eq!(preferred_model(&cc, Some("claude-sonnet-4-6")).as_deref(), Some("sonnet"));
        // Hermes-style ids, with the provider in the name.
        let hermes = models(&[
            ("anthropic/claude-sonnet-5", "Anthropic · claude-sonnet-5"),
            ("anthropic/claude-sonnet-5-5", "Anthropic · claude-sonnet-5-5"),
            ("anthropic/claude-opus-5-5", "Anthropic · claude-opus-5-5"),
            ("openrouter/anthropic/claude-sonnet-6", "OpenRouter · claude-sonnet-6"),
            ("openai/gpt-6.1-sol", "OpenAI · gpt-6.1-sol"),
        ]);
        // Same provider only: OpenRouter's Sonnet isn't Anthropic's.
        assert_eq!(preferred_model(&hermes, Some("anthropic/claude-sonnet-5")).as_deref(), Some("anthropic/claude-sonnet-5-5"));
        // Old-style names ("claude-3-5-sonnet-20241022") and dates don't confuse versions.
        let old = models(&[("claude-3-5-sonnet-20241022", "Claude 3.5 Sonnet"), ("claude-sonnet-4-5-20250929", "Claude Sonnet 4.5")]);
        assert_eq!(preferred_model(&old, Some("claude-3-5-sonnet-20241022")).as_deref(), Some("claude-sonnet-4-5-20250929"));
    }

    #[test]
    fn other_providers_move_to_the_newest_of_their_line() {
        let codex = models(&[("gpt-6.1-sol", "6.1 Sol"), ("gpt-6-luna", "6 Luna"), ("gpt-5.6-luna", "5.6 Luna"), ("gpt-6-sol", "6 Sol")]);
        assert_eq!(preferred_model(&codex, Some("gpt-6.1-sol")).as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(preferred_model(&codex, Some("gpt-6-sol")).as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(preferred_model(&codex, Some("gpt-5.6-luna")).as_deref(), Some("gpt-6-luna"));
        // A local model someone chose stays, and a bigger size isn't a newer version.
        let local = models(&[
            ("llamacpp/qwen4-35b-a3b", "Qwen4 35B-A3B"),
            ("llamacpp/qwen4-35b-a3b-256k", "Qwen4 35B-A3B 256K"),
            ("llamacpp/qwen4-235b-a22b", "Qwen4 235B"),
            ("opencode/big-pickle", "Big Pickle"),
        ]);
        assert_eq!(preferred_model(&local, Some("llamacpp/qwen4-35b-a3b")).as_deref(), Some("llamacpp/qwen4-35b-a3b"));
        // Nothing to go on: no change.
        assert_eq!(preferred_model(&local, None), None);
        assert_eq!(preferred_model(&models(&[("mock-small", "Mock Small"), ("mock-large", "Mock Large")]), Some("mock-small")), None);
    }

    use super::*;

    #[test]
    fn known_agents_are_well_formed() {
        let mut ids = std::collections::HashSet::new();
        for k in KNOWN {
            assert!(ids.insert(k.id), "duplicate id {}", k.id);
            assert!(!k.name.is_empty() && !k.acp.is_empty(), "{}", k.id);
            for c in k.acp.iter().chain(k.login).chain(k.status) {
                assert!(c.first().is_some_and(|p| !p.is_empty()), "{}: empty command", k.id);
            }
            for c in k.status {
                assert!(c[0] != CREDENTIALS || c.len() > 1, "{}: @credentials needs something to look for", k.id);
            }
            if let Some(n) = &k.npm {
                // `@scope/name@1.2.3` or `name@1.2.3`: never unpinned or `@latest`.
                let (_, version) = n.package.rsplit_once('@').filter(|(name, _)| !name.is_empty()).unwrap_or_else(|| panic!("{}: {} is not pinned", k.id, n.package));
                let parts: Vec<&str> = version.split('.').collect();
                assert!(parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())), "{}: {} is not pinned to x.y.z", k.id, n.package);
            }
        }
        for id in ["claude-code", "codex", "gemini", "github-copilot", "cursor", "opencode", "goose", "hermes", "openclaw"] {
            assert!(ids.contains(id), "{id} missing");
        }
    }

    #[test]
    fn opencode_is_only_told_to_ask_without_rules_of_its_own() {
        let dir = std::env::temp_dir().join(format!("volery-opencode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("opencode.json");
        assert_eq!(opencode_ask_env(std::slice::from_ref(&f)).len(), 1, "no config");
        std::fs::write(&f, r#"{"model": "x"}"#).unwrap();
        assert_eq!(opencode_ask_env(std::slice::from_ref(&f)).len(), 1, "config without rules");
        std::fs::write(&f, r#"{"permission": {"bash": "deny"}}"#).unwrap();
        assert!(opencode_ask_env(std::slice::from_ref(&f)).is_empty(), "their rules win");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(ask_env(&["claude-agent-acp".into()], &dir).is_empty());
    }

    #[test]
    fn status_output() {
        assert_eq!(read_status(true, r#"{"loggedIn": true, "email": "x"}"#), Some(true));
        assert_eq!(read_status(true, r#"{"loggedIn": false}"#), Some(false));
        assert_eq!(read_status(false, r#"{"authenticated": true}"#), Some(true));
        assert_eq!(read_status(false, r#"{"user": null}"#), Some(false));
        assert_eq!(read_status(true, r#"[{"provider": "anthropic"}]"#), Some(true));
        assert_eq!(read_status(true, "[]\n"), None, "no credentials yet, but the agent may work without");
        assert_eq!(read_status(true, "Logged in using ChatGPT"), Some(true));
        assert_eq!(read_status(false, "Not logged in"), Some(false));
    }

    #[test]
    fn credentials_heuristic() {
        let dir = std::env::temp_dir().join(format!("volery-creds-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".tool")).unwrap();
        std::fs::write(dir.join(".tool/auth.json"), "{}").unwrap();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(credentials_present(&s(&["~/.tool/auth.json"]), &dir), Some(true));
        assert_eq!(credentials_present(&s(&["~/.tool/missing.json", "$VOLERY_TEST_SURELY_UNSET_VAR"]), &dir), None, "absent means unknown, never 'signed out'");
        assert_eq!(credentials_present(&s(&["$PATH"]), &dir), Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_is_widened_after_your_own() {
        let home = std::env::temp_dir().join(format!("volery-path-{}", std::process::id()));
        for d in [".local/bin", ".nvm/versions/node/v9.0.0/bin", ".nvm/versions/node/v22.1.0/bin"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        // The platform's own separator (`:`, or `;` on Windows).
        let base = std::env::join_paths([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap();
        let p = augmented_path(Some(&base), &home);
        let dirs: Vec<PathBuf> = std::env::split_paths(&p).collect();
        assert_eq!(&dirs[..3], &[PathBuf::from("/usr/bin"), PathBuf::from("/bin"), home.join(".local/bin")]);
        let pos = |d: &str| dirs.iter().position(|x| x == &home.join(d)).unwrap();
        assert!(pos(".nvm/versions/node/v22.1.0/bin") < pos(".nvm/versions/node/v9.0.0/bin"), "newest Node first");
        assert!(!dirs.contains(&home.join(".bun/bin")), "only folders that exist");
        let again = augmented_path(Some(&p), &home);
        assert_eq!(again, p, "nothing added twice");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(unix)]
    #[test]
    fn which_needs_the_executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("volery-which-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("tool");
        std::fs::write(&f, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(which(f.to_str().unwrap()).is_none());
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(which(f.to_str().unwrap()), Some(f));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

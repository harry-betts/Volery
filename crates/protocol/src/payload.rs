//! Payloads: what lives inside the encrypted part of an envelope (DESIGN.md §8.3).
//!
//! TypeScript types for the UI are generated from these with `ts-rs`
//! (`cargo test -p volery-protocol export_bindings`), into `ui/src/generated/`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A message between endpoints.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export, export_to = "../../../ui/src/generated/")]
// A message decoded once per envelope: variant sizes don't matter here.
#[allow(clippy::large_enum_variant)]
pub enum Payload {
    /// Open a session with an agent on a device (envelope kind `Open`).
    SessionOpen {
        /// Agent id, e.g. `"claude-code"`, `"hermes"`, `"mock"`.
        agent: String,
        /// Working directory on the device (empty = daemon default).
        cwd: String,
        /// Optional title.
        title: Option<String>,
        /// First prompt.
        prompt: String,
        /// Set when an orchestrator started this session as part of a task.
        origin: Option<TaskOrigin>,
        /// Set when this session *is* a task's orchestrator session.
        task: Option<TaskSpec>,
        /// Work in a git worktree of `cwd` (a repository) on its own branch,
        /// created by the device, or an existing workspace (DESIGN.md §9).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        workspace: Option<WorkspaceRequest>,
        /// Mode and model to set before the first message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        start: Option<StartChoices>,
        /// A read-only chat: the agent may look but not change anything
        /// (the device denies every request to edit, run, delete or move).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        read_only: Option<bool>,
        /// Started by the device for one of its scheduled checks (its name).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        schedule: Option<String>,
    },
    /// A user (or orchestrator) message to the agent.
    Prompt {
        /// Message text.
        text: String,
        /// Images pasted or attached with the message.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<Attachment>>", optional)]
        images: Vec<Attachment>,
    },
    /// Record: the agent's controls as they are now, sent when they change:
    /// ACP modes (`SessionModeState`), config options (model, effort, …) and
    /// slash commands, passed through as the agent describes them.
    SessionControls {
        /// `{ currentModeId, availableModes: [{ id, name, description? }] }`.
        modes: Option<serde_json::Value>,
        /// ACP `SessionConfigOption`s.
        config_options: Option<serde_json::Value>,
        /// ACP `AvailableCommand`s (`{ name, description, input? }`).
        commands: Option<serde_json::Value>,
    },
    /// Browser → browsers (slot `notes`): this browser's notes about devices,
    /// shared with the account's other browsers (and given to the orchestrator
    /// as context). The newest edit per device wins.
    DeviceNotes {
        /// Notes.
        notes: Vec<NoteEntry>,
    },
    /// Browser → devices (slot `push`): where to send this browser's
    /// notifications (`PushSubscription`); an empty endpoint means none.
    PushSubscription {
        /// Push service URL.
        endpoint: String,
        /// `keys.p256dh` (base64url).
        p256dh: String,
        /// `keys.auth` (base64url).
        auth: String,
    },
    /// Browser → device (terminal sessions): keystrokes, base64.
    TerminalInput {
        /// Bytes for the PTY, base64.
        data: String,
    },
    /// Browser → device (terminal sessions): the terminal's size.
    TerminalResize {
        /// Columns.
        cols: u16,
        /// Rows.
        rows: u16,
        /// Set by a browser that has just opened the terminal: the device answers with the
        /// current screen (a `terminal_replay` update) so it never opens blank.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        attach: bool,
    },
    /// Record (terminal sessions): recent output (base64) for redrawing the
    /// screen after a reload. Live output streams as `AgentUpdate`s.
    TerminalSnapshot {
        /// Up to 128 KB of the latest output, base64.
        data: String,
    },
    /// Browser → device: switch the agent's mode (ACP `session/set_mode`).
    SetMode {
        /// Mode id from `SessionControls.modes`.
        mode_id: String,
    },
    /// Browser → device: change a config option such as the model
    /// (ACP `session/set_config_option`).
    SetConfigOption {
        /// Option id.
        config_id: String,
        /// New value: a select value id (string) or a boolean.
        value: serde_json::Value,
    },
    /// Live (unstored) agent output: ACP `session/update` bodies, batched
    /// (≤ 250 ms per envelope) and passed through verbatim. Superseded by records.
    AgentUpdate {
        /// Raw ACP `update` objects.
        updates: Vec<serde_json::Value>,
    },
    /// Record: a finished segment of the agent's reply.
    AgentMessage {
        /// Markdown text.
        text: String,
        /// The tool call of the subagent that wrote it (Claude's Task/Agent
        /// tool); none for the agent itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        parent: Option<String>,
    },
    /// Record: a finished segment of the agent's visible reasoning.
    Thought {
        /// Text.
        text: String,
        /// As for [`Payload::AgentMessage`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        parent: Option<String>,
    },
    /// Record: a tool call in its final state.
    ToolCall {
        /// ACP tool call id.
        tool_call_id: String,
        /// Title.
        title: String,
        /// ACP kind (`read`, `edit`, `execute`, …).
        kind: String,
        /// `completed`, `failed` or `cancelled`.
        status: String,
        /// Raw input (command, path, …).
        input: serde_json::Value,
        /// Text output, capped at 16 KB.
        output: String,
        /// File changes.
        diffs: Vec<FileDiff>,
        /// The tool call of the subagent that made this call, if a subagent did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        parent: Option<String>,
    },
    /// Record: the agent's current plan.
    Plan {
        /// Entries.
        entries: Vec<PlanEntry>,
    },
    /// The agent finished a turn.
    TurnEnd {
        /// ACP stop reason (`end_turn`, `cancelled`, `max_tokens`, `refusal`…).
        stop_reason: String,
    },
    /// The agent wants to use a tool and policy says to ask.
    PermissionRequest {
        /// Request id, unique within the session.
        request_id: String,
        /// Tool title as reported by the agent.
        tool: String,
        /// Human-readable summary, e.g. the command line.
        summary: String,
        /// Raw ACP tool call.
        args: serde_json::Value,
        /// Daemon's risk estimate.
        risk: Risk,
        /// Started by an orchestrator rather than a person.
        orchestrated: bool,
    },
    /// Answer to a permission request. Only honoured if signed by a *client*.
    PermissionResponse {
        /// Which request.
        request_id: String,
        /// Allow or deny.
        decision: Decision,
        /// How long the decision applies.
        scope: Scope,
    },
    /// The daemon resolved a permission request itself (policy or timeout).
    PermissionResolved {
        /// Which request.
        request_id: String,
        /// Outcome.
        decision: Decision,
        /// Why, e.g. `"policy: allow read"`, `"timed out"`, `"approved by Laptop"`.
        reason: String,
    },
    /// Stop the agent's current turn.
    Cancel,
    /// Close the session and stop the agent process.
    SessionClose,
    /// Session finished (agent exited or was closed).
    SessionEnd {
        /// Optional summary or exit reason.
        summary: Option<String>,
    },
    /// New epoch key announcement (envelope kind `Rekey`; key is in the wraps).
    Rekey,
    /// Slot `sessions` (device): sessions running there right now.
    LiveSessions {
        /// Sessions.
        sessions: Vec<LiveSession>,
    },
    /// Slot `approvals` (device): permission requests waiting for a person.
    PendingApprovals {
        /// Requests.
        approvals: Vec<PendingApproval>,
    },
    /// New account keys for a remaining browser after another was removed
    /// (envelope kind `Direct`, wrapped to that browser only).
    KeyringUpdate {
        /// Keyring CBOR, hex.
        keyring: String,
    },
    /// Browser → device request (kind `Rpc`).
    RpcRequest {
        /// Request id (echoed).
        id: String,
        /// Method, e.g. `fs.list`, `git.status`, `git.diff`, `agents.list`.
        method: String,
        /// Parameters.
        params: serde_json::Value,
    },
    /// Device → browser reply (kind `RpcReply`).
    RpcReply {
        /// Request id.
        id: String,
        /// Result, if it worked.
        result: Option<serde_json::Value>,
        /// Error message, if it didn't.
        error: Option<String>,
    },
    /// What a device is and what it can run (slot `status`).
    DeviceInfo {
        /// Hostname.
        hostname: String,
        /// OS description.
        os: String,
        /// Installed agents.
        agents: Vec<AgentInfo>,
        /// Daemon version.
        version: String,
        /// Basic load figures, percent.
        load: Option<Load>,
        /// The policy currently in force (after local restrictions).
        policy: DevicePolicy,
        /// What an admin wants to know about the machine (voleryd 0.1.17+).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        health: Option<Health>,
        /// What this voleryd can do that older ones can't (`"read_only"`, …). A
        /// browser must not offer what a device doesn't list: older devices
        /// ignore fields they don't know.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        capabilities: Vec<String>,
    },
    /// New policy for a device (slot `policy`, sent by an admin browser).
    PolicyUpdate {
        /// The policy.
        policy: DevicePolicy,
    },
    /// The daemon restarted and these sessions (hex ids) are gone (Direct, to clients).
    SessionsEnded {
        /// Session ids.
        sessions: Vec<String>,
        /// Why.
        reason: String,
    },
    /// An error to show the user.
    Error {
        /// Message.
        message: String,
    },
}

/// A file change made by a tool call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct FileDiff {
    /// Path.
    pub path: String,
    /// Old text (`None` for a new file).
    pub old_text: Option<String>,
    /// New text.
    pub new_text: String,
}

/// Where a coding session works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct WorkspaceRequest {
    /// An existing workspace id (continue there), or empty to create one.
    #[serde(default)]
    pub id: String,
    /// Branch for a new workspace (created from `base` if it doesn't exist).
    #[serde(default)]
    pub branch: String,
    /// Base ref for a new branch (default: the repository's current HEAD).
    #[serde(default)]
    pub base: Option<String>,
}

/// A note about a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct NoteEntry {
    /// Device id (hex).
    pub device: String,
    /// Note text.
    pub text: String,
    /// When it was last edited (Unix ms).
    #[ts(type = "number")]
    pub at: u64,
}

/// An image sent with a prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Attachment {
    /// MIME type, e.g. `image/png`.
    pub mime_type: String,
    /// Base64 data.
    pub data: String,
    /// File name, if any.
    #[serde(default)]
    pub name: Option<String>,
}

/// One plan entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct PlanEntry {
    /// What.
    pub content: String,
    /// `pending`, `in_progress`, `completed`.
    pub status: String,
}

/// A session that's running on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct LiveSession {
    /// Session id (hex).
    pub id: String,
    /// `working`, `waiting` (needs approval), `idle`.
    pub state: String,
}

/// A permission request waiting for a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct PendingApproval {
    /// Session id (hex).
    pub session: String,
    /// Request id.
    pub request_id: String,
    /// Tool title.
    pub tool: String,
    /// Command or path.
    pub summary: String,
    /// Risk.
    pub risk: Risk,
    /// Started by an orchestrator.
    pub orchestrated: bool,
}

/// Where an orchestrated session came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct TaskOrigin {
    /// Task id (hex).
    pub task_id: String,
    /// The orchestrator session (hex).
    pub orchestrator_session: String,
    /// The person's signed permission for this task, copied from the task's
    /// [`TaskSpec`]. Target devices verify it themselves (ADR 0005).
    pub grant: Option<TaskGrant>,
}

/// A browser-signed grant: "this orchestrator host may use these devices for
/// this task until this time". Signature: the client's identity key, purpose
/// `"task-grant"`, over the UTF-8 bytes of `body`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct TaskGrant {
    /// Signing client's endpoint id (hex).
    pub signer: String,
    /// JSON of [`TaskGrantBody`].
    pub body: String,
    /// Composite signature, hex.
    pub sig: String,
}

/// What a [`TaskGrant`] allows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct TaskGrantBody {
    /// Task id.
    pub task_id: String,
    /// Orchestrator host endpoint id (hex).
    pub host: String,
    /// Devices it may start sessions on (hex ids).
    pub devices: Vec<String>,
    /// Unix seconds after which the grant is void.
    pub expires_at: u64,
    /// The chats the task starts are read-only. Signed, so a host can't drop it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_only: Option<bool>,
}

/// A multi-device task, carried by its orchestrator session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct TaskSpec {
    /// Task id (hex).
    pub task_id: String,
    /// Devices the orchestrator may use. Names come from the client (the host
    /// can't decrypt roster names).
    pub devices: Vec<TaskDevice>,
    /// Max child sessions.
    pub max_sessions: u32,
    /// Max wall time in minutes.
    pub max_minutes: u32,
    /// Signed by the browser that created the task.
    pub grant: Option<TaskGrant>,
    /// The device chats it starts are read-only (the orchestrator's own chat isn't:
    /// it needs its fleet tools).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_only: Option<bool>,
    /// The agent and settings (mode, model, effort, …) picked in the task form.
    /// Chats the task starts with that same agent begin with the same settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent: Option<String>,
    /// See `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub start: Option<StartChoices>,
}

/// A device the orchestrator may use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct TaskDevice {
    /// Endpoint id (hex).
    pub id: String,
    /// Display name.
    pub name: String,
    /// The user's notes about this device.
    pub notes: String,
    /// Agent ids available there.
    pub agents: Vec<String>,
}

/// Risk estimate for a permission request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Risk {
    /// Reads only.
    Low,
    /// Writes or network.
    Medium,
    /// Destructive or privileged.
    High,
}

/// Permission decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Decision {
    /// Allow.
    Allow,
    /// Deny.
    Deny,
}

/// How long a permission decision applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum Scope {
    /// This request only.
    Once,
    /// The rest of this session.
    Session,
    /// Every session on this device, until removed in its settings.
    /// Only honoured from an admin, for a session a person started.
    Always,
}

/// An agent available on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct AgentInfo {
    /// Stable id, e.g. `"claude-code"`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Version string, if known.
    pub version: Option<String>,
    /// Signed in to its provider? `None`: unknown (no way to check).
    #[serde(default)]
    pub signed_in: Option<bool>,
    /// The device can run this agent's sign-in from the web app.
    #[serde(default)]
    pub can_sign_in: bool,
    /// Models the agent offered last time (empty until learned).
    #[serde(default)]
    pub models: Vec<Choice>,
    /// The config option that picks the model (`SetConfigOption` id).
    #[serde(default)]
    pub model_option: Option<String>,
    /// Modes the agent offered last time.
    #[serde(default)]
    pub modes: Vec<Choice>,
    /// The model the agent uses unless told otherwise.
    #[serde(default)]
    pub default_model: Option<String>,
    /// The mode the agent starts in.
    #[serde(default)]
    pub default_mode: Option<String>,
    /// Every selectable setting the agent offers (model, effort, …), with defaults.
    #[serde(default)]
    pub options: Vec<AgentOption>,
}

/// A selectable agent setting (an ACP config option of type `select`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct AgentOption {
    /// Option id (for `SetConfigOption` / `StartChoices.config`).
    pub id: String,
    /// Display name, e.g. "Model", "Effort".
    pub name: String,
    /// ACP category: `model`, `thought_level`, `mode`, …
    #[serde(default)]
    pub category: Option<String>,
    /// The choices.
    pub choices: Vec<Choice>,
    /// What the agent uses unless told otherwise.
    #[serde(default)]
    pub default: Option<String>,
}

/// One choice of a model or mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Choice {
    /// Value / id to send back.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Longer description, if any.
    #[serde(default)]
    pub description: Option<String>,
}

/// Settings to apply before a session's first message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct StartChoices {
    /// ACP mode id.
    #[serde(default)]
    pub mode: Option<String>,
    /// `(config option id, value)`, e.g. `("model", "opus")`.
    #[serde(default)]
    pub config: Vec<(String, serde_json::Value)>,
}

/// Load figures in percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Load {
    /// CPU (1-minute load / cores).
    pub cpu: u8,
    /// Memory used.
    pub mem: u8,
    /// Root filesystem used.
    pub disk: u8,
}

/// A machine's health, beyond its load: what an admin would check first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Health {
    /// Seconds since boot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub uptime_secs: Option<u64>,
    /// Free space on the root filesystem, bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub disk_free_bytes: Option<u64>,
    /// The machine's other disks and volumes, besides the root filesystem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<Disk>>", optional)]
    pub disks: Vec<Disk>,
    /// systemd units in a failed state.
    #[serde(default)]
    pub failed_services: Vec<String>,
    /// OS package updates waiting (None: unknown, e.g. no supported package manager).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updates: Option<u32>,
    /// Scheduled checks whose last run found a problem (or didn't finish).
    #[serde(default)]
    pub checks: Vec<CheckProblem>,
}

/// One mounted disk or volume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct Disk {
    /// Where it's mounted, or its drive letter.
    pub mount: String,
    /// Size in bytes.
    #[ts(type = "number")]
    pub total_bytes: u64,
    /// Free bytes.
    #[ts(type = "number")]
    pub free_bytes: u64,
}

/// A scheduled check that found something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct CheckProblem {
    /// The check's name.
    pub name: String,
    /// What it found, in one line.
    pub summary: String,
    /// The chat it ran in (hex).
    pub session: String,
    /// When it ran (Unix seconds).
    #[ts(type = "number")]
    pub at: u64,
}

/// What a device allows (DESIGN.md §9). Enforced by the daemon; a local file can
/// only make it stricter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub struct DevicePolicy {
    /// Agents that may be started (empty = all installed).
    pub allowed_agents: Vec<String>,
    /// Directory prefixes sessions may use (empty = home directory only).
    pub allowed_cwds: Vec<String>,
    /// Max concurrent sessions.
    pub max_sessions: u32,
    /// May an orchestrator start sessions here?
    pub orchestrator_may_start: bool,
    /// Default for permission requests from person-started sessions.
    pub default_permission: PermissionDefault,
    /// Default for permission requests from orchestrator-started sessions.
    pub orchestrated_permission: PermissionDefault,
    /// With `orchestrated_permission` on `ask`: ask about every request. Off,
    /// only requests that look dangerous are asked about. (A field rather than
    /// a new `PermissionDefault`, so older readers still understand the policy.)
    #[serde(default)]
    pub orchestrated_ask_all: bool,
    /// Tool kinds auto-approved (ACP kinds: `read`, `search`, `fetch`, `think`…).
    pub auto_allow_kinds: Vec<String>,
    /// Seconds before an unanswered request is denied.
    pub approval_timeout_secs: u32,
}

/// What to do with a permission request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../ui/src/generated/")]
pub enum PermissionDefault {
    /// Ask a person.
    Ask,
    /// Allow without asking.
    Allow,
    /// Deny without asking.
    Deny,
}

impl Default for DevicePolicy {
    fn default() -> Self {
        Self {
            allowed_agents: vec![],
            allowed_cwds: vec![],
            max_sessions: 4,
            orchestrator_may_start: true,
            default_permission: PermissionDefault::Ask,
            orchestrated_permission: PermissionDefault::Ask,
            orchestrated_ask_all: false,
            auto_allow_kinds: vec!["read".into(), "search".into(), "think".into()],
            approval_timeout_secs: 1800,
        }
    }
}

/// Placeholder in a restriction list that matches nothing (see [`DevicePolicy::restrict`]).
pub const NOTHING: &str = "\u{0}nothing";

impl DevicePolicy {
    /// Combines a remote policy with a local one: the result is at least as strict as both.
    pub fn restrict(&self, local: &DevicePolicy) -> DevicePolicy {
        // Empty means "no restriction". Two restrictions with nothing in common
        // must mean "nothing", so return a placeholder no agent id or folder can match.
        fn intersect(a: &[String], b: &[String]) -> Vec<String> {
            match (a.is_empty(), b.is_empty()) {
                (true, _) => b.to_vec(),
                (_, true) => a.to_vec(),
                _ => {
                    let both: Vec<String> = a.iter().filter(|x| b.contains(x)).cloned().collect();
                    if both.is_empty() { vec![NOTHING.to_owned()] } else { both }
                }
            }
        }
        fn stricter(a: PermissionDefault, b: PermissionDefault) -> PermissionDefault {
            use PermissionDefault::*;
            match (a, b) {
                (Deny, _) | (_, Deny) => Deny,
                (Ask, _) | (_, Ask) => Ask,
                _ => Allow,
            }
        }
        DevicePolicy {
            allowed_agents: intersect(&self.allowed_agents, &local.allowed_agents),
            allowed_cwds: intersect(&self.allowed_cwds, &local.allowed_cwds),
            max_sessions: self.max_sessions.min(local.max_sessions),
            orchestrator_may_start: self.orchestrator_may_start && local.orchestrator_may_start,
            default_permission: stricter(self.default_permission, local.default_permission),
            orchestrated_permission: stricter(self.orchestrated_permission, local.orchestrated_permission),
            orchestrated_ask_all: self.orchestrated_ask_all || local.orchestrated_ask_all,
            auto_allow_kinds: self.auto_allow_kinds.iter().filter(|k| local.auto_allow_kinds.contains(k)).cloned().collect(),
            approval_timeout_secs: self.approval_timeout_secs.min(local.approval_timeout_secs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_policy_only_restricts() {
        let remote = DevicePolicy {
            allowed_agents: vec!["claude-code".into(), "hermes".into()],
            default_permission: PermissionDefault::Allow,
            auto_allow_kinds: vec!["read".into(), "edit".into()],
            ..Default::default()
        };
        let local = DevicePolicy { allowed_agents: vec!["hermes".into()], orchestrator_may_start: false, ..Default::default() };
        let p = remote.restrict(&local);
        assert_eq!(p.allowed_agents, vec!["hermes".to_string()]);
        assert_eq!(p.default_permission, PermissionDefault::Ask);
        assert!(!p.orchestrator_may_start);
        assert_eq!(p.auto_allow_kinds, vec!["read".to_string()]);
    }

    #[test]
    fn disjoint_restrictions_mean_nothing_not_everything() {
        let remote = DevicePolicy { allowed_agents: vec!["claude-code".into()], allowed_cwds: vec!["/srv".into()], ..Default::default() };
        let local = DevicePolicy { allowed_agents: vec!["hermes".into()], allowed_cwds: vec!["/home".into()], ..Default::default() };
        let p = remote.restrict(&local);
        assert_eq!(p.allowed_agents, vec![NOTHING.to_string()]);
        assert_eq!(p.allowed_cwds, vec![NOTHING.to_string()]);
        assert!(!p.allowed_agents.is_empty(), "must not collapse to 'all'");
    }
}

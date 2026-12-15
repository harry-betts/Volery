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
    },
    /// A user (or orchestrator) message to the agent.
    Prompt {
        /// Message text.
        text: String,
    },
    /// Streamed agent output: ACP `session/update` notification bodies, batched
    /// (≤ 250 ms per envelope) and passed through verbatim.
    AgentUpdate {
        /// Raw ACP `update` objects.
        updates: Vec<serde_json::Value>,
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
    /// What a device is and what it can run (envelope kind `Direct`).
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
    },
    /// New policy for a device (envelope kind `Policy`, signed by a client).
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
}

/// A multi-device task, carried by its orchestrator session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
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

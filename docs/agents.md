# Agents

`voleryd` talks to agents with the [Agent Client Protocol](https://agentclientprotocol.com) (ACP): it starts the agent as a child process and speaks JSON-RPC over its stdin/stdout. It advertises no file-system or terminal capabilities, so agents use their own tools and ask permission through ACP, which Volery turns into approval cards.

## Detected automatically

| Agent | Detected when | Command run |
|---|---|---|
| Claude Code | `claude-agent-acp` on PATH, or `claude` + `npx` | `claude-agent-acp` / `npx -y @agentclientprotocol/claude-agent-acp` |
| Codex | `codex-acp`, or `codex` + `npx` | `codex-acp` / `npx -y @agentclientprotocol/codex-acp` |
| Hermes | `hermes` | `hermes acp` |
| OpenCode | `opencode` | `opencode acp` |
| Goose | `goose` | `goose acp` |
| Gemini CLI | `gemini` | `gemini --experimental-acp` |
| OpenClaw | `openclaw` | `openclaw acp` (bridges to your OpenClaw Gateway) |
| Mock agent | `VOLERY_MOCK_AGENT=1` | `voleryd mock-agent` (for testing, costs nothing) |

Each agent uses whatever login it already has on that device. Volery never sees agent credentials. If an agent isn't logged in, its error appears in the chat (for example Claude Code says "Authentication required"; run `claude auth login` or set `CLAUDE_CODE_OAUTH_TOKEN` on that device).

Only Claude Code (adapter handshake), the mock agent, and the fleet MCP path were exercised in testing. The other commands follow each project's published ACP entry point and may need adjusting; override them as below.

## Adding or overriding agents

Create `~/.config/volery/agents.json` on the device:

```json
{
  "agents": [
    { "id": "claude-code", "name": "Claude Code", "command": ["/opt/claude-agent-acp"] },
    { "id": "my-agent", "name": "My agent", "command": ["my-agent", "--acp"] }
  ],
  "disable": ["gemini"]
}
```

Same `id` replaces the built-in entry. Restart `voleryd` afterwards.

## Orchestrator

On the orchestrator host, a task's agent also gets the `volery-fleet` MCP server (`voleryd fleet-mcp`), with tools `fleet_list_devices`, `fleet_start_session`, `fleet_send`, `fleet_wait`, `fleet_read` and `fleet_cancel`. Any ACP agent that supports MCP servers can orchestrate. The tools only reach devices you picked for that task, within its session and time limits.

## Built-in orchestrator (your own key)

Any device can run Volery's own orchestrator for multi-device tasks, using a model you choose and pay for directly:

1. Open the device's **Device settings → Orchestrator model**.
2. Pick **Anthropic** (default model `claude-opus-5-5`), **OpenAI**, **OpenRouter**, or **Ollama** (a local model, nothing leaves the device), and paste your API key.
3. Start a task and choose **Volery orchestrator** as the agent.

The key is sent end-to-end encrypted to that device and stored only there (`orchestrator.json`, owner-only); the web app can see whether a key is set, never the key. Only admin browsers can change it. The orchestrator's only tools are the fleet tools for the task's signed grant, it can't approve anything (devices ask you), and it stops at a per-task token budget (2 million tokens by default). With Anthropic models that support it, refusals fall back to another model automatically (server-side fallbacks).

## Coding workspaces

For code, start a chat with a **branch** (or use **Workspaces → New workspace**). The device creates a `git worktree` of the repository on that branch, so several agents can work on one repository at once without touching each other's files. The workspace records the commit it started from.

In the chat, **Workspace** opens a panel:

- **Review**: everything the agent changed since the workspace started (including new files). Click a line to comment; **Send to agent** turns your comments into one prompt with `file:line` anchors.
- **Terminal**: a real shell in the workspace (a PTY on the device), end-to-end encrypted like chats. It keeps running when you leave and reattaches when you come back.
- **Run**: run a one-off command (tests, builds) and see its output and exit code, up to 10 minutes.
- **Git**: commit, push, and open a pull request with the device's own GitHub CLI (`gh`, signed in on the device); see the PR's checks. Volery never holds forge credentials.
- **Archive** removes the worktree; the branch and its commits stay.

The **Workspaces** board shows every workspace on your online devices by state: needs approval, running, ready for review, idle. The orchestrator can also start coding sessions on a branch (`fleet_start_session` with `cwd` and `branch`), and its results list the files each agent changed.

Terminals, committing, pushing, opening PRs, running commands and archiving need an admin browser; the orchestrator can never open a terminal. A device's policy can leave `terminal` out of its allowed agents to disable terminals there.

## Signing agents in, and choosing the model

**Device settings → Agents** shows whether each agent is signed in to its provider. **Sign in** runs the agent's own sign-in on the device (for example `claude auth login` or `codex login --device-auth`) in a terminal you see in the browser: open the sign-in page it gives you, sign in, and paste the code back if it asks. The credentials stay on the device, with the agent's own CLI; Volery's server never sees them. New chats show the same **Sign in** button when the chosen agent isn't signed in.

When you start a chat you can pick the **model**, **effort** and **mode** up front (plus anything else the agent offers, under "More options"). Each picker starts on what the agent would use anyway, labelled "(default)", e.g. "Sonnet 5.5 (default)". The device learns which ones an agent offers the first time you choose it (it starts the agent briefly without sending a prompt, so nothing is spent) and from every chat after that. You can still change both during the chat.

Custom agents in `agents.json` can declare their own `login` and `status` commands.

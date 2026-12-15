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

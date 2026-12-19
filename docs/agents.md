# Agents

An **agent** is an AI coding tool installed on one of your machines. Volery finds it, runs it there over the [Agent Client Protocol](https://agentclientprotocol.com) (ACP), and uses that machine's files and login.

## Get started in three steps

1. Install an agent on the machine, using the table below or the commands under **Device settings → Agents → Add another agent**.
2. Press **Check again** in the app.
3. If it isn't signed in already, press **Sign in** next to it (see [Sign an agent in](#sign-an-agent-in)).

## Agents that work out of the box

The install commands are for Linux and macOS. On Windows, the `npm i -g` ones should work; for the others, follow the agent's install page.

| Agent | Install | Sign in |
|---|---|---|
| Claude Code | `curl -fsSL https://claude.ai/install.sh \| bash` (also needs Node.js) | In the app (`claude auth login`) |
| Codex | `npm i -g @openai/codex` | In the app (`codex login --device-auth`) |
| Gemini CLI | `npm i -g @google/gemini-cli` | In the app (it opens `gemini`: sign in, then type `/quit`) |
| GitHub Copilot | `npm i -g @github/copilot` | In the app (`copilot login`) |
| Cursor | `curl https://cursor.com/install -fsS \| bash` | In the app (`cursor-agent login`) |
| Grok Build | `npm i -g @xai-official/grok` | In the app (`grok login --device-auth`) |
| OpenCode | `curl -fsSL https://opencode.ai/install \| bash` | In the app (`opencode auth login`) |
| Antigravity CLI | Download from [antigravity.google](https://antigravity.google) | On the machine |
| Qwen Code | `npm i -g @qwen-code/qwen-code` | On the machine: run `qwen`, then `/auth` |
| Augment (Auggie) | `npm i -g @augmentcode/auggie` | In the app (`auggie login`) |
| Kimi Code | `npm i -g @moonshot-ai/kimi-code` | In the app (`kimi login`) |
| Goose | `curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh \| bash` | In the app (`goose configure`) |
| Kiro | `curl -fsSL https://cli.kiro.dev/install \| bash` | In the app (`kiro-cli login --use-device-flow`) |
| Factory Droid | `curl -fsSL https://app.factory.ai/cli \| sh` | On the machine: run `droid`, then `/login` |
| Mistral Vibe | `uv tool install mistral-vibe` | In the app (`vibe --setup`) |
| Cline | `npm i -g cline` | In the app (`cline auth`) |
| Junie | Download from [junie.jetbrains.com](https://junie.jetbrains.com) | On the machine |
| Kilo Code | `npm i -g @kilocode/cli` | In the app (`kilo auth login`) |
| Qoder CLI | `npm i -g @qoder-ai/qodercli` | On the machine |
| Devin | See [docs.devin.ai/cli](https://docs.devin.ai/cli) | On the machine |
| OpenHands | `uv tool install openhands` | On the machine |
| Hermes | See [the Hermes docs](https://hermes-agent.nousresearch.com/docs/user-guide/features/acp) | Uses its own setup |
| OpenClaw | See [docs.openclaw.ai](https://docs.openclaw.ai/cli/acp) | Uses your OpenClaw Gateway |

- Claude Code and Codex need `npx`, `bunx` or `pnpm` to fetch their ACP adapter, unless you installed the adapter yourself.
- Gemini CLI needs a paid Gemini API key or Vertex AI. With a personal Google account, use Antigravity CLI.
- Qwen Code needs an API key.
- Only Claude Code, Codex and OpenCode have been tested on a real machine. If another doesn't start, see [Add or change an agent](#add-or-change-an-agent).

<details>
<summary>The exact command Volery runs for each agent</summary>

| Agent | Found when this is installed | Command run |
|---|---|---|
| Claude Code | `claude-agent-acp`, or `claude` plus `npx`, `bunx` or `pnpm` | `claude-agent-acp`, or `npx -y @agentclientprotocol/claude-agent-acp@0.117.1` |
| Codex | `codex-acp`, or `codex` plus `npx`, `bunx` or `pnpm` | `codex-acp`, or `npx -y @agentclientprotocol/codex-acp@2.15.0` |
| Gemini CLI | `gemini` | `gemini --acp` |
| GitHub Copilot | `copilot` | `copilot --acp` |
| Cursor | `cursor-agent` | `cursor-agent acp` |
| Grok Build | `grok` | `grok agent stdio` |
| Antigravity CLI | `antigravity` | `antigravity acp --process-per-session` |
| Qwen Code | `qwen` | `qwen --acp` |
| Augment (Auggie) | `auggie` | `auggie --acp` |
| Kimi Code | `kimi` | `kimi acp` |
| OpenCode | `opencode` | `opencode acp` |
| Goose | `goose` | `goose acp` |
| Kiro | `kiro-cli` | `kiro-cli acp` |
| Factory Droid | `droid` | `droid exec --output-format acp` |
| Mistral Vibe | `vibe-acp` | `vibe-acp` |
| Cline | `cline` | `cline --acp` |
| Junie | `junie` | `junie --acp=true` |
| Kilo Code | `kilo` or `kilocode` | `kilo acp` (or `kilocode acp`) |
| Qoder CLI | `qodercli` | `qodercli --acp` |
| Devin | `devin` | `devin acp` |
| OpenHands | `openhands` | `openhands acp` |
| Hermes | `hermes` | `hermes acp` |
| OpenClaw | `openclaw` | `openclaw acp` |

</details>

## How Volery finds agents

`voleryd` searches the machine's `PATH` and the folders agents usually install to, such as `~/.local/bin`, `~/.npm-global/bin`, `~/.bun/bin` and Homebrew's. To see what it found, run this on the machine:

```bash
voleryd agents
```

After installing an agent, press **Check again** under **Device settings → Agents → Add another agent**. If that doesn't find it, the install probably created a new folder (such as `~/.bun/bin`), and `voleryd` only adds folders that existed when it started. Restart it (open chats keep running):

```bash
# Linux
systemctl --user restart voleryd

# macOS
launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist
launchctl load ~/Library/LaunchAgents/dev.volery.voleryd.plist
```

```powershell
# Windows (PowerShell)
voleryd stop
voleryd run --background
```

<details>
<summary>Every folder Volery searches</summary>

These come after your own `PATH`.

- In your home folder: `.local/bin`, `.npm-global/bin`, `.bun/bin`, `.cargo/bin`, `.volta/bin`, `.deno/bin`, `go/bin`, `.opencode/bin`, `.local/share/pnpm`, `Library/pnpm`, `.yarn/bin`, `.local/share/fnm/aliases/default/bin`, and the `bin` folder of every Node version under `.nvm/versions/node` (newest first).
- System folders: `/usr/local/bin`, `/opt/homebrew/bin`, `/home/linuxbrew/.linuxbrew/bin`, `/snap/bin`.
- Windows: `%APPDATA%\npm`, `%LOCALAPPDATA%\pnpm`, `%LOCALAPPDATA%\Volta\bin`, `%LOCALAPPDATA%\Microsoft\WinGet\Links`, `%LOCALAPPDATA%\Programs\Volery` and `%USERPROFILE%\scoop\shims`. Anything in `PATHEXT` counts, such as `npx.cmd`.

</details>

## Sign an agent in

From the web app (admin browsers only):

1. Open **Device settings → Agents** and press **Sign in** next to the agent.
2. Open the link it shows and sign in with your provider.
3. If the page gives you a code, paste it into Volery and press **Send code**.

For agents marked "On the machine", run their sign-in in a terminal there, or in the **Terminal** tab of a [workspace](#coding-on-a-branch).

Your provider credentials stay on the machine. Volery's server never sees them.

<details>
<summary>How Volery knows whether an agent is signed in</summary>

Some agents have a status command, which Volery runs: `claude auth status`, `codex login status`, `cursor-agent status --format json`, `opencode auth list --format json`, `kiro-cli whoami --format json`. A JSON `loggedIn` or `authenticated` decides, a JSON list of credentials means signed in if it isn't empty, and otherwise the exit code decides. Each check gets 15 seconds; one that times out keeps its last answer.

For these, Volery looks for a credentials file or variable:

| Agent | What Volery looks for |
|---|---|
| Gemini CLI | `~/.gemini/oauth_creds.json`, `GEMINI_API_KEY` or `GOOGLE_API_KEY` |
| GitHub Copilot | `COPILOT_GITHUB_TOKEN` |
| Grok Build | `~/.grok/auth.json` or `XAI_API_KEY` |
| Qwen Code | `~/.qwen/oauth_creds.json` or `DASHSCOPE_API_KEY` |
| Augment (Auggie) | `~/.augment/session.json` or `AUGMENT_SESSION_AUTH` |
| Goose | `~/.config/goose/config.yaml` |
| Factory Droid | `FACTORY_API_KEY` |
| Mistral Vibe | `~/.vibe/.env` or `MISTRAL_API_KEY` |
| Qoder CLI | `QODER_PERSONAL_ACCESS_TOKEN` |

If none is found, or the agent isn't listed, Volery can't tell whether it's signed in.

</details>

## Choose the model, effort and mode

Pick the **model** when you start a chat; **effort**, **mode** and other settings the agent offers are under **More options**. You can change them during the chat too.

The model starts on the newest main model of the agent's provider: for Anthropic, the newest **Sonnet**; for others, the newest version of the model the agent picks itself (a newer `gpt-6.1-sol` over `gpt-6-sol`). A model you set up yourself, such as a local one, stays. The list marks it **(default)**. Pick another and Volery remembers it for that device.

Other settings start on the agent's own default, except that Volery starts some agents in a mode that asks you first:

- **Claude Code** starts in **Auto** (Claude decides routine permissions itself). Choose **Manual** under **More options** to be asked every time. Chats a task starts use the settings picked for the task.
- **Codex** starts in **Workspace access**: it works freely inside the chat's folder and asks before going outside it or using the network.
- **OpenCode** is told to ask before running commands or editing files, unless your OpenCode config already has permission rules.

Other agents decide for themselves when to ask. Hermes, for example, only asks about commands it considers dangerous.

Agents have no terminal to type into, so a command that wants a password (such as `sudo`) fails.

## Add or change an agent

Create `agents.json` on the machine:

| System | File |
|---|---|
| Linux, macOS | `~/.config/volery/agents.json` (or `$XDG_CONFIG_HOME/volery/agents.json`) |
| Windows | `%APPDATA%\Volery\agents.json` |

If you set `VOLERY_HOME` or `--home`, it goes in that folder.

```json
{
  "agents": [
    {
      "id": "my-agent",
      "name": "My agent",
      "command": ["my-agent", "--acp"],
      "login": ["my-agent", "login"],
      "status": ["my-agent", "whoami", "--json"]
    }
  ]
}
```

- `id`: a short name, unique on this machine.
- `name`: what the app shows.
- `command`: starts the agent in ACP mode.
- `login` (optional): a command that signs the agent in and exits. It adds a **Sign in** button. Don't use a command that starts a chat: an argument the agent doesn't know may be taken as a prompt.
- `status` (optional): a command that says whether it's signed in, or `"@credentials"` followed by files and variables. Any file that exists, or variable that is set, means signed in:

  ```json
  "status": ["@credentials", "~/.my-agent/auth.json", "$MY_AGENT_API_KEY"]
  ```

To change a built-in agent, use its id. Your entry replaces Volery's:

```json
{
  "agents": [
    { "id": "claude-code", "name": "Claude Code", "command": ["/opt/claude-agent-acp"] }
  ]
}
```

The built-in ids are `claude-code`, `codex`, `gemini`, `github-copilot`, `cursor`, `grok-build`, `antigravity`, `qwen-code`, `auggie`, `kimi`, `opencode`, `goose`, `kiro`, `factory-droid`, `mistral-vibe`, `cline`, `junie`, `kilo`, `qoder`, `devin`, `openhands`, `hermes`, `openclaw`.

After saving, press **Check again** or restart `voleryd`. If the file has a mistake, `voleryd` logs the error and ignores the whole file.

## Turn an agent off

To hide an agent on one machine, add its id to `disable` in `agents.json` and press **Check again**:

```json
{
  "disable": ["gemini", "github-copilot"]
}
```

To keep it listed but control which agents chats may use, use **Device settings → Permissions → Folders, limits and agents → Agents that may run here**. With all ticked, agents you install later are allowed too.

## Coding on a branch

Start a chat with a **branch**, or use **Workspaces → New workspace**. The agent works in its own git worktree on that branch. See [Work on code in a workspace](using-volery.md#work-on-code-in-a-workspace).

## The built-in orchestrator

A [task](using-volery.md#run-one-task-on-several-devices) is run by an orchestrator on one device, its host. The orchestrator can be any agent on the host that supports MCP servers, or Volery's built-in one, which calls a model with your API key.

To set up the built-in one (admin browsers only):

1. Open the host's **Device settings → Tasks across devices**.
2. Press **Let this device host tasks**, if it doesn't already.
3. Press **Use the built-in orchestrator (needs an API key)**.
4. Pick a provider and a model, paste your API key, and press **Set up orchestrator**.

| Provider | Model filled in for you | Notes |
|---|---|---|
| Anthropic (Claude) | `claude-opus-5-5` | You can also set the effort (High is the default). |
| OpenAI | none: type one, e.g. `gpt-5` | Leave the API address empty for api.openai.com, or give the address of any OpenAI-compatible service. |
| OpenRouter | none: type one | Address `https://openrouter.ai/api/v1` is filled in. |
| Ollama on this device | `llama3.3` | No key needed. Runs on the machine. |

The API address must be `https://`, or `http://` to `localhost`, `127.0.0.1` or `[::1]`.

- You pay the provider directly.
- The key is stored only on the host, readable only by your user.
- The built-in orchestrator can only start and follow chats on the task's devices, within the task's limits. It can't run commands or touch files itself. For work on the host, tick the host as one of the task's devices.
- On the devices, only actions that look dangerous ask for approval (each device can be set to ask about everything). The orchestrator can't answer these.
- A task stops after 2 million tokens (input and output).
- With newer Claude models, if the model declines a request, Anthropic retries it on another model.

<details>
<summary>Token limit, and how other agents orchestrate</summary>

To change the token limit, edit `token_budget` (at least 10,000) in `orchestrator.json`, next to `agents.json`. New tasks use it. Saving the settings from the app resets it to 2 million.

Other agents get a `volery-fleet` MCP server (`voleryd fleet-mcp`) with the tools `fleet_list_devices`, `fleet_start_session`, `fleet_send`, `fleet_wait`, `fleet_read` and `fleet_cancel`. They only reach the task's devices and can't open a terminal. `fleet_start_session` can start a chat on a branch with `cwd` and `branch`.

</details>

## Try Volery without spending credits

Start `voleryd` with the scripted **Mock agent**:

```bash
VOLERY_MOCK_AGENT=1 voleryd run
```

If `voleryd` already runs as a service, stop it first (`systemctl --user stop voleryd` on Linux). The mock agent has a pretend sign-in that accepts any code. `voleryd mock-login` signs it in from the machine.

## Troubleshooting

**An agent doesn't show up.**

1. Run `voleryd agents` on the machine. If it's listed, press **Check again** in the app.
2. If not, check that it runs in a terminal there (for example `claude --version`).
3. Find where it lives (`which claude`, or `where.exe claude` on Windows). If that folder isn't [one Volery searches](#how-volery-finds-agents), add the agent to [`agents.json`](#add-or-change-an-agent) with its full path. If it is, restart `voleryd`.
4. Claude Code and Codex also need `npx`, `bunx` or `pnpm`, or their adapter (`claude-agent-acp`, `codex-acp`).

**Device settings says "Volery can't check its sign-in".**

This isn't an error. Start a chat; if the agent isn't signed in, it says so. If the agent uses an API key variable, set it for the `voleryd` service: a variable set only in your shell profile isn't visible to it.

**The agent fails to start.**

- Read the error in the chat. It's usually sign-in: press **Sign in**, or for Claude Code run `claude auth login` on the machine (or set `CLAUDE_CODE_OAUTH_TOKEN` there).
- Run `voleryd agents` to see the command Volery uses, and try it in a terminal. An agent that waits quietly for input is working.
- If the agent's ACP command changed, override it in [`agents.json`](#add-or-change-an-agent).
- For more detail, stop the service and run `RUST_LOG=debug voleryd run`.

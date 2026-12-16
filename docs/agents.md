# Agents

In Volery, an **agent** is an AI coding tool installed on one of your machines: Claude Code, Codex, Gemini CLI and so on. You chat with it from the browser; it runs on the machine, with that machine's files and that machine's login.

On each machine, `voleryd` finds the agents installed there and starts them when you open a chat. It talks to them through the [Agent Client Protocol](https://agentclientprotocol.com) (ACP), an open standard that lets one app drive many different coding agents. You don't need to set anything up for that: if an agent is in the table below, installing it is enough.

## Get started in three steps

1. **Install an agent on the machine.** In the web app, open **Device settings → Agents → Add another agent**. It lists the agents that machine doesn't have yet, each with its install command. Or use the table below.
2. **Press Check again.** Volery finds the new agent; no restart needed.
3. **Sign it in.** If the agent is already signed in on that machine, you're done. Otherwise press **Sign in** next to it (see [Sign an agent in](#sign-an-agent-in)).

Then open the device and start a chat.

## Agents that work out of the box

The install commands are for Linux and macOS. On Windows, the `npm i -g` ones should work as they are; for the others, follow the agent's own install page.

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

A few things worth knowing:

- **Claude Code** needs Node.js as well: Volery uses `npx` (or `bunx`, or `pnpm`) to fetch the small adapter that lets it chat with Claude Code.
- **Gemini CLI** needs a paid Gemini API key or Vertex AI. With a personal Google account, use Antigravity CLI instead.
- **Qwen Code** needs an API key.

Claude Code, Codex and OpenCode have been tested on a real machine. The others follow each project's published instructions and may need a small adjustment; if one doesn't start, see [Add or change an agent](#add-or-change-an-agent).

<details>
<summary>The exact command Volery runs for each agent</summary>

Volery looks for the program in the second column and starts the agent with the third.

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

The npm adapters for Claude Code and Codex are pinned to an exact version. Fetching `@latest` every time would let whoever controls the package change what runs on your machine.

</details>

## How Volery finds agents

`voleryd` looks for each agent's program on the machine's `PATH`, and also in the folders agents usually install to (such as `~/.local/bin`, `~/.npm-global/bin`, `~/.bun/bin` and Homebrew's folder). That way it finds agents installed for your user even when it runs as a background service with a short `PATH`. Agents also start with that wider `PATH`, so the helpers they need, such as `node`, are found.

To see what a machine has, run this on it:

```bash
voleryd agents
```

It prints one line per agent: its id, its name and the command Volery runs.

**Installed an agent while Volery was running?** Press **Check again** under **Device settings → Agents → Add another agent**. It finds new agents and checks sign-ins again.

**When to restart `voleryd`:** if Check again doesn't find an agent you just installed. This happens when the install created a brand-new folder (for example the first agent installed with Bun creates `~/.bun/bin`): `voleryd` only adds folders that existed when it started.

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

Chats that are already open keep running through a restart.

<details>
<summary>Every folder Volery searches</summary>

In your home folder: `.local/bin`, `.npm-global/bin`, `.bun/bin`, `.cargo/bin`, `.volta/bin`, `.deno/bin`, `go/bin`, `.opencode/bin`, `.local/share/pnpm`, `Library/pnpm`, `.yarn/bin`, `.local/share/fnm/aliases/default/bin`, and the `bin` folder of every Node version under `.nvm/versions/node` (newest first).

System folders: `/usr/local/bin`, `/opt/homebrew/bin`, `/home/linuxbrew/.linuxbrew/bin`, `/snap/bin`.

On Windows, also: `%APPDATA%\npm`, `%LOCALAPPDATA%\pnpm`, `%LOCALAPPDATA%\Volta\bin`, `%LOCALAPPDATA%\Microsoft\WinGet\Links`, `%LOCALAPPDATA%\Programs\Volery` and `%USERPROFILE%\scoop\shims`. Programs ending in `.exe`, `.cmd` or `.bat` (anything in `PATHEXT`) count, so `npx` is found as `npx.cmd`.

These folders come after your own `PATH`, so a folder you set yourself wins.

</details>

## Sign an agent in

Each agent uses the login it already has on that machine. If you've already used Claude Code there, for example, it just works.

**From the web app:** open **Device settings → Agents** and press **Sign in** next to the agent. Volery runs the agent's own sign-in on the machine and shows it to you:

1. Open the sign-in link it shows.
2. Sign in with your provider.
3. If the page gives you a code, paste it back into Volery and press **Send code**. Some providers only ask you to confirm a code on their page.

The new chat form shows the same **Sign in** button when the agent you picked isn't signed in.

**On the machine:** run the agent's sign-in yourself, in a terminal there. Use this for agents marked "On the machine" in the table above. You can also use the **Terminal** tab of a [workspace](#coding-on-a-branch) to do it from the browser.

Your provider credentials stay on the machine, with the agent's own tool. Volery's server never sees them. Only admin browsers can sign agents in; other members see "Ask an admin to sign it in".

<details>
<summary>How Volery knows whether an agent is signed in</summary>

Some agents have a status command (`claude auth status`, `codex login status`, `cursor-agent status --format json`, `opencode auth list --format json`, `kiro-cli whoami --format json`). Volery runs it and reads the answer.

For others, Volery looks for the agent's credentials file or API key variable:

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

Finding one of these means "signed in". Not finding one means "can't tell", because the agent may keep its key somewhere else. Variables count only if `voleryd` itself sees them (see [Troubleshooting](#troubleshooting)).

The rest (Antigravity, Kimi Code, Cline, Junie, Kilo Code, Devin, OpenHands, Hermes, OpenClaw) have no check, so Volery can't tell.

The details: a status command's JSON `loggedIn` (or `authenticated`) decides; a JSON list of credentials means signed in when it isn't empty; otherwise the exit code decides. All checks run at once, each for at most 15 seconds, and a check that times out keeps its last answer.

</details>

## Choose the model, effort and mode

When you start a chat, pick the **model**, the **effort** (how hard it thinks) and the **mode** (for example, whether it asks before editing). Anything else the agent offers is under **More options**. You can change them again during the chat.

Each setting starts on what the agent would use anyway, labelled "(default)", for example "Sonnet 5.5 (default)".

The exception is asking for permission. Some agents decide for themselves what's safe to run unless told otherwise, so Volery starts them in a mode that asks you:

- **Claude Code** starts in **Manual**.
- **Codex** starts in **Workspace access**: it works freely inside the chat's folder and asks before going outside it or using the network.
- **OpenCode** is told to ask before running commands or editing files, unless your OpenCode config already has permission rules of its own.

You can still pick a freer mode for any chat. Other agents decide when to ask; Hermes, for example, only asks about commands it considers dangerous.

Agents don't have a terminal to type into, so a command that wants a password (such as `sudo`) fails and says so instead of waiting.

The first time you pick an agent, its model list may say "Loading models…" for a moment: the machine starts the agent briefly to ask what it offers, without sending it a prompt, so this costs nothing. After that, every chat keeps the list up to date.

## Add or change an agent

Use `agents.json` to add an agent Volery doesn't know, or to change how it runs one it does.

Where the file goes, on the machine:

| System | File |
|---|---|
| Linux, macOS | `~/.config/volery/agents.json` |
| Windows | `%APPDATA%\Volery\agents.json` |

(If you set `VOLERY_HOME` or `--home`, it goes in that folder instead. On Linux and macOS, `$XDG_CONFIG_HOME/volery` is used when `XDG_CONFIG_HOME` is set.)

Here is a file that adds one agent:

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
- `command`: the program and arguments that start the agent in ACP mode. The agent's docs usually call this its "ACP" or "Zed" mode.
- `login` (optional): a command that signs the agent in and then exits. With it, the app shows a **Sign in** button. Don't use a command that starts a chat: an argument the agent doesn't know may be taken as a prompt.
- `status` (optional): how to tell whether it's signed in. Either a command (as above), or `"@credentials"` followed by files and variables:

  ```json
  "status": ["@credentials", "~/.my-agent/auth.json", "$MY_AGENT_API_KEY"]
  ```

  `~/` means your home folder. Any file that exists, or variable that is set, means "signed in".

**To change a built-in agent**, use its id. Your entry replaces Volery's. For example, to run Claude Code's adapter from a fixed path:

```json
{
  "agents": [
    { "id": "claude-code", "name": "Claude Code", "command": ["/opt/claude-agent-acp"] }
  ]
}
```

The ids are those shown by `voleryd agents`: `claude-code`, `codex`, `gemini`, `github-copilot`, `cursor`, `grok-build`, `antigravity`, `qwen-code`, `auggie`, `kimi`, `opencode`, `goose`, `kiro`, `factory-droid`, `mistral-vibe`, `cline`, `junie`, `kilo`, `qoder`, `devin`, `openhands`, `hermes`, `openclaw`.

After saving the file, press **Check again** in the app (or restart `voleryd`). If the file has a mistake, `voleryd` logs the error and ignores the whole file.

## Turn an agent off

To hide an installed agent on one machine, list its id under `disable` in `agents.json`:

```json
{
  "disable": ["gemini", "github-copilot"]
}
```

Then press **Check again**. You can combine `agents` and `disable` in the same file.

To keep an agent installed but stop chats from using it, use **Device settings → Permissions → Allowed agents** instead. If you tick none, all installed agents are allowed.

## Coding on a branch

For code, start a chat with a **branch** (or use **Workspaces → New workspace**). The machine creates a separate copy of the repository on that branch (a `git worktree`), so several agents can work on one repository at once without touching each other's files.

In the chat, **Workspace** opens a panel with four tabs:

- **Review**: everything the agent changed since the workspace started, including new files. Click a line to comment; **Send to agent** sends all your comments as one message, with `file:line` references.
- **Terminal**: a real shell in the workspace, end-to-end encrypted like chats. It keeps running when you leave and reconnects when you come back.
- **Run**: run one command (tests, a build) and see its output and exit code. It can run for up to 10 minutes.
- **Git**: commit, push and open a pull request using the machine's own GitHub CLI (`gh`, signed in on the machine), and see the pull request's checks. Volery never holds your GitHub credentials.

**Archive workspace** removes the copy; the branch and its commits stay.

The **Workspaces** page shows every workspace on your online devices, grouped by state: needs approval, running, ready for review, idle.

Terminals, committing, pushing, opening pull requests, running commands and archiving need an admin browser.

## The built-in orchestrator

A **task** is one request that Volery splits across several of your machines. One device hosts the task and runs an orchestrator: an agent that starts chats on the devices you pick, follows them, and reports back. The host can be one of those devices: its part of the work runs in a chat of its own, like everyone else's.

The orchestrator can be any agent installed on the host, such as Claude Code. Or you can use Volery's own **built-in orchestrator**, which calls a model with an API key you provide.

**Set it up** (admin browsers only):

1. Open the host machine's **Device settings → Tasks across devices**.
2. Press **Let this device host tasks**, if it doesn't already.
3. Press **Use the built-in orchestrator (needs an API key)**.
4. Pick a provider, a model, and paste your API key. Press **Set up orchestrator**.

| Provider | Model filled in for you | Notes |
|---|---|---|
| Anthropic (Claude) | `claude-opus-5-5` | You can also set the effort (High is the default). |
| OpenAI | none: type one, e.g. `gpt-5` | Leave the API address empty for api.openai.com. Any OpenAI-compatible service works if you give its address. |
| OpenRouter | none: type one | Address `https://openrouter.ai/api/v1` is filled in. |
| Ollama on this device | `llama3.3` | No key needed. Runs on the machine; nothing leaves it. |

The API address must start with `https://`. Plain `http://` is only allowed to the machine itself (`localhost`, `127.0.0.1` or `[::1]`), so your key never crosses the network unencrypted.

**Use it:** go to **Tasks → New task**. When the built-in orchestrator is set up, it's chosen for you, shown as "Volery orchestrator" with its model.

What to expect:

- Calls go from the machine to the provider with your key, and you pay the provider directly.
- Your key is sent end-to-end encrypted to the machine and stored only there, readable only by your user. The web app can see whether a key is saved, never the key itself.
- The orchestrator's only tools are the ones for the task: it can start and follow chats on the devices you picked, within the task's limits on chats and time. It can't run commands or touch files itself; for work on the host, pick the host as one of the task's devices.
- Its own tools never ask for approval. On the devices, only actions that look dangerous ask (each device can be set to ask about everything), and it can't approve those: you answer.
- A task stops once it has used 2 million tokens (input and output together).
- With newer Claude models, if the model declines a request, Anthropic retries it on another model automatically.

<details>
<summary>Where the settings are stored, and how other agents orchestrate</summary>

The settings are in `orchestrator.json`, in the same folder as `agents.json`. To change the token limit, edit `token_budget` there (at least 10,000); new tasks use it. Saving the settings from the app again sets it back to 2 million.

Any agent on the host can orchestrate if it supports MCP servers. For a task, Volery gives it a `volery-fleet` MCP server (`voleryd fleet-mcp`) with these tools: `fleet_list_devices`, `fleet_start_session`, `fleet_send`, `fleet_wait`, `fleet_read` and `fleet_cancel`. They only reach the devices you picked for that task. `fleet_start_session` can also start a coding chat on a branch (with `cwd` and `branch`), and its results list the files each agent changed. The orchestrator can never open a terminal.

</details>

## Try Volery without spending credits

Volery has a **mock agent**: a scripted, pretend agent that costs nothing. Start `voleryd` with `VOLERY_MOCK_AGENT=1`:

```bash
VOLERY_MOCK_AGENT=1 voleryd run
```

If `voleryd` already runs as a service on that machine, stop it first (`systemctl --user stop voleryd` on Linux), or you'll have two copies running.

"Mock agent" then appears in the agent list. It even has a pretend sign-in, so you can try the **Sign in** dialog: it shows a fake link, and any code you paste signs it in. On the machine, `voleryd mock-login` does the same.

## Troubleshooting

**An agent doesn't show up.**

1. Run `voleryd agents` on the machine. If the agent is listed there, press **Check again** in the app.
2. If it isn't, check that the agent's program runs in a terminal on that machine (for example `claude --version`).
3. If it does run there, find where it lives (`which claude`, or `where.exe claude` on Windows). If that folder isn't one of [the folders Volery searches](#how-volery-finds-agents), add the agent to [`agents.json`](#add-or-change-an-agent) with its full path. If the folder is one of them but was created after `voleryd` started, restart `voleryd`.
4. Claude Code and Codex also need `npx`, `bunx` or `pnpm` (that is, Node.js, Bun or pnpm), unless you've installed their adapter (`claude-agent-acp`, `codex-acp`) yourself.

**Device settings says "Volery can't check its sign-in".**

This is not an error. The agent has a sign-in, but Volery has no reliable way to ask whether it's done (see [How Volery knows](#sign-an-agent-in)). Start a chat: if the agent isn't signed in, it tells you in the chat, and you can press **Sign in**.

If the agent uses an API key variable, `voleryd` must see it. A variable set only in your shell profile isn't visible to the background service. Sign in with the agent's own login instead, or set the variable for the service.

**The agent fails to start, or the chat shows an error straight away.**

- Read the error in the chat. Most often it's sign-in: for example, Claude Code says "Authentication required". Press **Sign in**, or on the machine run `claude auth login` (or set `CLAUDE_CODE_OAUTH_TOKEN` there).
- Run `voleryd agents` to see the exact command Volery uses, and try it in a terminal on the machine. An agent that waits quietly for input is working; one that prints an error and exits shows you the problem.
- If the agent's ACP command changed in a new version, override it in [`agents.json`](#add-or-change-an-agent).
- For more detail, run `voleryd` in the foreground with `RUST_LOG=debug voleryd run` (stop the service first).

---

For developers: the design behind agents, sign-in and the orchestrator is in [DESIGN.md](../DESIGN.md) and [docs/decisions/](decisions/).

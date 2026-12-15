# Volery

[![CI](https://github.com/harry-betts/Volery/actions/workflows/ci.yml/badge.svg)](https://github.com/harry-betts/Volery/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/harry-betts/Volery?include_prereleases&sort=semver)](https://github.com/harry-betts/Volery/releases)

Use the AI agents on all your machines from one place in your browser, on a server you run yourself, end-to-end encrypted.

> A volery is a flock of birds: many acting as one.

## What it does

- **Chat with the agent on any of your machines, from any browser.** Claude Code, Codex, Gemini CLI, GitHub Copilot, Cursor, OpenCode, Goose and more than a dozen others are found automatically and run with that machine's own logins. See [supported agents](docs/agents.md).
- **Approve risky actions.** When an agent wants to run a command or change a file, you see exactly what it wants and choose Allow or Deny. Each machine has its own rules for what needs asking.
- **Run one task across several machines.** Describe the job once; an orchestrator agent splits it up, hands each machine its part and reports back.
- **No open ports, no SSH.** Each machine runs a small background service, `voleryd`, that connects out to your server.
- **The server can't read anything.** Chats, approvals and settings are encrypted in your browser and on your machines, with post-quantum keys. The server only passes sealed messages along. See [security](docs/security.md).

## Get started

You need a Linux machine with Docker, a domain name pointing at it, and ports 80 and 443 open. The full walk-through is in [Getting started](docs/getting-started.md).

**1. Run the server.**

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
```

**2. Create your account.** Open `https://volery.example.com` straight away and choose **Create an account**. Only the first account may sign up. Save the recovery key it shows you.

**3. Add a machine.** In the web app, open **Devices** and choose **Add device**. Run the command it shows on the machine you want to add.

On Linux or macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>
```

On Windows, in PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://volery.example.com -Code <join-code>
```

Check that the safety code in the terminal matches the one in your browser, then choose **Codes match, add device**. The machine's agents show up, and you can start a chat.

<details>
<summary>No public domain, or no Docker?</summary>

Using Tailscale instead of a public domain, running a release binary, and building from source are covered in [Self-hosting](docs/self-hosting.md). Prebuilt binaries and the web app for each version are on the [releases page](https://github.com/harry-betts/Volery/releases); the server image is `ghcr.io/harry-betts/volery`.

</details>

## Documentation

- [Getting started](docs/getting-started.md): from nothing to your first chat.
- [Using Volery](docs/using-volery.md): a tour of the web app: chats, approvals, tasks, workspaces and settings.
- [Devices](docs/devices.md): adding, updating and removing machines on Linux, macOS and Windows.
- [Agents](docs/agents.md): supported agents, signing them in, custom agents and the built-in orchestrator.
- [Self-hosting](docs/self-hosting.md): running the server with Docker, a release or from source; HTTPS, settings, upgrades and backups.
- [Security](docs/security.md): what Volery protects, in plain language, then the technical details.

All documentation is listed in [docs/README.md](docs/README.md).

## For developers

Run it locally:

```bash
cargo run -p volery-server                              # http://127.0.0.1:7878
npm --prefix ui install && npm --prefix ui run wasm
npm --prefix ui run dev                                 # http://localhost:5173 (proxies to the server)
```

Create an account in the browser, then **Devices → Add device** and run the `voleryd join …` command it shows (`cargo build -p voleryd` first). Add `VOLERY_MOCK_AGENT=1` to try it with a free scripted agent.

Run the tests:

```bash
cargo test --workspace      # crypto test vectors, tamper tests, server protocol, whole-system test with real daemons
scripts/wasm-kat.sh         # the same crypto vectors inside WebAssembly
scripts/test-install.sh     # the device installer's upgrade paths
npm --prefix ui run typecheck
```

Where things are:

| Path | What it is |
| --- | --- |
| `crates/crypto` | Suite 0x01: X-Wing, Ed25519 + ML-DSA-65, XChaCha20-Poly1305, HKDF, with official test vectors |
| `crates/protocol` | Envelopes, the signed roster, wire frames, payload types (exported to TypeScript) |
| `crates/core` | Endpoint logic: keyring, accounts, recovery, linking, enrolment, sessions |
| `crates/core-wasm` | The core for browsers (runs in a Web Worker) |
| `crates/net` | Async client for the server protocol (TLS with hybrid post-quantum key exchange) |
| `crates/server` | `volery-server`: routing and storage (SQLite); never sees plaintext |
| `crates/daemon` | `voleryd`: agents over ACP, policy, approvals, the orchestrator, the mock agent |
| `ui/` | The React web app |
| `deploy/` | `install.sh`, `install.ps1` (Windows), Dockerfile, Caddyfile, `docker-compose.yml` |
| `docs/` | User guides, and the design decisions (ADRs) in `docs/decisions/` |

The design and its roadmap are in [DESIGN.md](DESIGN.md); the reasoning behind major choices is in [docs/decisions/](docs/decisions/).

## Contributing and security

Bug reports and ideas are welcome as [GitHub issues](https://github.com/harry-betts/Volery/issues). Please report security problems privately, as described in [SECURITY.md](SECURITY.md).

## Licence

Volery is licensed under the [GNU AGPL-3.0-or-later](LICENSE). You can use, change and share it; if you share a changed version, or run one as a service for other people, you must publish your changes under the same licence.

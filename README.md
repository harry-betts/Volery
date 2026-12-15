# Volery

[![CI](https://github.com/harry-betts/Volery/actions/workflows/ci.yml/badge.svg)](https://github.com/harry-betts/Volery/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/harry-betts/Volery?include_prereleases&sort=semver)](https://github.com/harry-betts/Volery/releases)

A self-hostable, end-to-end encrypted, post-quantum control plane for the AI agents on all your devices. Chat with the agent on any machine from your browser, approve what it wants to do, or give one task to several machines and let an orchestrator coordinate them.

> A volery is a flock of birds: many acting as one.

- **Any agent**: Claude Code, Codex, Gemini CLI, GitHub Copilot, Cursor, Grok Build, Qwen Code, Auggie, Kimi, OpenCode, Goose, Kiro, Factory Droid, Mistral Vibe, Cline, Junie, Kilo Code and more, found automatically, via the Agent Client Protocol ([docs/agents.md](docs/agents.md)).
- **No SSH, no open ports**: each device runs `voleryd`, which dials out to your server.
- **The server can't read anything**: X-Wing (X25519 + ML-KEM-768) key exchange, Ed25519 + ML-DSA-65 signatures, XChaCha20-Poly1305. See [docs/security.md](docs/security.md).
- **You stay in charge**: risky actions need your approval in the browser; per-device policy decides the rest.

**Status:** design v0.4 ([DESIGN.md](DESIGN.md)) with roadmap phases R1–R3 built: durable encrypted history, restart-safe sessions, per-browser admin keys, push, the Inbox, a built-in orchestrator, coding workspaces with review, terminals and git, choosing model/effort/mode per chat, and signing agents in to their providers from the web. Hosted-business and app work (R4/R5) is partly done; see the roadmap (§15).

## Get started

**1. Run the server** (any Linux machine with Docker; your domain's DNS pointing at it, ports 80 and 443 open):

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
```

Open `https://volery.example.com` and create your account straight away (only the first account may sign up). Using Tailscale instead of a public domain, building from source, and running without Docker are covered in [docs/self-hosting.md](docs/self-hosting.md).

**2. Add your devices.** In the web app, open Devices → Add device and run the command it shows on the machine. It looks like this:

```bash
curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>
```

On Windows, pick **Windows** there and paste the command into PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://volery.example.com -Code <join-code>
```

The installer downloads `voleryd` from your server (or, for platforms your server has no build for, the matching [release](https://github.com/harry-betts/Volery/releases) from GitHub), asks to join your account and sets up a service (on Windows, a scheduled task that starts it when you sign in). Compare the safety code in the terminal with the browser, approve, and the device's agents show up.

Prebuilt binaries and the web app for each version are on the [releases page](https://github.com/harry-betts/Volery/releases); the server image is `ghcr.io/harry-betts/volery`.

## Development

```bash
cargo run -p volery-server                              # http://127.0.0.1:7878
npm --prefix ui install && npm --prefix ui run wasm
npm --prefix ui run dev                                 # http://localhost:5173 (proxies to the server)
```

Create an account in the browser, then Devices → Add device and run the `voleryd join …` command it shows (`cargo build -p voleryd` first; add `VOLERY_MOCK_AGENT=1` to try it with a free scripted agent).

## Layout

```
crates/crypto      suite 0x01: X-Wing, Ed25519+ML-DSA-65, XChaCha20-Poly1305, HKDF (+ official test vectors)
crates/protocol    envelopes, signed roster, wire frames, payload types (→ TypeScript)
crates/core        endpoint logic: keyring, accounts, recovery, linking, enrolment, sessions
crates/core-wasm   the core for browsers (runs in a Web Worker)
crates/net         async client for the server protocol (TLS with hybrid PQ key exchange)
crates/server      volery-server: routing, storage (SQLite), never sees plaintext
crates/daemon      voleryd: agents over ACP, policy, approvals, orchestrator (fleet MCP), mock agent
ui/                React web app (future Tauri frontend)
deploy/            install.sh, install.ps1 (Windows), Dockerfile, Caddyfile, docker-compose.yml
docs/              self-hosting, security, agents, decisions (ADRs)
```

## Tests

```bash
cargo test --workspace      # KATs, tamper tests, server protocol test, whole-system test with real daemons
scripts/wasm-kat.sh         # the same crypto vectors inside WebAssembly
scripts/test-install.sh     # the device installer's upgrade paths
npm --prefix ui run typecheck
```

## Contributing and security

Bug reports and ideas: [GitHub issues](https://github.com/harry-betts/Volery/issues). Please report security problems privately, as described in [SECURITY.md](SECURITY.md).

## Licence

[GNU AGPL-3.0-or-later](LICENSE). You can use, change and share Volery, including running your own version as a service, as long as you publish the source of your changes under the same licence.

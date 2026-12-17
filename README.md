# Volery

[![CI](https://github.com/harry-betts/Volery/actions/workflows/ci.yml/badge.svg)](https://github.com/harry-betts/Volery/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/harry-betts/Volery?include_prereleases&sort=semver)](https://github.com/harry-betts/Volery/releases)

Look after all your machines with the AI agents already on them. Ask once about one machine or all of them, see what the agents changed, and approve what's risky. Self-hosted and end-to-end encrypted with post-quantum keys.

- Ask about one machine or all of them: "check disk space everywhere", "update every machine and tell me what changed".
- See each machine's health, and what agents ran and changed on it.
- Approve or deny commands and file changes. Each machine has its own rules, from careful to trusting, and chats can be read-only.
- Scheduled checks watch your machines and tell you only when something's wrong.
- Works with Claude Code, Codex, Gemini CLI, OpenCode and [other agents](docs/agents.md), using each machine's own logins. Coding workflows (workspaces, diff review, PRs) are there too.
- No open ports or SSH. Each machine runs `voleryd`, which connects out to your server.
- The server can't read your chats. See [security](docs/security.md).

## Get started

You need a Linux machine with Docker, a domain name pointing at it, and ports 80 and 443 open. For Tailscale or running without Docker, see [Self-hosting](docs/self-hosting.md).

1. Run the server:

   ```bash
   git clone https://github.com/harry-betts/Volery && cd Volery
   VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
   ```

2. Open `https://volery.example.com` straight away and choose **Create an account**. Only the first account may sign up. Save the recovery key.

3. Open **Devices**, choose **Add device**, and run the command it shows on the machine you want to add.

   Linux or macOS:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>
   ```

   Windows (PowerShell):

   ```powershell
   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://volery.example.com -Code <join-code>
   ```

4. Check that the safety code in the terminal matches the one in your browser, then choose **Codes match, add device**.

## Apps

The website works in any browser. There are also apps for Linux, macOS and Windows on the [releases page](https://github.com/harry-betts/Volery/releases/latest), and an iPhone and iPad app you build or sideload. See [Install the apps](docs/apps.md).

## Documentation

- [Getting started](docs/getting-started.md)
- [Install the apps](docs/apps.md)
- [Using Volery](docs/using-volery.md)
- [Devices](docs/devices.md)
- [Agents](docs/agents.md)
- [Self-hosting](docs/self-hosting.md)
- [Security](docs/security.md)

## For developers

Run it locally:

```bash
cargo run -p volery-server                              # http://127.0.0.1:7878
npm --prefix ui install && npm --prefix ui run wasm
npm --prefix ui run dev                                 # http://localhost:5173 (proxies to the server)
```

Create an account in the browser, run `cargo build -p voleryd`, then use **Devices → Add device** and run the `voleryd join …` command it shows. Add `VOLERY_MOCK_AGENT=1` for a free scripted agent.

Run the tests:

```bash
cargo test --workspace --exclude volery-core-wasm   # crypto test vectors, tamper tests, server protocol, whole-system test with real daemons
scripts/wasm-kat.sh         # the same crypto vectors inside WebAssembly
scripts/test-install.sh     # the device installer's upgrade paths
npm --prefix ui run typecheck
```

| Path | What it is |
| --- | --- |
| `crates/crypto` | X-Wing, Ed25519 + ML-DSA-65, XChaCha20-Poly1305, HKDF |
| `crates/protocol` | Envelopes, the signed roster, wire frames, payload types (exported to TypeScript) |
| `crates/core` | Keyring, accounts, recovery, linking, enrolment, sessions |
| `crates/core-wasm` | The core for browsers (runs in a Web Worker) |
| `crates/net` | Async client for the server protocol |
| `crates/server` | `volery-server`: routing and SQLite storage |
| `crates/daemon` | `voleryd`: agents over ACP, policy, approvals, the orchestrator, the mock agent |
| `ui/` | The React web app |
| `desktop/` | The desktop app: the same UI in a native window (Tauri) |
| `ios/` | The iPhone and iPad app: the same UI, laid out for a phone (Tauri) |
| `deploy/` | Installers, Dockerfiles, Caddyfile, `docker-compose.yml` |
| `docs/` | User guides, and design decisions in `docs/decisions/` |

The design and roadmap are in [DESIGN.md](DESIGN.md).

## Contributing and security

Report bugs in [GitHub issues](https://github.com/harry-betts/Volery/issues). Report security problems privately, as described in [SECURITY.md](SECURITY.md).

## Licence

[GNU AGPL-3.0-or-later](LICENSE). If you share a changed version, or run one as a service for other people, you must publish your changes under the same licence.

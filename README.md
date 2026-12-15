# Volery

A self-hostable, end-to-end encrypted, post-quantum control plane for the AI agents on all your devices. Chat with the agent on any machine from your browser, approve what it wants to do, or give one task to several machines and let an orchestrator coordinate them.

> A volery is a flock of birds: many acting as one.

- **Any agent**: Claude Code, Codex, Gemini CLI, GitHub Copilot, Cursor, Grok Build, Qwen Code, Auggie, Kimi, OpenCode, Goose, Kiro, Factory Droid, Mistral Vibe, Cline, Junie, Kilo Code and more, found automatically, via the Agent Client Protocol ([docs/agents.md](docs/agents.md)).
- **No SSH, no open ports**: each device runs `voleryd`, which dials out to your server.
- **The server can't read anything**: X-Wing (X25519 + ML-KEM-768) key exchange, Ed25519 + ML-DSA-65 signatures, XChaCha20-Poly1305. See [docs/security.md](docs/security.md).
- **You stay in charge**: risky actions need your approval in the browser; per-device policy decides the rest.

**Status:** design v0.4 ([DESIGN.md](DESIGN.md)) with roadmap phases R1–R3 built: durable encrypted history, restart-safe sessions, per-browser admin keys, push, the Inbox, a built-in orchestrator, coding workspaces with review, terminals and git, choosing model/effort/mode per chat, and signing agents in to their providers from the web. Hosted-business and app work (R4/R5) is partly done; see the roadmap (§15).

## Quick start (development)

```bash
cargo run -p volery-server                              # http://127.0.0.1:7878
npm --prefix ui install && npm --prefix ui run wasm
npm --prefix ui run dev                                 # http://localhost:5173 (proxies to the server)
```

Create an account in the browser, then Devices → Add device and run the `voleryd join …` command it shows (`cargo build -p voleryd` first; add `VOLERY_MOCK_AGENT=1` to try it with a free scripted agent).

For a real deployment see [docs/self-hosting.md](docs/self-hosting.md).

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
deploy/            install.sh, Dockerfile, Caddyfile, docker-compose.yml
docs/              self-hosting, security, agents, decisions (ADRs)
```

## Tests

```bash
cargo test --workspace      # KATs, tamper tests, server protocol test, whole-system test with real daemons
scripts/wasm-kat.sh         # the same crypto vectors inside WebAssembly
scripts/test-install.sh     # the device installer's upgrade paths
npm --prefix ui run typecheck
```

## Licence

Server: AGPL-3.0-or-later. Everything else: MIT OR Apache-2.0.

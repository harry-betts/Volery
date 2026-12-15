# Self-hosting Volery

You run one small server. Every device runs `voleryd`, which dials out to it, so devices need no open ports. The server only ever stores ciphertext and signed public keys.

## 1. Build

```bash
scripts/build-release.sh
```

That produces `dist/` with the server binary, the web app, `install.sh` and a `voleryd` binary for the build machine's platform. For other device platforms, set `TARGETS` (for example `TARGETS="aarch64-unknown-linux-gnu"` for Raspberry Pi) and install the matching Rust targets and linkers.

Requirements: Rust ≥ 1.90 with `wasm32-unknown-unknown`, `wasm-bindgen-cli` 0.2.130 (must match the crate), Node ≥ 22, cmake and a C compiler (for the TLS library).

Alternatively, build the Docker image: `docker build -f deploy/Dockerfile -t volery .` (x86_64 devices only, as written).

## 2. Run

```bash
VOLERY_UI_DIR=dist/ui VOLERY_DOWNLOADS_DIR=dist/downloads VOLERY_DB=/var/lib/volery/volery.db dist/volery-server
```

| Variable | Default | Meaning |
|---|---|---|
| `VOLERY_LISTEN` | `127.0.0.1:7878` | Listen address. Keep it on localhost behind a TLS proxy. |
| `VOLERY_DB` | `volery.db` | SQLite database (back it up; it's all ciphertext). |
| `VOLERY_UI_DIR` | — | Built web app to serve. |
| `VOLERY_DOWNLOADS_DIR` | — | Serves `install.sh` and `voleryd-<os>-<arch>` at `/download/`. |
| `VOLERY_SIGNUP` | `first` | `first`: only the first account can sign up. `open`: anyone. `token:<secret>`: needs the code. |
| `VOLERY_NAME` | `Volery` | Name shown on the sign-in screen. |
| `VOLERY_QUOTA_MB` | `0` | Stored megabytes per account; `0` means unlimited. Live streaming doesn't count. |
| `VOLERY_RELEASE_PUBKEY` | — | Your release signing public key (from `volery-release keygen`). New devices pin it; `voleryd update` then only installs binaries you signed. |
| `VOLERY_METRICS_TOKEN` | — | Turns on Prometheus metrics at `/metrics` for `Authorization: Bearer <token>` (at least 16 characters). |
| `VOLERY_PUSH_CONTACT` | `mailto:push@volery.invalid` | How push services can reach you (VAPID `sub`). Set a real `mailto:` for Safari/iOS. |
| `RUST_LOG` | `info` | Log level. Logs contain ids, never message content. |

## 3. TLS

Browsers need HTTPS for the web app's crypto and service features, and devices verify the server's certificate. Use `deploy/Caddyfile` (automatic certificates) or any reverse proxy that forwards WebSocket upgrades on `/v1/ws`. The Caddyfile also sets a strict Content-Security-Policy.

A private network works too: run the server on a Tailscale/Headscale address and use `http://` there. Devices then connect with plain `ws://`; everything inside is still end-to-end encrypted, but you lose transport-level protection of metadata.

`docker compose -f deploy/docker-compose.yml up -d` runs the server plus Caddy.

## 4. First use

1. Open the site, create your account, save the recovery key.
2. Fleet → Add device. Run the command it shows on the machine. Compare the safety code in the terminal with the browser and approve.
3. Pick an always-on device and make it the orchestrator host (device settings) to use multi-device tasks.

## Agents on devices

`voleryd` finds agents on the device's `PATH` (Claude Code via its ACP adapter, Codex, Hermes, OpenCode, Goose, Gemini CLI, OpenClaw). Each agent uses the login already configured on that device. See [agents.md](agents.md) to add others.

## Upgrading

Replace the binaries and restart. Devices: re-run the install command's download part, or replace `~/.local/bin/voleryd` and `systemctl --user restart voleryd`.

## Backups

Back up `VOLERY_DB` with `VOLERY_DB=… volery-server backup /backups/volery-$(date +%F).db`: it makes a consistent copy while the server runs. `/healthz` answers `ok` while the database does (for load balancers and uptime checks). It's useless without your keys: everything sensitive in it is encrypted on your devices.

## A cloud device (always-on agents in a container)

`deploy/Dockerfile.device` packages `voleryd` with git, the GitHub CLI and Node (for the npx-based agent adapters) as a device that's always on: handy as a task host for the orchestrator, or to give agents a clean, disposable machine. This is the image the hosted service runs per customer.

```bash
docker build -f deploy/Dockerfile.device -t volery-device .
docker run -d --init --name volery-device -e VOLERY_JOIN_CODE='v1.…' -v volery-device:/home/volery volery-device
docker logs -f volery-device   # compare the safety code, then approve in the browser
```

The join code is only needed on first start; the device's keys, workspaces and agent logins live in the volume. Sign agents in inside the container once (e.g. `docker exec -it volery-device claude` for Claude Code), or use the built-in orchestrator with your own key.

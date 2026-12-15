# Self-hosting Volery

You run one small server. Every device runs `voleryd`, which dials out to it, so devices need no open ports. The server only ever stores ciphertext and signed public keys.

There are two ways to run the server: **Docker** (server, web app and device downloads in one image, with Caddy for HTTPS) or **from a build** (`scripts/build-release.sh`, run with systemd). Either way, the browser must reach the server over **HTTPS** (see [TLS](#3-tls)).

## 1. Build

### With Docker (simplest)

```bash
# 1. Point your domain's DNS at this machine (ports 80 and 443 open).
# 2. Get the compose file and start the server and Caddy (automatic HTTPS):
git clone https://github.com/harry-betts/Volery && cd Volery
VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
# 3. Open https://volery.example.com and create your account right away.
```

This runs the published image, `ghcr.io/harry-betts/volery` (amd64 and arm64). Pin a version with `VOLERY_VERSION=0.1.0` (the tags are on the [releases page](https://github.com/harry-betts/Volery/releases)), or build the image from your checkout instead with `docker compose -f deploy/docker-compose.yml up -d --build`.

Put `VOLERY_DOMAIN=…` in `deploy/.env` so later `docker compose` commands don't need it. Only the first account may sign up (`VOLERY_SIGNUP=first`), so create yours before sharing the address. To build just the image: `docker build -f deploy/Dockerfile -t volery .`.

The image serves `voleryd` for Linux devices of the server's own CPU architecture. It's a static (musl) build, so it runs on any Linux distribution, old or new, and comes with `SHA256SUMS` for the installer to check. For any other platform (a Mac, a Windows PC, or an arm64 device with an x86_64 server), the installer downloads `voleryd` from the [GitHub release](https://github.com/harry-betts/Volery/releases) of your server's version and checks it against that release's `SHA256SUMS`. See also [Devices on other platforms](#devices-on-other-platforms).

### From a release

Each [release](https://github.com/harry-betts/Volery/releases) has `volery-server` for Linux (static, x86_64 and arm64), the web app (`volery-ui.tar.gz`), `voleryd` for Linux, macOS and Windows, `install.sh`, `install.ps1` (the Windows installer) and `SHA256SUMS`. For the systemd setup below: save `volery-server-linux-<arch>` as `/opt/volery/volery-server` (and `chmod +x` it), unpack the web app into `/opt/volery/ui` (`sudo mkdir -p /opt/volery/ui && sudo tar -xzf volery-ui.tar.gz -C /opt/volery/ui`), and put the `voleryd-*` files, `install.sh`, `install.ps1` and `SHA256SUMS` in `/opt/volery/downloads` so your server hands them to devices. Then continue with [Run](#2-run), skipping its first `cp` line.

### From source

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
scripts/build-release.sh
```

That produces `dist/` with the server binary, the web app, `install.sh`, `install.ps1`, a `voleryd` binary for the build machine's platform and `SHA256SUMS`.

Requirements: Rust ≥ 1.90 with `wasm32-unknown-unknown`, `wasm-bindgen-cli` 0.2.130 (must match the crate), Node ≥ 22, cmake and a C compiler (for the TLS library).

**Linux devices and glibc.** A normal Rust build needs at least the C library (glibc) version of the machine that built it. Built on a rolling distribution (Arch, CachyOS, Fedora), `voleryd` won't start on Debian 12, Ubuntu 22.04 or older (`GLIBC_2.xx not found`). The build script prints which glibc its Linux binaries need. To build ones that run everywhere:

- install [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) (`cargo install cargo-zigbuild`, plus zig): the script then builds `voleryd` against glibc 2.28 (Debian 10, Ubuntu 18.10, RHEL 8 and newer) automatically, or
- use the Docker image's static musl build (copy `/srv/downloads` out of the image: `docker create --name v volery && docker cp v:/srv/downloads ./downloads && docker rm v`).

The installer also checks that the downloaded `voleryd` runs before it replaces anything, and says so if it doesn't.

### Devices on other platforms

Set `TARGETS` when building, for example:

| Devices | `TARGETS` | Needs |
|---|---|---|
| Linux x86_64 and Raspberry Pi / arm64 | `x86_64-unknown-linux-gnu.2.28 aarch64-unknown-linux-gnu.2.28` | cargo-zigbuild |
| Linux, static | `x86_64-unknown-linux-musl` | `rustup target add …` and musl-gcc (`musl-tools`) |
| macOS | `aarch64-apple-darwin x86_64-apple-darwin` | building on a Mac |
| Windows | `x86_64-pc-windows-msvc` | building on Windows (run the script from Git Bash; Rust with the MSVC build tools) |

macOS binaries can only be built on a Mac, and Windows ones on Windows: build there and copy `dist/downloads/voleryd-darwin-*` or `dist/downloads/voleryd-windows-*.exe` into the server's downloads directory, then rebuild `SHA256SUMS` there (`sha256sum voleryd-* install.sh install.ps1 > SHA256SUMS`, or `shasum -a 256` on a Mac). With Docker, mount such a directory over the image's: `-v ./downloads:/srv/downloads:ro` (or a `volumes:` entry in the compose file). A device whose platform the server lacks gets `voleryd` from the GitHub release of the server's version instead; if that release has none either, the installer says so.

## 2. Run

Without Docker, use the systemd unit in `deploy/volery-server.service`. It runs the server as a throwaway user with its database in `/var/lib/volery` (systemd creates the directory), listening on `127.0.0.1:7878` for a TLS proxy in front:

```bash
sudo mkdir -p /opt/volery && sudo cp -r dist/volery-server dist/ui dist/downloads /opt/volery/
sudo cp deploy/volery-server.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now volery-server
journalctl -u volery-server -f
```

Settings go in `/etc/volery/server.env` (one `VAR=value` per line), then `sudo systemctl restart volery-server`. To try it in the foreground instead:

```bash
mkdir -p /tmp/volery && VOLERY_UI_DIR=dist/ui VOLERY_DOWNLOADS_DIR=dist/downloads VOLERY_DB=/tmp/volery/volery.db dist/volery-server
```

| Variable | Default | Meaning |
|---|---|---|
| `VOLERY_LISTEN` | `127.0.0.1:7878` | Listen address. Keep it on localhost behind a TLS proxy. |
| `VOLERY_DB` | `volery.db` | SQLite database (back it up; it's all ciphertext). Its directory must exist. |
| `VOLERY_UI_DIR` | — | Built web app to serve. |
| `VOLERY_DOWNLOADS_DIR` | — | Serves `install.sh`, `install.ps1`, `SHA256SUMS` and `voleryd-<os>-<arch>` (`voleryd-windows-<arch>.exe` for Windows) at `/download/`. |
| `VOLERY_SIGNUP` | `first` | `first`: only the first account can sign up. `open`: anyone. `token:<secret>`: needs the code. |
| `VOLERY_NAME` | `Volery` | Name shown on the sign-in screen. |
| `VOLERY_QUOTA_MB` | `0` | Stored megabytes per account; `0` means unlimited. Live streaming doesn't count. |
| `VOLERY_RELEASE_PUBKEY` | — | Your release signing public key (from `volery-release keygen`). New devices pin it; `voleryd update` then only installs binaries you signed. |
| `VOLERY_METRICS_TOKEN` | — | Turns on Prometheus metrics at `/metrics` for `Authorization: Bearer <token>` (at least 16 characters). |
| `VOLERY_PUSH_CONTACT` | `mailto:push@volery.invalid` | How push services can reach you (VAPID `sub`). Set a real `mailto:` for Safari/iOS. |
| `RUST_LOG` | `info` | Log level. Logs contain ids, never message content. |

## 3. TLS

The web app needs **HTTPS**: browsers only offer the WebCrypto API it uses to protect your keys (and service workers, for notifications) on secure pages. Over plain `http://` to anything but `localhost`, the app can't create or unlock an account.

Devices check the server's certificate against the public certificate authorities built into `voleryd` (Mozilla's list). They don't use the system's trust store, so a private certificate authority (Caddy's `tls internal`, step-ca, a company CA) works in browsers but not for devices: they refuse to join. Use a publicly trusted certificate, as all the options below do.

`volery-server` sends the same security headers as `deploy/Caddyfile`, so they're there with any proxy in front: a strict Content-Security-Policy (scripts only from the server itself), `frame-ancestors 'none'` and `X-Frame-Options: DENY` (no other site can frame the app to trick you into clicking Approve), `nosniff` and `Referrer-Policy: no-referrer`. HSTS is added when the proxy says the request came over HTTPS (`X-Forwarded-Proto: https`). A proxy may set its own values instead; Caddy's replace the server's, so nothing is sent twice.

With a reverse proxy on the same machine, the server takes the client's address from the last `X-Forwarded-For` entry (the one the proxy added; Caddy and nginx set it) for its per-network limit on browser-link offers. A proxy that doesn't set it makes every visitor look like one network, so they share that limit.

- **A public domain**: use `deploy/Caddyfile` (automatic certificates, the security headers; the compose file sets it up). Another reverse proxy works if it forwards WebSocket upgrades on `/v1/ws` and sets `X-Forwarded-For` and `X-Forwarded-Proto`.
- **A private network (Tailscale)**: keep the server on `127.0.0.1:7878` and put Caddy in front with the machine's MagicDNS name. Caddy gets the certificate for a `*.ts.net` name from Tailscale itself (turn on HTTPS certificates in the Tailscale admin console first; if Caddy runs as its own `caddy` user, as the packaged service does, allow it with `TS_PERMIT_CERT_UID=caddy` in `/etc/default/tailscaled` and restart tailscaled):

  ```bash
  sudo VOLERY_DOMAIN=<machine>.<tailnet>.ts.net caddy run --config deploy/Caddyfile
  ```

  Then open `https://<machine>.<tailnet>.ts.net` from any device on your tailnet, and add devices from there (the install command uses that address). The name only resolves on your tailnet; if the machine is also on the internet, keep ports 80 and 443 closed there. A quicker setup, `sudo tailscale serve --bg --https=443 http://127.0.0.1:7878`, also works: the security headers come from `volery-server` itself. Caddy remains the better choice for a setup you keep, since it also compresses responses.
- **Headscale or another private network**: use a name you own and a publicly trusted certificate from Let's Encrypt's DNS challenge. The name can point at a private address; nothing has to be reachable from the internet. With Caddy, build it with your DNS provider's module (for example `xcaddy build --with github.com/caddy-dns/cloudflare`) and add `tls { dns cloudflare {env.CF_API_TOKEN} }` to the site in the Caddyfile.

## 4. First use

1. Open the site, create your account, save the recovery key.
2. Devices → Add device. Pick the machine's system (Linux & macOS, or Windows) and run the command it shows on the machine. Compare the safety code in the terminal with the browser and approve.
3. Pick an always-on device and make it the orchestrator host (device settings) to use multi-device tasks.

The installer sets up a user service (systemd on Linux, launchd on macOS) that starts at boot. Useful options, set before `sh` in the install command: `VOLERY_PREFIX` (where the binary goes, default `~/.local/bin`), `VOLERY_HOME` (where the device keeps its keys, default `~/.config/volery`; the service uses the same directory), `VOLERY_NO_SERVICE=1` (no service; run `voleryd run` yourself).

To keep agents away from your own files, install voleryd for a dedicated user (see [security.md](security.md)):

```bash
sudo useradd --create-home volery-agent
sudo loginctl enable-linger volery-agent
sudo -iu volery-agent sh -c 'curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://YOUR-SERVER sh -s -- <join-code>'
```

If the installer can't reach that user's systemd session (common under `sudo -u` or `su`), it still finishes joining and prints the two commands that start the service.

### Windows devices

On Windows (64-bit Windows 10 or 11; ARM PCs run the x86_64 build through Windows 11's emulation), Add device → **Windows** shows a PowerShell command. Paste it into PowerShell (Windows PowerShell 5.1 or PowerShell 7, not Command Prompt). It looks like this:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://YOUR-SERVER -Code <join-code>
```

It does what `install.sh` does: downloads `voleryd-windows-x86_64.exe` from your server (or, if the server has none, as the Docker image doesn't, from the GitHub release of the server's version), checks it against `SHA256SUMS`, joins (compare the safety code), and starts voleryd. No administrator rights are needed. Your server also serves the script at `https://YOUR-SERVER/download/install.ps1`.

| What | Where |
|---|---|
| The program | `%LOCALAPPDATA%\Programs\Volery\voleryd.exe` (added to your `PATH`; set `VOLERY_PREFIX` to change the folder) |
| Keys and state | `%APPDATA%\Volery` (set `VOLERY_HOME` to change it) |
| Starting at sign-in | a scheduled task named `Volery` (Task Scheduler), which runs `voleryd.exe run --background --home "<state folder>"` when you sign in. `VOLERY_NO_SERVICE=1` skips it. |

Set options as environment variables before the command, for example `$env:VOLERY_HOME = "D:\Volery"; & ([scriptblock]::Create(…)) …`. voleryd runs only while you're signed in to Windows (the task starts it at sign-in); for an always-on device, use Linux or the [cloud device](#a-cloud-device-always-on-agents-in-a-container).

Day to day, in PowerShell: `voleryd status` shows whether it's connected, `voleryd stop` stops it, `voleryd run --background` (or signing out and in) starts it again, and `voleryd run` runs it in the window, with its log, until you press Ctrl-C.

To **remove** Volery from a Windows PC:

```powershell
voleryd stop                                               # stops voleryd
voleryd leave                                              # ends its chats and forgets the device's keys
Unregister-ScheduledTask -TaskName Volery -Confirm:$false  # no more starting at sign-in
Remove-Item -Recurse "$env:LOCALAPPDATA\Programs\Volery", "$env:APPDATA\Volery"
```

Then remove the device in the web app (Device → Remove), and, if you like, its folder from your `PATH` (Settings → System → About → Advanced system settings → Environment Variables).

## Agents on devices

`voleryd` finds the agents installed on the device's `PATH` (Claude Code, Codex, Gemini CLI, GitHub Copilot, OpenCode, Goose and many more; [agents.md](agents.md) has the full list and how to add others). Each agent uses the login already configured on that device, or you sign it in from the web app. `voleryd agents` shows what a device found.

## Upgrading

**Server (Docker)**: `git pull`, then `docker compose -f deploy/docker-compose.yml pull && docker compose -f deploy/docker-compose.yml up -d` (or `up -d --build` if you build the image yourself). **Server (systemd)**: rebuild, copy `dist/` to `/opt/volery/` again, `sudo systemctl restart volery-server`.

**Devices**: run the installer again with `--upgrade` instead of the join code. The device keeps its keys and account, and the installer restarts the service:

```bash
curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://YOUR-SERVER sh -s -- --upgrade
```

Your server serves the same script at `https://YOUR-SERVER/download/install.sh`, if you'd rather not fetch it from GitHub.

On Windows, in PowerShell (it upgrades to the version of the server the device joined; add `-Server https://YOUR-SERVER` to name another):

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Upgrade
```

It stops voleryd, swaps in the new `voleryd.exe` (a copy still in use is renamed `voleryd.exe.old` and removed by the next upgrade) and starts it again.

Pasting the original install command again does the same on a device that's already joined. The installer finds where the first install put `voleryd` and the device's state from the existing service (on Windows, the `Volery` scheduled task), so custom `VOLERY_PREFIX` and `VOLERY_HOME` don't need repeating.

- **With signed releases** (the server sets `VOLERY_RELEASE_PUBKEY`, and the downloads include `SHA256SUMS.sig`): devices pin the release key when they join. On such a device the installer runs `voleryd update`, which installs the new binary only if the pinned key signed it, and it never falls back to an unsigned download. If the server's release isn't signed, the upgrade stops and changes nothing. `voleryd update` on the device does the same; restart the service afterwards (`systemctl --user restart voleryd`, on a Mac `launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist && launchctl load ~/Library/LaunchAgents/dev.volery.voleryd.plist`, on Windows `voleryd stop; voleryd run --background`). It prints the exact command, including how to restart `sessiond` too (see below).
- **Without a pinned key**, the installer downloads the new `voleryd` and checks it only against `SHA256SUMS` from the same server, and says so.

The Docker image's and GitHub releases' checksums aren't signed (the release key stays offline and never touches CI): to use signed upgrades with Docker, sign `SHA256SUMS` with `volery-release` and mount that downloads directory over `/srv/downloads`.

Running agents live in `sessiond`, a helper that outlives `voleryd` restarts so open chats keep going. It keeps running the previous version until it restarts. The installer restarts it too when no chats are open on the device; otherwise it prints the command to restart it once they're done (open chats resume after that, but a reply in progress or an open terminal ends). Rebooting the device also does it.

## Backups

Back up `VOLERY_DB` with `VOLERY_DB=… volery-server backup /backups/volery-$(date +%F).db`: it makes a consistent copy while the server runs (with the systemd unit, as root: `sudo VOLERY_DB=/var/lib/volery/volery.db /opt/volery/volery-server backup …`; with Docker: `docker compose -f deploy/docker-compose.yml exec volery volery-server backup /data/backup.db`, then copy it out of the volume). `/healthz` answers `ok` while the database does (for load balancers and uptime checks). It's useless without your keys: everything sensitive in it is encrypted on your devices.

## A cloud device (always-on agents in a container)

`deploy/Dockerfile.device` packages `voleryd` as a device that's always on: handy as a task host for the orchestrator, or to give agents a clean, disposable machine. It includes git, the GitHub CLI, Node, Python, ripgrep and the mainstream agents (Claude Code, Codex, Gemini CLI, OpenCode) with their ACP adapters. This is the image the hosted service runs per customer.

```bash
docker build -f deploy/Dockerfile.device -t volery-device .
docker run -d --restart unless-stopped --name volery-device -e VOLERY_JOIN_CODE='v1.…' -v volery-device:/home/volery volery-device
docker logs -f volery-device   # compare the safety code, then approve in the browser
```

The join code is only needed on first start; the device's keys, workspaces and agent logins live in the volume. Sign agents in from the web app (device settings), or inside the container (e.g. `docker exec -it volery-device claude`), or use the built-in orchestrator with your own key.

More agents install into the volume, so they survive image upgrades: `docker exec -it volery-device npm install -g <package>` (npm installs go to `~/.npm-global`, which comes first on `PATH`), or an agent's own installer into `~/.local/bin`. Then `docker restart volery-device` so it finds them. To choose the agents baked into the image: `docker build --build-arg AGENT_PACKAGES="@anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp@0.117.1" …` (an empty value installs none).

To upgrade the device, rebuild the image and recreate the container with the same volume (`docker rm -f volery-device`, then the `docker run` above without `VOLERY_JOIN_CODE`).

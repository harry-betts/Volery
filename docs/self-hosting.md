# Running the Volery server

The server relays messages between your browsers and your devices (the machines running `voleryd`). Run it with [Docker](#run-it-with-docker), a [release binary](#from-a-release), or [from source](#from-source). Browsers must reach it over [HTTPS](#https).

## Run it with Docker

You need a Linux machine with Docker, and a domain name pointing at it, with ports 80 and 443 open.

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
```

Open `https://volery.example.com` and **create your account right away**. Only the first account may sign up.

To avoid typing the domain every time, put it in `deploy/.env`:

```bash
echo VOLERY_DOMAIN=volery.example.com > deploy/.env
```

This runs `ghcr.io/harry-betts/volery` (amd64 and arm64) behind Caddy, with the database in a Docker volume. The image serves a static `voleryd` for Linux devices with the server's CPU type. Other devices download theirs from the matching GitHub release, unless you [serve your own](#devices-on-other-platforms).

<details>
<summary>Pin a version, or build the image yourself</summary>

- **Pin a version**: add `VOLERY_VERSION=0.1.0` (any tag from the [releases page](https://github.com/harry-betts/Volery/releases)) to the command or to `deploy/.env`. Without it you get `latest`.
- **Build from your checkout**: `docker compose -f deploy/docker-compose.yml up -d --build`
- **Build just the image**: `docker build -f deploy/Dockerfile -t volery .`

</details>

### Change settings with Docker

Add [settings](#settings) under `environment:` of the `volery` service in `deploy/docker-compose.yml`, then run `docker compose -f deploy/docker-compose.yml up -d` again.

## Run it without Docker

### From a release

Download from the [releases page](https://github.com/harry-betts/Volery/releases): `volery-server-linux-x86_64` or `volery-server-linux-aarch64` (static), `volery-ui.tar.gz`, the `voleryd-*` files, `install.sh`, `install.ps1` and `SHA256SUMS`. Check them with `sha256sum -c --ignore-missing SHA256SUMS`, then:

```bash
sudo mkdir -p /opt/volery/ui /opt/volery/downloads
sudo install -m 755 volery-server-linux-x86_64 /opt/volery/volery-server     # or -aarch64
sudo tar -xzf volery-ui.tar.gz -C /opt/volery/ui
sudo cp voleryd-* install.sh install.ps1 SHA256SUMS /opt/volery/downloads/
```

Then [start it with systemd](#start-it-with-systemd), skipping its first `cp` line.

### From source

You need Rust 1.90 or newer with the `wasm32-unknown-unknown` target, `wasm-bindgen-cli` 0.2.130, Node 22 or newer, cmake and a C compiler.

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
scripts/build-release.sh
```

This produces `dist/` with the server, the web app, the installers, `voleryd` for the machine you built on, and `SHA256SUMS`. If you build on a rolling distribution, read [Linux devices and glibc](#linux-devices-and-glibc).

### Start it with systemd

`deploy/volery-server.service` listens on `127.0.0.1:7878` and keeps its database in `/var/lib/volery`.

```bash
sudo mkdir -p /opt/volery && sudo cp -r dist/volery-server dist/ui dist/downloads /opt/volery/
sudo cp deploy/volery-server.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now volery-server
journalctl -u volery-server -f
```

Put [settings](#settings) in `/etc/volery/server.env`, one `VAR=value` per line, then run `sudo systemctl restart volery-server`. Then set up [HTTPS](#https) in front of it.

<details>
<summary>Try it in the foreground first</summary>

```bash
mkdir -p /tmp/volery && VOLERY_UI_DIR=dist/ui VOLERY_DOWNLOADS_DIR=dist/downloads VOLERY_DB=/tmp/volery/volery.db dist/volery-server
```

Open `http://localhost:7878` on the same machine.

</details>

## HTTPS

Over plain `http://` to anything but `localhost`, you can't create or unlock an account.

**Devices need a publicly trusted certificate.** `voleryd` only trusts the public certificate authorities built into it, not the system's list. A private CA (Caddy's `tls internal`, step-ca, a company CA) works in browsers, but devices refuse to join.

### A public domain

The Docker setup already does this. Without Docker, install Caddy and run:

```bash
sudo VOLERY_DOMAIN=volery.example.com caddy run --config deploy/Caddyfile
```

### Tailscale

Run the server [without Docker](#run-it-without-docker), then:

1. In the Tailscale admin console, turn on HTTPS certificates.
2. If Caddy runs as its own `caddy` user (the packaged service does), add `TS_PERMIT_CERT_UID=caddy` to `/etc/default/tailscaled` and restart tailscaled.
3. Start Caddy with the machine's MagicDNS name:

   ```bash
   sudo VOLERY_DOMAIN=<machine>.<tailnet>.ts.net caddy run --config deploy/Caddyfile
   ```

4. Open `https://<machine>.<tailnet>.ts.net` and create your account. Devices must be on your tailnet too.

If the machine is also on the internet, keep ports 80 and 443 closed there.

Without Caddy, `sudo tailscale serve --bg --https=443 http://127.0.0.1:7878` also works, but doesn't compress responses.

### Headscale or another private network

Use a domain you own, with a certificate from Let's Encrypt's DNS challenge. The name can point at a private address.

With Caddy, build it with your DNS provider's module, for example `xcaddy build --with github.com/caddy-dns/cloudflare`, and add `tls { dns cloudflare {env.CF_API_TOKEN} }` to the site in the Caddyfile.

<details>
<summary>Using another reverse proxy</summary>

It must:

- forward WebSocket upgrades on `/v1/ws`
- set `X-Forwarded-For` and `X-Forwarded-Proto`

The server rate-limits browser-link offers by the last `X-Forwarded-For` entry. Without it, all visitors share one limit.

`volery-server` sends the same security headers as `deploy/Caddyfile` (CSP, `X-Frame-Options: DENY`, `nosniff`, `Referrer-Policy: no-referrer`, and HSTS when `X-Forwarded-Proto` is `https`), so you don't need to add them.

</details>

## Settings

Environment variables read by the server:

| Variable | Default | What it does |
|---|---|---|
| `VOLERY_SIGNUP` | `first` | Who may create an account. `first`: only the first account. `open`: anyone. `token:<secret>`: anyone with the sign-up code `<secret>`. |
| `VOLERY_NAME` | `Volery` | The name shown on the sign-in screen. |
| `VOLERY_LISTEN` | `127.0.0.1:7878` | The address to listen on. Keep it on localhost, behind your HTTPS proxy. |
| `VOLERY_DB` | `volery.db` | The SQLite database. Its folder must exist. |
| `VOLERY_UI_DIR` | none | The built web app to serve. |
| `VOLERY_DOWNLOADS_DIR` | none | The folder served at `/download/`: `install.sh`, `install.ps1`, `SHA256SUMS` and `voleryd-<os>-<arch>` (`voleryd-windows-<arch>.exe` for Windows). |
| `VOLERY_QUOTA_MB` | `0` | Stored megabytes allowed per account. `0` means unlimited. Live streaming doesn't count. |
| `VOLERY_RELEASE_PUBKEY` | none | Your release signing public key. See [Sign your releases](#sign-your-releases). |
| `VOLERY_METRICS_TOKEN` | none | Turns on [metrics](#monitoring). At least 16 characters. |
| `VOLERY_TRUSTED_PROXY` | off | `1`: the reverse proxy is on a private address rather than on this machine (Docker), so believe its `X-Forwarded-For`. The compose file sets it. Don't set it if clients can reach the server directly. |
| `VOLERY_PUSH_CONTACT` | `mailto:push@volery.invalid` | How push services can contact you. Set a real `mailto:` address for notifications on Safari and iOS. |
| `RUST_LOG` | `info` | Log level. Logs contain ids, never message content. |

## Devices on other platforms

If your server has no `voleryd` for a device's system, the installer uses the GitHub release of the server's version. To serve other systems yourself, set `TARGETS` when you run `scripts/build-release.sh`:

| Devices | `TARGETS` | Needs |
|---|---|---|
| Linux x86_64 and Raspberry Pi / arm64 | `x86_64-unknown-linux-gnu.2.28 aarch64-unknown-linux-gnu.2.28` | cargo-zigbuild |
| Linux, static | `x86_64-unknown-linux-musl` | `rustup target add x86_64-unknown-linux-musl` and musl-gcc (`musl-tools`) |
| macOS | `aarch64-apple-darwin x86_64-apple-darwin` | a Mac |
| Windows | `x86_64-pc-windows-msvc` | Windows, with Git Bash and Rust with the MSVC build tools |

For example: `TARGETS="x86_64-unknown-linux-gnu.2.28 aarch64-unknown-linux-gnu.2.28" scripts/build-release.sh`

For macOS or Windows builds, build on that system, then:

1. Copy `dist/downloads/voleryd-darwin-*` or `dist/downloads/voleryd-windows-*.exe` into the server's downloads folder.
2. Rebuild the checksums there: `sha256sum voleryd-* install.sh install.ps1 > SHA256SUMS` (on a Mac, `shasum -a 256`).

With Docker, mount your folder over the image's: `-v ./downloads:/srv/downloads:ro`, or a `volumes:` entry in the compose file. To start from the image's own downloads, run `docker create --name v volery && docker cp v:/srv/downloads ./downloads && docker rm v` (with your image name, such as `ghcr.io/harry-betts/volery`).

### Linux devices and glibc

A normal Rust build needs the build machine's glibc version or newer. A `voleryd` built on Arch, CachyOS or Fedora won't start on Debian 12, Ubuntu 22.04 or older (`GLIBC_2.xx not found`). To fix that, either:

- install [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) (`cargo install cargo-zigbuild`, plus zig). The build script then targets glibc 2.28 (Debian 10, Ubuntu 18.10, RHEL 8 and newer); or
- copy the static build out of the Docker image's `/srv/downloads`, as above.

## Upgrading

### Upgrade the server

With Docker:

```bash
git pull
docker compose -f deploy/docker-compose.yml pull && docker compose -f deploy/docker-compose.yml up -d
```

- If you build the image yourself, use `up -d --build` instead of `pull`.
- If you pinned `VOLERY_VERSION`, change it first.
- If `git pull` complains about your edits to the compose file, run `git stash`, `git pull`, then `git stash pop`.

With systemd, put the new release (or a new `dist/`) in `/opt/volery/` and run `sudo systemctl restart volery-server`.

### Then upgrade your devices

Devices update themselves, including patch releases newer than your server, unless you turned that off. Devices on a `voleryd` from before 0.1.2 need [one update by hand](devices.md#update-by-hand).

### Sign your releases

By default, devices trust the checksums they download. If you sign your releases, devices only install a `voleryd` you signed, even if your server is compromised.

1. Build the signing tool from a checkout:

   ```bash
   cargo build --release -p voleryd --bin volery-release
   ```

2. Make a key, ideally on offline storage. This prints the public key and its short fingerprint:

   ```bash
   target/release/volery-release keygen /media/usb/volery-release.key
   ```

3. Set `VOLERY_RELEASE_PUBKEY` on the server to the public key (`volery-release public <key file>` prints it again). Devices that join from now on remember it. For devices that joined before, open **Device settings → Updates** and choose **Use my signed releases**, after checking that it shows your key's fingerprint (voleryd 0.1.16 or later).

4. Sign every release you put in the downloads folder. `scripts/build-release.sh` does this if `VOLERY_RELEASE_KEY` is set to the key file. Otherwise:

   ```bash
   volery-release sign /media/usb/volery-release.key SHA256SUMS   # writes SHA256SUMS.sig
   volery-release verify <public-key> SHA256SUMS                  # to check
   ```

Devices that remember your key only update from your server, never GitHub, so the downloads folder needs a build for every system they use.

The Docker image and GitHub releases aren't signed. To use signed upgrades with Docker, sign `SHA256SUMS` in your own downloads folder and mount it over `/srv/downloads`, or let `scripts/release-local.sh` do it all (below).

### Release from your own machine

`scripts/release-local.sh` puts a release on your server and Linux devices in a few minutes, without waiting for GitHub to build it. It builds the web app, the server and a static `voleryd` for Linux x86_64 and ARM on this machine, signs them with your release key, copies them to the server's host over SSH, builds an image there from them (nothing is compiled there), and restarts the server on it.

```bash
scripts/release-local.sh --bump
```

- The key is read from `~/.config/volery-release/release.key`, or from `VOLERY_RELEASE_KEY` if you set it.

- `--bump` raises the patch version first (commit that afterwards); without it the version in `Cargo.toml` is released. `--build` only builds and signs into `dist-local/`.
- `VOLERY_DEPLOY_HOST` is the SSH host running the server with Docker Compose (default `pi`). The script finds the running Volery container and its compose files itself, and adds `volery-local.override.yml` next to them, which pins the new image and sets `VOLERY_RELEASE_PUBKEY`. Running your usual `docker compose up -d` without that file goes back to the published image.
- `VOLERY_DEVICE_ARCHES` picks the Linux CPU types (default `x86_64 aarch64`).
- It needs `cargo-zigbuild` with zig, and the `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` Rust targets.

The first time, have each device trust your key (step 3 above). From then on devices only install releases you signed, so release with this script; macOS and Windows devices would need their builds added to the downloads folder by hand. The desktop and iPhone apps still update from GitHub.

## Backups

Back up the database (`VOLERY_DB`). It holds your account, your devices' public keys and your encrypted history. You can copy it while the server runs:

```bash
# With systemd (as root):
sudo VOLERY_DB=/var/lib/volery/volery.db /opt/volery/volery-server backup /backups/volery-$(date +%F).db

# With Docker, then copy it out of the container:
docker compose -f deploy/docker-compose.yml exec volery volery-server backup /data/backup.db
docker compose -f deploy/docker-compose.yml cp volery:/data/backup.db ./volery-$(date +%F).db
```

The backup file must not exist yet. With Docker, delete the old one first (`docker compose -f deploy/docker-compose.yml exec volery rm /data/backup.db`) or use a new name.

Also keep:

- your settings: `deploy/.env` and your edits to `deploy/docker-compose.yml`, or `/etc/volery/server.env`
- your release signing key, if you made one, offline
- your **recovery key**, which isn't on the server

To restore:

1. Stop the server.
2. Replace the database file with the backup, and delete any `volery.db-wal` and `volery.db-shm` files next to it.
3. Start the server.

A restore takes the server back in time. Anything that changed after the backup is undone there, but browsers and devices remember the newest device list they've seen and refuse an older one. If you added or removed a browser or device since the backup, they'll say the server offered an older list: restore a newer backup if you have one, otherwise sign in again with your recovery key and add the devices again.

## Accounts

See the accounts on your server, or delete one (its devices, browsers and stored history go with it):

```bash
VOLERY_DB=/var/lib/volery/volery.db volery-server accounts
```

```bash
VOLERY_DB=/var/lib/volery/volery.db volery-server delete-account <id>
```

Stop the server before deleting an account, or restart it straight after: a running server keeps that account's connections open until then.

With Docker:

```bash
docker compose -f deploy/docker-compose.yml exec volery volery-server accounts
```

```bash
docker compose -f deploy/docker-compose.yml exec volery volery-server delete-account <id>
```

```bash
docker compose -f deploy/docker-compose.yml restart volery
```

## Monitoring

- **Health check**: `https://volery.example.com/healthz` answers `ok` while the database works.
- **Metrics**: set `VOLERY_METRICS_TOKEN`. Prometheus metrics (accounts, stored sessions, stored bytes, open connections) are then at `/metrics`:

```bash
curl -H "Authorization: Bearer <token>" https://volery.example.com/metrics
```

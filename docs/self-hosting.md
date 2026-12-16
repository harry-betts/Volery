# Running the Volery server

You run one small server. Your browsers and your devices (the machines running `voleryd`) all connect to it, and it passes their messages along. Devices connect out to it, so they need no open ports.

The server only ever stores ciphertext and signed public keys. It can't read your chats, and it can't add a device or browser to your account without you.

This page is about running the server. For the quickest path to a first chat, see [getting-started.md](getting-started.md). For adding and managing machines, see [devices.md](devices.md).

## Choose how to run it

- **Docker** (simplest): one image with the server, the web app and the `voleryd` downloads for devices. Caddy in front gets HTTPS certificates for you.
- **A release binary with systemd**: no Docker. You put a reverse proxy, like Caddy, in front yourself.
- **From source**: build everything yourself.

Whichever you pick, browsers must reach the server over **HTTPS**. See [HTTPS](#https) for the options, including private networks like Tailscale.

## Run it with Docker

You need a Linux machine with Docker, and a domain name whose DNS points at it, with ports 80 and 443 open.

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
```

Then open `https://volery.example.com` and **create your account right away**. Only the first account may sign up, so do it before you share the address.

To avoid typing the domain every time, put it in `deploy/.env`:

```bash
echo VOLERY_DOMAIN=volery.example.com > deploy/.env
```

This runs the published image, `ghcr.io/harry-betts/volery` (amd64 and arm64), behind Caddy. The database lives in a Docker volume.

<details>
<summary>Pin a version, or build the image yourself</summary>

- **Pin a version**: add `VOLERY_VERSION=0.1.0` (any tag from the [releases page](https://github.com/harry-betts/Volery/releases)) to the command or to `deploy/.env`. Without it you get `latest`.
- **Build from your checkout**: `docker compose -f deploy/docker-compose.yml up -d --build`.
- **Build just the image**: `docker build -f deploy/Dockerfile -t volery .`.

</details>

### Change settings with Docker

Add [settings](#settings) under `environment:` of the `volery` service in `deploy/docker-compose.yml`, then run `docker compose -f deploy/docker-compose.yml up -d` again. The file already sets `VOLERY_SIGNUP: first` and has a commented-out line for `VOLERY_RELEASE_PUBKEY`.

### What the image gives devices

The image includes `voleryd` for Linux devices with the same CPU type as the server. It's a static build, so it runs on any Linux distribution, old or new, and comes with `SHA256SUMS` for the installer to check.

For any other device (a Mac, a Windows PC, or an arm64 device when the server is x86_64), the installer downloads `voleryd` from the [GitHub release](https://github.com/harry-betts/Volery/releases) of your server's version, and checks it against that release's `SHA256SUMS`. You don't need to do anything. To serve those builds from your own server instead, see [Devices on other platforms](#devices-on-other-platforms).

## Run it without Docker

### From a release

Each [release](https://github.com/harry-betts/Volery/releases) has:

- `volery-server-linux-x86_64` and `volery-server-linux-aarch64` (static builds),
- the web app, `volery-ui.tar.gz`,
- `voleryd` for Linux, macOS and Windows, `install.sh` and `install.ps1`,
- `SHA256SUMS`, to check the downloads: `sha256sum -c --ignore-missing SHA256SUMS`.

Put them where the systemd unit expects them:

```bash
sudo mkdir -p /opt/volery/ui /opt/volery/downloads
sudo install -m 755 volery-server-linux-x86_64 /opt/volery/volery-server     # or -aarch64
sudo tar -xzf volery-ui.tar.gz -C /opt/volery/ui
sudo cp voleryd-* install.sh install.ps1 SHA256SUMS /opt/volery/downloads/
```

The `downloads` folder is what your server hands to devices when they install. Then [start it with systemd](#start-it-with-systemd), skipping its first `cp` line.

### From source

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
scripts/build-release.sh
```

This produces `dist/` with the server, the web app, `install.sh`, `install.ps1`, `voleryd` for the machine you built on, and `SHA256SUMS`.

You need Rust 1.90 or newer with the `wasm32-unknown-unknown` target, `wasm-bindgen-cli` 0.2.130 (it must match the crate), Node 22 or newer, cmake and a C compiler.

If you build on a rolling distribution, read [Linux devices and glibc](#linux-devices-and-glibc) first. To build `voleryd` for other systems, see [Devices on other platforms](#devices-on-other-platforms).

### Start it with systemd

`deploy/volery-server.service` runs the server as a locked-down, throwaway user, with its database in `/var/lib/volery` (systemd creates it). It listens on `127.0.0.1:7878`, for a reverse proxy in front.

```bash
sudo mkdir -p /opt/volery && sudo cp -r dist/volery-server dist/ui dist/downloads /opt/volery/
sudo cp deploy/volery-server.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now volery-server
journalctl -u volery-server -f
```

Put [settings](#settings) in `/etc/volery/server.env`, one `VAR=value` per line, then run `sudo systemctl restart volery-server`.

Then set up [HTTPS](#https) in front of it.

<details>
<summary>Try it in the foreground first</summary>

```bash
mkdir -p /tmp/volery && VOLERY_UI_DIR=dist/ui VOLERY_DOWNLOADS_DIR=dist/downloads VOLERY_DB=/tmp/volery/volery.db dist/volery-server
```

Then open `http://localhost:7878` on the same machine. Plain `http://` only works for `localhost`.

</details>

## HTTPS

The web app needs **HTTPS**. Browsers only allow the encryption tools it uses to protect your keys (and the notifications it sends) on secure pages. Over plain `http://` to anything but `localhost`, you can't create or unlock an account.

**Devices need a publicly trusted certificate.** `voleryd` checks the server's certificate against the public certificate authorities built into it (Mozilla's list), not the system's own list. So a private certificate authority, such as Caddy's `tls internal`, step-ca or a company CA, works in browsers, but devices refuse to join. All the options below use publicly trusted certificates.

### A public domain

Use `deploy/Caddyfile`. Caddy gets certificates automatically and adds the right security headers. The Docker setup above already does this.

Without Docker, install Caddy and run it with the same file:

```bash
sudo VOLERY_DOMAIN=volery.example.com caddy run --config deploy/Caddyfile
```

### Tailscale

You can keep Volery entirely on your private [Tailscale](https://tailscale.com) network (your *tailnet*). Run the server [without Docker](#run-it-without-docker), so it stays on `127.0.0.1:7878`, and put Caddy in front using the machine's MagicDNS name. Caddy gets the certificate for a `*.ts.net` name from Tailscale itself.

1. In the Tailscale admin console, turn on HTTPS certificates.
2. If Caddy runs as its own `caddy` user (the packaged service does), allow it: add `TS_PERMIT_CERT_UID=caddy` to `/etc/default/tailscaled` and restart tailscaled.
3. Start Caddy:

   ```bash
   sudo VOLERY_DOMAIN=<machine>.<tailnet>.ts.net caddy run --config deploy/Caddyfile
   ```

4. Open `https://<machine>.<tailnet>.ts.net` from any machine on your tailnet, create your account, and add devices from there. The install command uses that address, so devices must be on your tailnet too.

The name only works inside your tailnet. If the machine is also on the internet, keep ports 80 and 443 closed there.

A quicker alternative to Caddy is `sudo tailscale serve --bg --https=443 http://127.0.0.1:7878`. It works too, because the server adds its own security headers. Caddy is the better choice for a setup you keep, since it also compresses responses.

### Headscale or another private network

Use a domain name you own, with a publicly trusted certificate from Let's Encrypt's DNS challenge. The name can point at a private address: nothing has to be reachable from the internet.

With Caddy, build it with your DNS provider's module, for example `xcaddy build --with github.com/caddy-dns/cloudflare`, and add `tls { dns cloudflare {env.CF_API_TOKEN} }` to the site in the Caddyfile.

<details>
<summary>Using another reverse proxy, and the security headers</summary>

Any reverse proxy works if it:

- forwards WebSocket upgrades on `/v1/ws`,
- sets `X-Forwarded-For` and `X-Forwarded-Proto`.

The server reads the client's address from the last `X-Forwarded-For` entry (the one your proxy added; Caddy and nginx set it). It uses this for a per-network limit on browser-link offers. A proxy that doesn't set it makes every visitor look like one network, so they all share that limit.

`volery-server` sends the same security headers as `deploy/Caddyfile`, so they're there whatever proxy you use:

- a strict Content-Security-Policy (scripts only from the server itself),
- `frame-ancestors 'none'` and `X-Frame-Options: DENY`, so no other site can frame the app to trick you into clicking Approve,
- `X-Content-Type-Options: nosniff` and `Referrer-Policy: no-referrer`,
- HSTS, when the proxy says the request came over HTTPS (`X-Forwarded-Proto: https`).

A proxy may set its own values instead. Caddy's replace the server's, so nothing is sent twice.

</details>

## Settings

The server reads these environment variables. With Docker, set them in `deploy/docker-compose.yml`; with systemd, in `/etc/volery/server.env`.

| Variable | Default | What it does |
|---|---|---|
| `VOLERY_SIGNUP` | `first` | Who may create an account. `first`: only the first account. `open`: anyone. `token:<secret>`: anyone with the sign-up code `<secret>`. |
| `VOLERY_NAME` | `Volery` | The name shown on the sign-in screen. |
| `VOLERY_LISTEN` | `127.0.0.1:7878` | The address to listen on. Keep it on localhost, behind your HTTPS proxy. |
| `VOLERY_DB` | `volery.db` | The SQLite database. Its folder must exist. Back it up (see [Backups](#backups)). |
| `VOLERY_UI_DIR` | none | The built web app to serve. |
| `VOLERY_DOWNLOADS_DIR` | none | The folder of device downloads, served at `/download/`: `install.sh`, `install.ps1`, `SHA256SUMS` and `voleryd-<os>-<arch>` (`voleryd-windows-<arch>.exe` for Windows). |
| `VOLERY_QUOTA_MB` | `0` | Stored megabytes allowed per account. `0` means unlimited. Live streaming doesn't count. |
| `VOLERY_RELEASE_PUBKEY` | none | Your release signing public key. Devices that join remember it, and then only install updates you signed. See [Sign your releases](#sign-your-releases). |
| `VOLERY_METRICS_TOKEN` | none | Turns on [metrics](#monitoring). At least 16 characters. |
| `VOLERY_PUSH_CONTACT` | `mailto:push@volery.invalid` | How push notification services can contact you. Set a real `mailto:` address for notifications on Safari and iOS. |
| `RUST_LOG` | `info` | How much the server logs. Logs contain ids, never message content. |

## Devices on other platforms

Your server hands `voleryd` to devices from its downloads folder. When it has no build for a device's system, the installer uses the GitHub release of the server's version instead. If that release has none either, the installer says so.

To serve other systems from your own server, build `voleryd` for them by setting `TARGETS` when you run `scripts/build-release.sh`:

| Devices | `TARGETS` | Needs |
|---|---|---|
| Linux x86_64 and Raspberry Pi / arm64 | `x86_64-unknown-linux-gnu.2.28 aarch64-unknown-linux-gnu.2.28` | cargo-zigbuild |
| Linux, static | `x86_64-unknown-linux-musl` | `rustup target add x86_64-unknown-linux-musl` and musl-gcc (`musl-tools`) |
| macOS | `aarch64-apple-darwin x86_64-apple-darwin` | building on a Mac |
| Windows | `x86_64-pc-windows-msvc` | building on Windows (run the script from Git Bash; Rust with the MSVC build tools) |

For example: `TARGETS="x86_64-unknown-linux-gnu.2.28 aarch64-unknown-linux-gnu.2.28" scripts/build-release.sh`.

macOS builds can only be made on a Mac, and Windows builds on Windows. Build there, then:

1. Copy `dist/downloads/voleryd-darwin-*` or `dist/downloads/voleryd-windows-*.exe` into the server's downloads folder.
2. Rebuild the checksums there: `sha256sum voleryd-* install.sh install.ps1 > SHA256SUMS` (on a Mac, `shasum -a 256`).

With Docker, mount such a folder over the image's own: `-v ./downloads:/srv/downloads:ro`, or a `volumes:` entry in the compose file. To start from the image's own downloads: `docker create --name v volery && docker cp v:/srv/downloads ./downloads && docker rm v` (with the image name you use, such as `ghcr.io/harry-betts/volery`).

### Linux devices and glibc

A normal Rust build needs at least the C library (glibc) version of the machine that built it. If you build on a rolling distribution (Arch, CachyOS, Fedora), `voleryd` won't start on Debian 12, Ubuntu 22.04 or older: devices see `GLIBC_2.xx not found`. The build script prints which glibc its Linux builds need.

To build a `voleryd` that runs everywhere, either:

- install [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) (`cargo install cargo-zigbuild`, plus zig). The build script then builds `voleryd` against glibc 2.28 (Debian 10, Ubuntu 18.10, RHEL 8 and newer) automatically; or
- use the static build from the Docker image (copy `/srv/downloads` out of it, as above).

The installer checks that the downloaded `voleryd` runs before it replaces anything, and explains if it doesn't.

## Upgrading

### Upgrade the server

**With Docker:**

```bash
git pull
docker compose -f deploy/docker-compose.yml pull && docker compose -f deploy/docker-compose.yml up -d
```

If you build the image yourself, use `up -d --build` instead of `pull`. If you pinned `VOLERY_VERSION`, change it first. If `git pull` complains about your edits to the compose file, run `git stash`, `git pull`, then `git stash pop`.

**With systemd:** put the new release (or a new `dist/` from `scripts/build-release.sh`) in `/opt/volery/` as before, then run `sudo systemctl restart volery-server`.

### Then upgrade your devices

Nothing to do: devices notice the server's new version and update themselves to it, unless you turned that off for a device. Fixes that only affect devices (a new last number, like 0.1.4 for a 0.1.3 server) reach them without updating the server. Devices running a `voleryd` from before 0.1.2 need one update by hand first. See [Update a device](devices.md#update-a-device).

### Sign your releases

By default, devices check updates only against the checksums (`SHA256SUMS`) from your server. If you sign your releases, devices also check that *you* signed them, so even a compromised server can't hand them a different `voleryd`. The signing key is post-quantum, like the rest of Volery, and stays offline.

1. **Build the signing tool**, from a checkout of the source:

   ```bash
   cargo build --release -p voleryd --bin volery-release
   ```

2. **Make a key**, ideally straight onto offline storage such as an encrypted USB stick. It prints the public key:

   ```bash
   target/release/volery-release keygen /media/usb/volery-release.key
   ```

3. **Give the server the public key**: set `VOLERY_RELEASE_PUBKEY` to it (see [Settings](#settings)). Devices that join from now on remember it. Devices that joined before don't; to protect them too, remove and add them again.

4. **Sign every release** you put in the downloads folder. `scripts/build-release.sh` does it for you if you set `VOLERY_RELEASE_KEY` to the key file. Otherwise, sign the checksums yourself, which writes `SHA256SUMS.sig` next to them:

   ```bash
   volery-release sign /media/usb/volery-release.key SHA256SUMS
   volery-release verify <public-key> SHA256SUMS    # to check
   ```

What changes for devices that remember your key:

- They only install releases signed with it, through `voleryd update`, and never fall back to an unsigned download. If a release isn't signed, the upgrade stops and changes nothing.
- They only fetch updates from your server, not GitHub, so the downloads folder must have a build for every system your devices use.

The Docker image's and GitHub releases' checksums aren't signed: the release key never touches the automated builds. To use signed upgrades with Docker, sign `SHA256SUMS` in a downloads folder yourself and mount it over `/srv/downloads` (see [Devices on other platforms](#devices-on-other-platforms)).

## Backups

The database (`VOLERY_DB`) is the one thing to back up. Everything sensitive in it is encrypted on your devices and browsers, so a copy is useless without your keys. Keep it anyway: it holds your account, your devices' signed public keys and your encrypted history.

Make a consistent copy while the server runs:

```bash
# With systemd (as root):
sudo VOLERY_DB=/var/lib/volery/volery.db /opt/volery/volery-server backup /backups/volery-$(date +%F).db

# With Docker, then copy it out of the container:
docker compose -f deploy/docker-compose.yml exec volery volery-server backup /data/backup.db
docker compose -f deploy/docker-compose.yml cp volery:/data/backup.db ./volery-$(date +%F).db
```

The backup file must not exist yet. With Docker, delete the old copy first (`docker compose -f deploy/docker-compose.yml exec volery rm /data/backup.db`) or use a new name each time.

Also worth keeping:

- your settings: `deploy/.env` and your edits to `deploy/docker-compose.yml`, or `/etc/volery/server.env`,
- your release signing key, if you made one, somewhere offline.

Your own **recovery key** isn't on the server at all. Keep it safe yourself: it's what gets you back into your account. Devices keep their own keys; if one is lost, just add the machine again.

To restore, stop the server, replace the database file with the backup (and delete any `volery.db-wal` and `volery.db-shm` files next to it), and start the server again.

## Monitoring

- **Health check**: `https://volery.example.com/healthz` answers `ok` while the database works. Use it for load balancers and uptime checks.
- **Metrics**: set `VOLERY_METRICS_TOKEN` to a secret of at least 16 characters. Prometheus metrics are then served at `/metrics` to requests with `Authorization: Bearer <token>`. They cover the number of accounts, stored sessions, stored bytes and open connections.

```bash
curl -H "Authorization: Bearer <token>" https://volery.example.com/metrics
```

## For developers

How the server, devices and browsers protect your data is in [security.md](security.md). The full design is in [DESIGN.md](../DESIGN.md), and the decisions behind it in [decisions/](decisions/).

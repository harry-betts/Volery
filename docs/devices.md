# Devices

A **device** is a machine whose AI agents you use through Volery: a workstation, a laptop, a build server, a Raspberry Pi. Each device runs `voleryd`, a small background program that:

- connects out to your Volery server, so the machine needs no open ports and no SSH,
- finds the **agents** (AI coding tools like Claude Code, Codex or Gemini CLI) installed on the machine,
- runs them for you, using that machine's own logins, and sends you their replies and approval requests.

Machines you only look *from*, like a phone or a laptop you chat on, don't need `voleryd`. They just need a browser.

New to Volery? Start with [getting-started.md](getting-started.md).

## Add a Linux machine or a Mac

1. In the web app, open **Devices** and choose **Add device**.
2. Leave **Linux & macOS** selected and copy the command. It looks like this:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>
   ```

3. Run it in a terminal on the machine, as the user the agents should run as. You don't need `sudo`.
4. The terminal shows a **safety code**. Check it matches the one in the browser, then choose **Codes match, add device**. You can rename the device there too.

The `<join-code>` works once and expires after 15 minutes. If it runs out, choose **Get a new code**.

Works on Linux (x86_64 and arm64) and macOS (Apple silicon and Intel).

## Add a Windows PC

1. In the web app, open **Devices**, choose **Add device**, then choose **Windows**.
2. Copy the command and paste it into **PowerShell** (Windows PowerShell 5.1 or PowerShell 7, not Command Prompt). It looks like this:

   ```powershell
   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://volery.example.com -Code <join-code>
   ```

3. Compare the safety code in PowerShell with the one in the browser, then approve.

You don't need administrator rights. Volery needs 64-bit Windows 10 or 11, on an Intel/AMD or an ARM PC.

On Windows, `voleryd` runs while you're signed in to Windows: it starts when you sign in. For a device that's always on, use Linux or a [container](#run-a-device-in-a-container).

## What the installer does

On every system, the installer:

1. Downloads `voleryd` from your own server, so it's the same version as the server. If your server has no build for this machine, it downloads the same version from the [GitHub releases](https://github.com/harry-betts/Volery/releases) instead.
2. Checks the download against the release checksums (`SHA256SUMS`), and checks that it runs on this machine before installing anything.
3. Asks to join your account and shows the safety code.
4. Sets `voleryd` up to start on its own:
   - **Linux**: a systemd *user* service. It also turns on "lingering", so `voleryd` keeps running after you log out and starts at boot.
   - **macOS**: a launchd agent that starts when you log in.
   - **Windows**: a scheduled task named `Volery` that starts it when you sign in. It also adds the program's folder to your `PATH`.

The Linux service remembers the `PATH` you had when you installed, so `voleryd` finds the same agents you can run yourself.

Your server also serves the installers itself, at `https://volery.example.com/download/install.sh` and `https://volery.example.com/download/install.ps1`, if you'd rather not fetch them from GitHub.

<details>
<summary>Installer options</summary>

Set these before the command. On Linux and macOS, put them before `sh`, for example `... | VOLERY_SERVER=https://volery.example.com VOLERY_HOME=/srv/volery sh -s -- <join-code>`. On Windows, set them first: `$env:VOLERY_HOME = "D:\Volery"; & ([scriptblock]::Create(...)) ...`.

| Option | What it does |
|---|---|
| `VOLERY_PREFIX` | Where the program goes. Default: `~/.local/bin` (Windows: `%LOCALAPPDATA%\Programs\Volery`). |
| `VOLERY_HOME` | Where the device keeps its keys and state. Default: `~/.config/volery` (Windows: `%APPDATA%\Volery`). The service uses the same folder. |
| `VOLERY_NO_SERVICE=1` | Don't set up the service or scheduled task. You start `voleryd run` yourself. |
| `VOLERY_RELEASES` | Where to download releases from when your server has no build for this machine. Default: GitHub releases. |

</details>

### Already have voleryd installed?

The Add device dialog also shows a `voleryd join <join-code>` command. Use it on a machine where `voleryd` is already installed, for example one you built yourself. Add `--name "Build box"` to suggest a device name.

## Where files live

| | Linux | macOS | Windows |
|---|---|---|---|
| The program | `~/.local/bin/voleryd` | `~/.local/bin/voleryd` | `%LOCALAPPDATA%\Programs\Volery\voleryd.exe` |
| Keys and state | `~/.config/volery` | `~/.config/volery` | `%APPDATA%\Volery` |
| Starts it | `~/.config/systemd/user/voleryd.service` | `~/Library/LaunchAgents/dev.volery.voleryd.plist` | Scheduled task `Volery` |
| Log | `journalctl --user -u voleryd` | `~/Library/Logs/voleryd.log` | `%APPDATA%\Volery\voleryd.log` |

The state folder holds the device's private keys (readable only by you), its settings, and the working copies that coding workspaces use (`worktrees`). If you set `XDG_CONFIG_HOME` on Linux, the state folder is `$XDG_CONFIG_HOME/volery` instead.

## Everyday commands

Run these on the device:

| Command | What it does |
|---|---|
| `voleryd status` | Shows the server and account this device belongs to, its safety code, its state folder and the agents it found. |
| `voleryd agents` | Lists the agents found on this machine, with the command used to start each. |
| `voleryd update` | Installs a signed update from your server (see [Update a device](#update-a-device)). `--check` only says whether there is one. |
| `voleryd leave` | Ends this device's chats and removes its Volery keys (see [Remove a device](#remove-a-device)). |
| `voleryd run` | Runs `voleryd` in this window, showing its log, until you press Ctrl-C. Handy for finding problems. |
| `voleryd help` | Shows all commands. |

To stop and start the background service:

- **Linux**: `systemctl --user stop voleryd`, `systemctl --user start voleryd`, `systemctl --user restart voleryd`.
- **macOS**: `launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist` to stop, `launchctl load ~/Library/LaunchAgents/dev.volery.voleryd.plist` to start.
- **Windows** (in PowerShell): `voleryd stop` to stop, `voleryd run --background` to start again without a window. Signing out and back in also starts it.

Stopping `voleryd` doesn't end your open chats. Running agents live in a helper called `sessiond`, which keeps going so chats pick up again when `voleryd` comes back.

## Approving what agents do

When an agent asks before doing something, you get a card in the chat and in your Inbox. **Allow once** answers that one request. **Allow for this chat** stops it asking about exactly the same command or file for the rest of the chat. **Always allow** stops it asking about exactly that command or file in any chat you start on the device; only admins see it, it never applies to chats the orchestrator starts, and you can take it back under **Device settings → Permissions**.

Whether an agent asks at all is up to the agent and its mode: some only ask about commands they consider dangerous (see [agents.md](agents.md)).

## Update a device

Devices update themselves: they download the new `voleryd`, check it and restart into it. Open chats keep running on the old version until none are open, or until you press **Restart them now**.

You choose when, per device, in the web app under **Device settings → Updates**:

- **Automatically** (the default): the version your server runs, and newer fixes for it as they're released. With a server on 0.1.3, a device takes 0.1.4 by itself, but waits for you to update the server before it takes 0.2.0.
- **When I update my server**: exactly the version your server runs.
- **Never**: only when you press **Update now**.

A device never installs a version older than the one it has. If a new version keeps crashing, or can't connect to your server, the device puts the previous one back by itself and doesn't try that version again.

### Update by hand

For a device set to never update, or whose `voleryd` is from before 0.1.2 (once, after that it updates itself), run the installer again with `--upgrade` instead of the join code. The device keeps its keys and its place in your account.

On **Linux or macOS**:

```bash
curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- --upgrade
```

On **Windows**, in PowerShell:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Upgrade
```

The device updates to the version your server runs, so update the server first. The installer finds where the first install put everything, so you don't need to repeat any options. Pasting the original install command again does the same thing on a device that has already joined.

After updating, the installer restarts `voleryd`. If no chats are open, it restarts `sessiond` too. If chats are open, they keep running on the old version, and the installer prints the command to restart `sessiond` once they're done. Restarting it ends any reply in progress and any open terminal; rebooting the machine does it too.

<details>
<summary>How updates are checked</summary>

- **If your server signs its releases** (its admin set this up, see [self-hosting.md](self-hosting.md#sign-your-releases)), the device remembers the signing key when it joins. From then on it only installs updates signed with that key, and never falls back to an unsigned download. If the server's release isn't signed, the update stops and nothing changes.
- **Otherwise**, a device updating itself downloads from Volery's releases on GitHub and checks the checksums published there. Your server only says which version to get. The installer checks the new `voleryd` against the checksums from your server, and tells you so.

On a device that remembers a signing key, you can also update with `voleryd update`. It then tells you how to restart: `systemctl --user restart voleryd` on Linux, `launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist && launchctl load ~/Library/LaunchAgents/dev.volery.voleryd.plist` on macOS, or `voleryd stop; voleryd run --background` on Windows. `voleryd update` only works on such devices.

On Windows, a `voleryd.exe` still in use is renamed to `voleryd.exe.old`, and the next update removes it.

</details>

## Remove a device

1. **On the device**, run `voleryd leave`. It stops `voleryd`, ends the device's chats and deletes its Volery keys.
2. **In the web app**, open the device's settings and choose **Remove device**. It's disconnected straight away and can't reconnect. Its chat history stays readable.
3. **Uninstall** it, below.

If the machine is lost or you can't reach it, just do step 2.

To uninstall on **Linux**:

```bash
systemctl --user disable --now voleryd
rm ~/.config/systemd/user/voleryd.service ~/.local/bin/voleryd
rm -r ~/.config/volery
```

To uninstall on **macOS**:

```bash
launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist
rm ~/Library/LaunchAgents/dev.volery.voleryd.plist ~/.local/bin/voleryd
rm -r ~/.config/volery
```

To uninstall on **Windows**, in PowerShell:

```powershell
Unregister-ScheduledTask -TaskName Volery -Confirm:$false
Remove-Item -Recurse "$env:LOCALAPPDATA\Programs\Volery", "$env:APPDATA\Volery"
```

Then, if you like, remove its folder from your `PATH` (Settings → System → About → Advanced system settings → Environment Variables).

The state folder also holds the working copies used by coding workspaces. Save any work in them before deleting it. If you installed with `VOLERY_PREFIX` or `VOLERY_HOME`, delete those folders instead.

To join a different account with the same machine, run `voleryd leave`, then run the new install command.

## Run agents under a separate user

Agents run as the user that runs `voleryd`, so they can read that user's files, including `voleryd`'s own keys. To keep them away from your files, give them a user of their own (Linux):

```bash
sudo useradd --create-home volery-agent
sudo loginctl enable-linger volery-agent
sudo -iu volery-agent sh -c 'curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>'
```

Install and sign in the agents as that user too. If the installer can't reach that user's systemd session (common under `sudo -u` or `su`), it still finishes joining and prints the commands that start the service. See [security.md](security.md#on-the-machine) for why this matters.

## Pick a device to host tasks

A **task** is one request spread over several devices. An **orchestrator** (an agent that plans the work and hands parts of it to each device) runs on one device and coordinates them. To use tasks, pick a device that's always on, open its settings, and under **Tasks across devices** choose **Let this device host tasks**. More in [using-volery.md](using-volery.md#run-one-task-on-several-devices).

## Run a device in a container

`deploy/Dockerfile.device` packages `voleryd` as an always-on device in a container. It's handy for hosting tasks, or to give agents a clean, disposable machine. It includes git, the GitHub CLI, Node, Python, ripgrep, and Claude Code, Codex, Gemini CLI and OpenCode.

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
docker build -f deploy/Dockerfile.device -t volery-device .
docker run -d --restart unless-stopped --name volery-device -e VOLERY_JOIN_CODE='<join-code>' -v volery-device:/home/volery volery-device
docker logs -f volery-device   # shows the safety code to compare in the browser
```

For `<join-code>`, use the code from the `voleryd join <join-code>` line in the Add device dialog. It's only needed the first time; the device's keys, workspaces and agent logins live in the `volery-device` volume.

<details>
<summary>More about the container device</summary>

- **Signing in agents**: from the web app (device settings), or inside the container, for example `docker exec -it volery-device claude`.
- **More agents**: install them into the volume so they survive image updates: `docker exec -it volery-device npm install -g <package>` (npm installs go to `~/.npm-global`, first on the `PATH`), or with an agent's own installer into `~/.local/bin`. Then `docker restart volery-device` so it finds them.
- **Choosing the built-in agents**: `docker build --build-arg AGENT_PACKAGES="@anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp@0.117.1" ...`. An empty value installs none.
- **Updating**: rebuild the image, then recreate the container with the same volume: `docker rm -f volery-device`, then the `docker run` command above without `VOLERY_JOIN_CODE`.

</details>

## Troubleshooting

### "couldn't reach" the server

The machine can't connect to your server.

- Check the address in the command. Try `curl https://volery.example.com/healthz` on the machine: it should print `ok`.
- If your server is on Tailscale, the machine must be on your tailnet too.
- If your server uses a certificate from a private certificate authority, devices refuse to connect even though browsers work. Devices only trust public certificate authorities. See [HTTPS](self-hosting.md#https).

### "needs a newer C library (glibc)"

The `voleryd` your server offers was built on a newer Linux than this machine has. The server's admin needs a portable build: the Docker image and the GitHub releases already have one. See [Linux devices and glibc](self-hosting.md#linux-devices-and-glibc).

### "has no voleryd for" this system

Neither your server nor the matching GitHub release has `voleryd` for this machine. The server's admin can add one: see [Devices on other platforms](self-hosting.md#devices-on-other-platforms).

### The safety codes don't match

Don't approve. Something other than your machine used the join code. Close the dialog, choose **Add device** again for a new code, and run the new command.

### "this join code was already used" or "has expired"

Each code works once, for 15 minutes. Get a new one from **Add device**. If nobody approves the device within an hour, `voleryd` stops waiting; get a new code and run the new command.

### "already belongs to an account"

This machine has already joined. To update it, see [Update a device](#update-a-device). To move it to another account, run `voleryd leave` first.

### An agent doesn't show up

1. Run `voleryd agents` on the device to see what it found.
2. If your agent is missing, install it (see [agents.md](agents.md)) and make sure it runs in a terminal as the same user.
3. In the web app, open the device's settings and choose **Check again** under Agents.

The service looks in the `PATH` it saved when you installed, plus common places like `~/.local/bin`, `~/.npm-global/bin`, nvm, Homebrew and `/usr/local/bin`. If your agent lives somewhere else, add it with its full path in `agents.json` (see [agents.md](agents.md#add-or-change-an-agent)).

### `voleryd: command not found`

On Linux and macOS, the program is in `~/.local/bin`. Run it as `~/.local/bin/voleryd`, or add that folder to your `PATH`. On Windows, open a new PowerShell window after installing.

### Something else

Run `voleryd run` in a terminal to see its log as it happens (stop the service first), or read the log listed in [Where files live](#where-files-live). For more detail, run it as `RUST_LOG=debug voleryd run`.

## For developers

How devices join and how their keys are checked is described in [DESIGN.md](../DESIGN.md) and [security.md](security.md).

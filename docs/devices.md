# Devices

A **device** is a machine whose AI agents you use through Volery. It runs `voleryd`, a background program that connects out to your server, so it needs no open ports or SSH.

## Add a Linux machine or a Mac

Works on Linux (x86_64 and arm64) and macOS (Apple silicon and Intel).

1. In the web app, open **Devices** and choose **Add device**.
2. Leave **Linux & macOS** selected and copy the command:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>
   ```

3. Run it on the machine, as the user the agents should run as. You don't need `sudo`.
4. Check that the **safety code** in the terminal matches the one in the browser, then choose **Codes match, add device**.

The `<join-code>` works once and expires after 15 minutes. If it runs out, choose **Get a new code**.

## Add a Windows PC

You need 64-bit Windows 10 or 11 (Intel/AMD or ARM). Administrator rights aren't needed.

1. In the web app, open **Devices**, choose **Add device**, then **Windows**.
2. Paste the command into **PowerShell** (5.1 or 7):

   ```powershell
   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://volery.example.com -Code <join-code>
   ```

3. Compare the safety codes, then approve.

On Windows, `voleryd` only runs while you're signed in. For an always-on device, use Linux or a [container](#run-a-device-in-a-container).

## What the installer does

1. Downloads `voleryd` from your server, or the same version from the [GitHub releases](https://github.com/harry-betts/Volery/releases) if your server has no build for this machine.
2. Checks it against `SHA256SUMS` and checks that it runs.
3. Asks to join your account and shows the safety code.
4. Sets `voleryd` to start on its own:
   - **Linux**: a systemd user service, with lingering on so it runs after you log out and starts at boot. It saves your current `PATH` to find your agents.
   - **macOS**: a launchd agent that starts when you log in.
   - **Windows**: a scheduled task named `Volery` that starts when you sign in. It also adds the program's folder to your `PATH`.

Your server also serves the installers, at `https://volery.example.com/download/install.sh` and `https://volery.example.com/download/install.ps1`.

<details>
<summary>Installer options</summary>

On Linux and macOS, put these before `sh`: `... | VOLERY_SERVER=https://volery.example.com VOLERY_HOME=/srv/volery sh -s -- <join-code>`. On Windows, set them first: `$env:VOLERY_HOME = "D:\Volery"; & ([scriptblock]::Create(...)) ...`.

| Option | What it does |
|---|---|
| `VOLERY_PREFIX` | Where the program goes. Default: `~/.local/bin` (Windows: `%LOCALAPPDATA%\Programs\Volery`). |
| `VOLERY_HOME` | Where keys and state go. Default: `~/.config/volery` (Windows: `%APPDATA%\Volery`). |
| `VOLERY_NO_SERVICE=1` | Don't set up the service or scheduled task. You run `voleryd run` yourself. |
| `VOLERY_RELEASES` | Where to download from when your server has no build for this machine. Default: GitHub releases. |

</details>

### Already have voleryd installed?

Run the `voleryd join <join-code>` command from the Add device dialog. Add `--name "Build box"` to suggest a device name.

## Where files live

| | Linux | macOS | Windows |
|---|---|---|---|
| The program | `~/.local/bin/voleryd` | `~/.local/bin/voleryd` | `%LOCALAPPDATA%\Programs\Volery\voleryd.exe` |
| Keys and state | `~/.config/volery` | `~/.config/volery` | `%APPDATA%\Volery` |
| Starts it | `~/.config/systemd/user/voleryd.service` | `~/Library/LaunchAgents/dev.volery.voleryd.plist` | Scheduled task `Volery` |
| Log | `journalctl --user -u voleryd` | `~/Library/Logs/voleryd.log` | `%APPDATA%\Volery\voleryd.log` |

The state folder holds the device's private keys, its settings and the working copies used by coding workspaces (`worktrees`). On Linux it's `$XDG_CONFIG_HOME/volery` if `XDG_CONFIG_HOME` is set.

## Everyday commands

| Command | What it does |
|---|---|
| `voleryd status` | Shows the server, account, safety code, state folder and agents found. |
| `voleryd agents` | Lists the agents found, with the command used to start each. |
| `voleryd update` | Installs a signed update from your server. `--check` only says whether there is one. |
| `voleryd leave` | Ends this device's chats and removes its Volery keys (see [Remove a device](#remove-a-device)). |
| `voleryd run` | Runs `voleryd` in this window with its log, until you press Ctrl-C. |
| `voleryd help` | Shows all commands. |

To stop and start the background service:

- **Linux**: `systemctl --user stop voleryd`, `systemctl --user start voleryd`, `systemctl --user restart voleryd`
- **macOS**: `launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist` to stop, `launchctl load ~/Library/LaunchAgents/dev.volery.voleryd.plist` to start
- **Windows** (PowerShell): `voleryd stop` to stop, `voleryd run --background` to start

Stopping `voleryd` doesn't end open chats. Agents run under a helper called `sessiond`, which keeps going.

## Approving what agents do

When an agent asks before doing something, a card appears in the chat and your Inbox:

- **Allow once**: this request only.
- **Allow for this chat**: the same command or file for the rest of the chat.
- **Always allow** (admins): the same command or file in any chat you start on the device. It never applies to chats the orchestrator starts. Undo it under **Device settings → Permissions**.

Whether an agent asks at all depends on the agent and its [mode](agents.md#choose-the-model-effort-and-mode).

## Update a device

Devices update themselves. Open chats keep running on the old version until none are open, or until you press **Restart them now**.

Choose when under **Device settings → Updates**:

- **Automatically** (the default): your server's version, plus newer patch releases for it. A device with a 0.1.3 server takes 0.1.4 by itself and waits for the server before taking 0.2.0.
- **When I update my server**: exactly the version your server runs.
- **Never**: only when you press **Update now**.

A device never installs an older version. If a new version keeps crashing or can't connect, the device rolls back and doesn't try that version again.

### Update by hand

Needed for devices set to **Never**, and once for a `voleryd` from before 0.1.2. Update the server first, then run the installer with `--upgrade`. The device keeps its keys and settings, and you don't need to repeat install options.

Linux or macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- --upgrade
```

Windows (PowerShell):

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Upgrade
```

If chats are open, they stay on the old version and the installer prints the command to restart `sessiond` once they're done. Restarting `sessiond` (or rebooting) ends any reply in progress and any open terminal.

<details>
<summary>How updates are checked</summary>

- If your server [signs its releases](self-hosting.md#sign-your-releases), the device remembers the signing key when it joins and only installs updates signed with it. An unsigned release is refused.
- Otherwise, a device updating itself downloads from Volery's GitHub releases and checks the checksums published there. The installer checks against the checksums from your server.

`voleryd update` only works on devices that remember a signing key. After it, restart with `systemctl --user restart voleryd` on Linux, `launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist && launchctl load ~/Library/LaunchAgents/dev.volery.voleryd.plist` on macOS, or `voleryd stop; voleryd run --background` on Windows.

</details>

## Remove a device

If the machine is lost or unreachable, just do step 2.

1. **On the device**, run `voleryd leave`. It stops `voleryd`, ends the device's chats and deletes its Volery keys.
2. **In the web app**, open the device's settings and choose **Remove device**. Its chat history stays readable.
3. **Uninstall** it. **This deletes the state folder, including any unpushed work in coding workspaces (`worktrees`).** Save that first. If you installed with `VOLERY_PREFIX` or `VOLERY_HOME`, delete those folders instead.

   Linux:

   ```bash
   systemctl --user disable --now voleryd
   rm ~/.config/systemd/user/voleryd.service ~/.local/bin/voleryd
   rm -r ~/.config/volery
   ```

   macOS:

   ```bash
   launchctl unload ~/Library/LaunchAgents/dev.volery.voleryd.plist
   rm ~/Library/LaunchAgents/dev.volery.voleryd.plist ~/.local/bin/voleryd
   rm -r ~/.config/volery
   ```

   Windows (PowerShell):

   ```powershell
   Unregister-ScheduledTask -TaskName Volery -Confirm:$false
   Remove-Item -Recurse "$env:LOCALAPPDATA\Programs\Volery", "$env:APPDATA\Volery"
   ```

To move a machine to a different account, run `voleryd leave`, then the new install command.

## Run agents under a separate user

Agents run as the user that runs `voleryd`, so they can read that user's files and `voleryd`'s keys ([why this matters](security.md#on-the-machine)). On Linux, you can give them their own user:

```bash
sudo useradd --create-home volery-agent
sudo loginctl enable-linger volery-agent
sudo -iu volery-agent sh -c 'curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>'
```

Install and sign in the agents as that user too. If the installer can't reach that user's systemd session, it prints the commands that start the service.

## Pick a device to host tasks

To run [one task on several devices](using-volery.md#run-one-task-on-several-devices), pick a device that's always on, open its settings, and under **Tasks across devices** choose **Let this device host tasks**.

## Run a device in a container

The image includes git, the GitHub CLI, Node, Python, ripgrep, Claude Code, Codex, Gemini CLI and OpenCode.

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
docker build -f deploy/Dockerfile.device -t volery-device .
docker run -d --restart unless-stopped --name volery-device -e VOLERY_JOIN_CODE='<join-code>' -v volery-device:/home/volery volery-device
docker logs -f volery-device   # shows the safety code to compare in the browser
```

`<join-code>` is the code from the `voleryd join <join-code>` line in the Add device dialog. It's only needed the first time. Keys, workspaces and agent logins live in the `volery-device` volume.

<details>
<summary>More about the container device</summary>

- **Sign in agents** from the web app, or with `docker exec -it volery-device claude`.
- **Add agents** with `docker exec -it volery-device npm install -g <package>` or the agent's installer into `~/.local/bin`, then `docker restart volery-device`.
- **Choose the built-in agents** with `docker build --build-arg AGENT_PACKAGES="@anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp@0.117.1" ...`. An empty value installs none.
- **Update** by rebuilding the image, running `docker rm -f volery-device`, then the `docker run` command above without `VOLERY_JOIN_CODE`.

</details>

## Troubleshooting

### "couldn't reach" the server

- Run `curl https://volery.example.com/healthz` on the machine. It should print `ok`.
- If your server is on Tailscale, the machine must be on your tailnet.
- Devices only trust public certificate authorities, so a private CA fails even if browsers work. See [HTTPS](self-hosting.md#https).

### "needs a newer C library (glibc)"

Your server's `voleryd` was built on a newer Linux than this machine has. The server's admin needs a portable build: see [Linux devices and glibc](self-hosting.md#linux-devices-and-glibc).

### "has no voleryd for" this system

Neither your server nor the matching GitHub release has a build for this machine. See [Devices on other platforms](self-hosting.md#devices-on-other-platforms).

### The safety codes don't match

Don't approve. Something other than your machine used the join code. Close the dialog, choose **Add device** again, and run the new command.

### "this join code was already used" or "has expired"

Get a new code from **Add device**. `voleryd` also stops waiting if nobody approves the device within an hour.

### "already belongs to an account"

To update the machine, see [Update a device](#update-a-device). To move it to another account, run `voleryd leave` first.

### An agent doesn't show up

See [agent troubleshooting](agents.md#troubleshooting). If the agent lives in an unusual folder, add it with its full path in [`agents.json`](agents.md#add-or-change-an-agent).

### `voleryd: command not found`

On Linux and macOS, run `~/.local/bin/voleryd` or add that folder to your `PATH`. On Windows, open a new PowerShell window.

### Something else

Read the log listed in [Where files live](#where-files-live), or stop the service and run `RUST_LOG=debug voleryd run`.

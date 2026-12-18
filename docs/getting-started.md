# Getting started

You will run a server, then add each machine whose agents you want to use (a **device**). Phones and laptops you only chat from just need a browser.

## 1. What you need

- A Linux machine with Docker.
- A domain name pointed at it, for example `volery.example.com`, with ports 80 and 443 open.

To keep the server off the internet, [use Tailscale](self-hosting.md#tailscale), then continue from step 3.

## 2. Start the server

On the Linux machine, with your own domain:

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
```

This starts Volery and [Caddy](https://caddyserver.com), which gets the HTTPS certificate. To avoid typing the domain every time, run `echo VOLERY_DOMAIN=volery.example.com > deploy/.env`.

## 3. Create your account

1. Open `https://volery.example.com` and choose **Create an account**. Do it straight away: only the first person to sign up gets an account.
2. Volery shows your **recovery key**. Save it, for example in a password manager.

> **If you lose every browser you use Volery in, the recovery key is the only way back in.** If you lose it, nobody can get you back in; if it might have leaked, replace it in Settings (you need the old key to do that).

## 4. Add your first device

1. In the web app, open **Devices** and choose **Add device**.
2. Pick the machine's system, copy the command, and run it on that machine. It looks like this:

   Linux or macOS:

   ```bash
   curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>
   ```

   Windows (PowerShell, not Command Prompt):

   ```powershell
   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://volery.example.com -Code <join-code>
   ```

3. Check that the **safety code** in the terminal matches the one in your browser, then choose **Codes match, add device**. If they don't match, don't approve: something else used your code. Close the dialog and start again.

The `<join-code>` works once and expires after 15 minutes. Problems? See [devices.md](devices.md#troubleshooting).

## 5. Sign the agent in

The device finds the agents installed on it. If one isn't signed in, the chat page shows a **Sign in** button. Your login stays on the device.

No agents found? [Install one](agents.md).

## 6. Start a chat

1. Choose your device in the sidebar.
2. Pick an **Agent**, and a **Model** if you want a different one.
3. Optionally set a **Folder** for it to work in. Empty means the home folder.
4. Type your message and send it.

The chat keeps running on the device if you close the browser.

## 7. Approve what the agent wants to do

When the agent wants to run a command or change a file, an approval card appears in the chat and in your **Inbox**:

- **Allow once**: this one time.
- **Allow for this chat**: the same thing again in this chat without asking.
- **Always allow** (admins): the same thing in any chat you start on the device.
- **Deny**: no.

You can change what each device asks about in its device settings.

## Next steps

- [Install the desktop or iOS app](apps.md)
- [Using Volery](using-volery.md)
- [Devices](devices.md)
- [Agents](agents.md)
- [Self-hosting](self-hosting.md)
- [Security](security.md)

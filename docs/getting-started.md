# Getting started

This guide takes you from nothing to your first chat with an AI agent. It takes about ten minutes.

Here is how the pieces fit together:

- **The server** is one small program you run yourself. It passes encrypted messages between your browsers and your machines. It can't read them.
- **The web app** is where you chat with agents, approve what they want to do, and manage everything. It runs in your browser, and your browser holds your keys.
- **A device** is a machine whose agents you want to use: your workstation, a build box, a Raspberry Pi. Each one runs a small background program called `voleryd`. It connects out to your server, so you don't open any ports or set up SSH.
- **An agent** is an AI coding tool already installed on a device, such as Claude Code, Codex or Gemini CLI. It runs on that machine, with that machine's own sign-in.

Machines you only look *from*, like your phone or laptop, just need a browser.

## 1. What you need

- **A Linux machine with Docker** to run the server. A small cloud server or a home server is plenty.
- **A domain name pointed at it**, for example `volery.example.com`, with ports 80 and 443 open. Volery needs HTTPS, and this is the easiest way to get it.

Rather not put anything on the internet? You can run the server privately on your [Tailscale](https://tailscale.com) network instead. See [Use Tailscale](self-hosting.md#tailscale) in the self-hosting guide, then come back to step 3.

## 2. Start the server

On the Linux machine, run:

```bash
git clone https://github.com/harry-betts/Volery && cd Volery
VOLERY_DOMAIN=volery.example.com docker compose -f deploy/docker-compose.yml up -d
```

Use your own domain instead of `volery.example.com`. This starts the Volery server and [Caddy](https://caddyserver.com), which gets an HTTPS certificate for you automatically.

To avoid typing the domain every time, put it in a file: `echo VOLERY_DOMAIN=volery.example.com > deploy/.env`.

## 3. Create your account

Open `https://volery.example.com` and choose **Create an account**. Do this straight away: only the first person to sign up gets an account on your server.

Next, Volery shows your **recovery key**: 14 groups of 4 characters. Copy it or download it as a file, and keep it somewhere safe, like a password manager.

> **Why it matters:** everything is end-to-end encrypted, so if you lose every browser you use Volery in, this key is the only way back in. Nobody, not even you as the server's owner, can reset it.

## 4. Add your first device

In the web app, open **Devices** and choose **Add device**. Volery shows a one-time install command. Pick the machine's system, copy the command, and run it on that machine.

On **Linux or macOS**, in a terminal:

```bash
curl -fsSL https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh | VOLERY_SERVER=https://volery.example.com sh -s -- <join-code>
```

On **Windows**, in PowerShell (not Command Prompt):

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1))) -Server https://volery.example.com -Code <join-code>
```

Copy the command from the web app rather than from here: it already has your server address and a fresh `<join-code>`. The code works once and expires after 15 minutes. No administrator rights are needed.

The installer downloads `voleryd`, asks to join your account, and sets it up to start on its own. Then the terminal shows a **safety code**: a short code that proves the machine asking to join is really the one you're setting up.

The browser shows a code too. **Check that the two match**, then choose **Codes match, add device**. If they don't match, don't approve: something else used your code. Close the dialog and start again.

More detail, and what to do if something goes wrong: [devices.md](devices.md).

## 5. Sign the agent in, if needed

Your device finds the agents installed on it by itself. If an agent is already signed in on that machine (for example, you've used Claude Code there before), there's nothing to do.

If it isn't, the chat page says so and shows a **Sign in** button. Choose it, open the sign-in page it links to, sign in with your provider, and paste back the code if it asks for one. Your login stays on the device.

No agents found? Install one on the device, such as Claude Code, Codex or Gemini CLI. The full list is in [agents.md](agents.md).

## 6. Start a chat

Choose your device in the sidebar. You'll see **Start a chat with** and your device's name.

1. Pick an **Agent**, and a **Model** if you want a different one.
2. Optionally set a **Folder** for it to work in. Empty means the home folder.
3. Type your message and send it.

The agent works on that machine with its own tools, and its replies stream into the chat. You can close the browser: the chat keeps running on the device, and you can pick it up again from any of your browsers.

## 7. Approve what the agent wants to do

When the agent wants to do something risky, like run a command or change a file, it stops and asks you. This shows up as an **approval card** in the chat, with what it wants to do, a risk level, and for file changes the exact edit.

- **Allow once** lets it do this one thing.
- **Allow … for this chat** lets it do the same thing again in this chat without asking.
- **Deny** says no.

Approvals from all your devices also collect in the **Inbox**, so you can answer them from wherever you are. You can change what each device asks about in its device settings.

## Next steps

- [Using Volery](using-volery.md): chats, the Inbox, workspaces, tasks and settings.
- [Devices](devices.md): adding more machines, updating them, and fixing common problems.
- [Agents](agents.md): which agents work, signing them in, and choosing models.
- [Self-hosting](self-hosting.md): other ways to run the server, HTTPS options, upgrades and backups.
- [Security](security.md): what Volery protects, and how.

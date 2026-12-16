# Using Volery

This guide walks through the web app once you've added a machine. If you haven't yet, start with [Getting started](getting-started.md).

In Volery, each machine you add is a **device**. Each browser you use Volery in is a **browser** on your account.

## Find your way around

The sidebar on the left has everything:

- **Search** opens a quick search over your chats, devices and actions. Press Ctrl K (⌘K on a Mac) from anywhere.
- **Inbox** shows what needs you. An amber number counts approvals waiting for you; a blue one counts unread replies.
- **Workspaces** is a board of coding work on your devices.
- **Devices** shows all your machines, with their agents and how busy they are.
- **Tasks** lists jobs that run across several devices.
- Under **Devices**, each machine is listed with a dot: green when it's online, blue and pulsing while an agent works, grey when it's offline. The **+** next to the heading adds a device.
- **Settings** is at the bottom, next to the light/dark theme button.

To get more room, choose **Collapse sidebar** (the panel icon at the top). The sidebar shrinks to a column of icons; **Expand sidebar** brings it back. On a phone, the sidebar opens from the menu button.

When something waits for you, the browser tab's title shows a count, such as `(2) Volery`. If the connection to the server drops, the sidebar says "Can't reach the server. Retrying…" and reconnects on its own.

### The Inbox

The Inbox is the home page. It gathers, from every device:

- **Needs your approval**: requests you can answer right there.
- **Waiting for your reply**: chats where the agent has finished and you haven't read the answer yet.
- **Running**: chats and tasks that are working now.
- **Recently finished**: the past week's chats.

**Mark all read** clears the unread replies.

## Start a chat

1. Choose a device in the sidebar. You see **Start a chat with** and the device's name.
2. Under **Agent**, pick the agent. The settings it offers appear beside it, usually its model and effort, and sometimes a **Mode**. Each shows which choice is the agent's default. Leave them alone to use the defaults; **More options** shows any extra settings.
3. Under **Where it works**, choose a **Folder**. Empty means the home folder. The folder button lets you browse the device's folders.
4. Type your message in the box at the bottom and press Enter.

The first time you pick an agent, the device reads which models it offers. You may see "Loading models…" for a moment. This doesn't send a prompt or use any of your credits.

If the agent isn't signed in on that device, a notice says so, with a **Sign in** button. See [Agents](agents.md) for how signing in works.

If the device is offline, you can still send: the message waits for the device.

<details>
<summary>Work on a separate git branch</summary>

Fill in **Branch (optional)** with a new or existing branch name. The agent then works in a separate copy of the repository (a git worktree) on that branch, so your own folder isn't changed. This makes the chat a [workspace](#work-on-code-in-a-workspace).

</details>

## Send messages

- Press **Enter** to send, **Shift+Enter** for a new line.
- **Attach images** with the image button, or paste them. Up to 4 images per message, each up to 2.5 MB.
- Type **/** to see the slash commands the agent offers. Use the arrow keys and Tab to pick one.
- The settings row under the box lets you change the mode, model and other settings mid-chat. On a phone they're behind **Settings**.

While the agent is working:

- Press **Enter** to queue your message. It's sent when the agent is done.
- Press **Alt+Enter** to stop the agent and send your message straight away.
- The **Stop** button (the square) stops the agent without sending anything.

If a message couldn't be sent, it's marked **Not sent**, with **Retry** and **Discard**. If the agent hits an error, **Try again** puts your last message back in the box.

## Approve what the agent wants to do

When an agent wants to do something its device's rules say to ask about, a card appears in the chat and in your Inbox. It says what the agent wants to do, such as **Run this command?** or **Change this file?**, how risky it looks (low, medium or high), and the exact command or file. For file changes it shows the diff.

You have three choices:

- **Allow once**: just this time.
- **Allow … for this chat**: the wording says what it covers. For example, **Allow this command for this chat** lets that exact command run again in this chat without asking. Anything different still asks.
- **Deny**: the agent is told no.

After you answer, the card says "Sent. Waiting for" the device until the device confirms. If the device is offline, it gets your answer when it's back.

A request nobody answers is denied after a while (30 minutes unless you change it).

### Choose what needs asking

Each device has its own rules. Open the device and choose **Device settings**, then go to **Permissions**:

- **When you start a chat, risky actions…**: **Ask me**, **Allow without asking** or **Deny without asking**.
- **When a task starts one…**: the same for chats an orchestrator opens as part of a task, plus **Ask me about dangerous actions**, which is the default. Everyday commands (`docker ps`, `df -h`, running tests) and edits to ordinary files in your home folder just run. Deleting things, `sudo`, stopping or restarting services, pushing code, piping a download into a shell, and touching keys, dotfiles or system files still ask. Choose **Ask me about everything** to approve each command and edit.
- **Always allow**: kinds of action that never need asking, such as **Read files**, **Search** or **Run commands**.
- **Folders agents may work in**: by default, only the home folder and its subfolders.
- **Max chats at once**, **Deny unanswered requests after (minutes)**, **The orchestrator may start chats here**, and **Allowed agents**.

Choose **Save policy**. It says **Applied on** the device's name once the device has it.

<details>
<summary>Why the server can't change these rules</summary>

The device only accepts permission settings signed by your account, so the server can't loosen them. Someone with access to the device itself can make them stricter with a `policy.local.json` file there; then the page says some settings are kept stricter.

</details>

## Read what the agent did

An agent's work shows as a series of steps between its messages:

- **Tool cards** show each thing the agent did: a command, a file read, an edit, a web fetch. A spinner means it's running, a tick that it finished, a cross that it failed. Click a card to open it. A failed step opens on its own.
- **Command output** looks like a terminal, with colours. A command that failed says "Exited with code" and the number. Long output is folded; choose **Show all … lines** to see the rest.
- **Diffs** show what changed in each file, with lines added and removed counted at the top.
- **Thinking** is folded away. Click it to read the agent's reasoning.
- **Plan** is a checklist the agent keeps up to date as it works.
- **Subagents** each get one card: what kind of subagent, what it was asked, how many steps it took and what it's doing now. Open it to see **Instructions it was given**, its steps and its **Result**.

Every reply, code block and output has a **Copy** button when you point at it. Older messages load when you choose **Show earlier messages**.

In a chat with a folder (that isn't a workspace), the **Changes** button at the top shows the folder's uncommitted changes.

## Manage your chats

On a device's page, the chats are listed on the left, newest first. **New chat** starts another.

- **Hide chat list** (the panel icon next to **New chat**) gives the chat more room. **Chats** brings the list back. On a narrow screen, the **Chats** button opens the list.
- **End chat** stops the agent. The history stays, and **New chat in this folder** starts again where you were.
- **Delete** removes a chat's history from the server, for all your browsers. Point at a chat in the list and choose the bin icon, or choose **Delete** in an ended chat. A running chat is ended first (**End and delete**). This can't be undone.

Only admin browsers can delete chats. See [Browsers and roles](#link-another-browser).

## Run one task on several devices

A task is one request carried out across several devices. An orchestrator agent splits up the work, starts a chat on each device it needs, and reports back.

1. Open **Tasks** and choose **New task**.
2. The first time, choose which device should host tasks: **Let** … **host tasks**. Pick one that's usually on. You can change this later in its **Device settings**, under **Tasks across devices**.
3. Under **Devices it may use**, tick the devices the task may work on. The orchestrator can't touch any others.
4. Check the **Orchestrator agent**. If you like, switch on **Limit device chats** or **Time limit (minutes)**. Both are off by default; without a time limit a task can run for up to 7 days.
5. Describe the task and press Enter.

The task opens with the orchestrator's chat on the left and its device chats under **Devices** on the right. A device chat that needs your approval opens by itself and shows **Needs approval**. **Open full chat** takes you to that device chat.

- **Stop everything** stops the orchestrator and every device chat in the task.
- **End task** ends them all. What happened so far stays readable.
- **Hide devices** gives the orchestrator's chat more room.
- When a task has ended, **New task with these devices** starts another.

Each device still applies its own permission rules. By default a task only stops to ask you about dangerous steps; the orchestrator's own work (looking at your devices, starting and following their chats) never asks. A device only takes part while **The orchestrator may start chats here** is on in its permissions (it is by default).

<details>
<summary>Help the orchestrator, and use the built-in orchestrator</summary>

In each device's **Device settings**, **Notes for the orchestrator** tells the orchestrator what the device is for and where things are, for example "Home NAS. Media is in /srv/media." The notes are encrypted and shared with your other browsers.

The orchestrator can be any agent on the host device, or Volery's built-in orchestrator, which calls a model provider (Anthropic, OpenAI, OpenRouter, or Ollama on the device) with your own API key. Set it up in the host's **Device settings**, under **Tasks across devices**. See [Agents](agents.md) for details.

</details>

## Work on code in a workspace

A workspace is an agent working on its own git branch, in a separate copy of a repository on one of your devices. Your own copy isn't touched, and several agents can work on the same repository at once.

To start one, either fill in **Branch (optional)** when you [start a chat](#start-a-chat), or open **Workspaces** and choose **New workspace**: pick the **Device**, **Agent**, **Repository** and **Branch (new or existing)**, then say what the agent should do.

The **Workspaces** board sorts your workspaces into **Needs approval**, **Running**, **Ready for review** and **Idle**. It shows workspaces on devices that are online.

In a workspace's chat, the **Workspace** button opens a panel beside the chat with four tabs:

- **Review**: everything that changed since the workspace started. Click a line to comment on it, then **Add comment** (or Ctrl+Enter). When you're done, **Send to agent** sends all your comments to the agent as one message.
- **Terminal**: a shell on the device, in the workspace's folder. See [Use a terminal](#use-a-terminal).
- **Run**: run one command, such as `npm test`, in the workspace's folder and see its output. Each command is stopped after 10 minutes.
- **Git**: under **Commit everything**, write a message and choose **Commit**; then **Push**. Under **Pull request**, give it a title and choose **Open pull request**. Once a pull request is open, its state and checks show here.

Opening a pull request uses the GitHub CLI (`gh`) on the device, which must be signed in there. Push your commits first.

When you're finished, **Archive workspace** deletes the workspace's folder on the device. The branch and its commits are kept. If there are uncommitted changes, you're asked before they're discarded (**Discard changes and archive**).

## Use a terminal

Open a device and choose **Terminal** at the top for a shell on it, in its home folder. No SSH, open ports or keys to set up: it goes over the same connection as your chats, end-to-end encrypted. You can also press Ctrl+K (⌘K on a Mac) and type "terminal".

It runs as the user `voleryd` runs as, so use `sudo` as you normally would. Only admin browsers can open one.

For a shell in a project you're working on, use the **Terminal** tab of its workspace, which starts in that workspace's folder.

The shell keeps running when you close the panel or leave the page; when you come back, you're reattached to it. If it exits, choose **New terminal**.

## Get notifications

Volery can notify you when an agent needs your approval or finishes, even with Volery closed.

1. Open **Settings**.
2. Under **Notifications**, choose **Turn on notifications** and allow them when your browser asks.

This is set per browser. Your devices encrypt each notification for that browser, so neither the server nor your browser's push service can read it. If the card says "This server doesn't offer notifications", the server couldn't enable them; whoever runs it can check [Self-hosting](self-hosting.md).

## Link another browser

Each browser you use Volery in has its own keys. To add one, such as your phone:

1. On the new browser, open your Volery address and choose **Link this browser**. It shows a code.
2. On a browser that's already linked (an admin one), open **Settings**, and under **Browsers** choose **Link a browser**.
3. Paste the code under **Link code** and choose **Continue**.
4. Check that the safety code shown matches the one on the new browser. If it doesn't, cancel: someone else may be trying to join.
5. Give it a name, choose whether it's an **Admin**, and choose **Codes match, link browser**.

### Admins and members

- An **Admin** can add and remove devices and browsers, change who is an admin, change settings and delete history.
- A **Member** can chat, approve agent requests and work in workspaces, but can't change devices, browsers or settings.

Under **Settings → Browsers**, an admin can switch a browser between **Admin** and **Member**, or remove it with the bin icon. Removing a browser locks it out straight away and replaces the account keys, so it can't read anything new.

<details>
<summary>Safety codes</summary>

Every browser and device has a short safety code, a fingerprint of its keys. You compare safety codes when you add a device or link a browser, to be sure you're approving the right one. Each browser's code is listed under **Settings → Browsers**, and your own is under **Encryption**, along with a self-test of the encryption (**Run self-test**).

</details>

To stop using a browser, choose **Sign out and delete keys** at the bottom of **Settings**. On a shared, lost or sold computer, also remove it from another browser.

## Keep your recovery key safe

When you created your account, Volery showed you a recovery key: 14 groups of 4 characters. It gets you back in if you lose every linked browser. On a new browser, open Volery and choose **Use a recovery key**.

Volery doesn't store your recovery key and can't reset it. Keep it offline, for example in a password manager or on paper. Linking a second browser gives you another way back in.

<details>
<summary>"One step left: confirm your recovery key"</summary>

Accounts created with an older version of Volery may see this under **Settings → Recovery key**. Choose **Enter recovery key**, type the key, and choose **Confirm recovery key**. This locks the backup of your account keys to the recovery key, so a browser you remove can't use it to get back in. The key isn't stored or sent.

</details>

## Choose how long history is kept

Under **Settings → History**, **Keep chat history** sets how long chats with no activity are kept on the server: **Keep forever**, **30 days**, **90 days** or **1 year**. Older chats are deleted for every browser. Only admin browsers can change this.

## Keyboard shortcuts

| Keys | What it does |
| --- | --- |
| Ctrl K (⌘K on a Mac) | Search chats, messages, devices and actions, such as **New task across devices** or **New chat on** a device |
| Enter | Send a message (or queue it while the agent works) |
| Shift+Enter | New line |
| Alt+Enter | Stop the agent and send your message now |
| / | Show the agent's slash commands |
| Ctrl+Enter (⌘+Enter) | Add a review comment in a workspace |
| Esc | Close search, a dialog or the slash command list |

Search finds words in the messages of chats this browser has loaded.

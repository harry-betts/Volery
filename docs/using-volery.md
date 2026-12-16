# Using Volery

This covers the web app once you've [added a machine](getting-started.md).

## Find your way around

The sidebar has:

- **Search**: chats, devices and actions. Ctrl K (⌘K on a Mac).
- **Inbox**: what needs you. Amber counts approvals, blue counts unread replies.
- **Workspaces**: coding work on your devices.
- **Devices**: your machines. The dot is green when online, pulsing blue while an agent works, grey when offline. **+** adds a device.
- **Tasks**: jobs that run across several devices.
- **Settings**, at the bottom.

### The Inbox

The home page, with everything from every device:

- **Needs your approval**: requests you can answer there.
- **Waiting for your reply**: finished chats you haven't read.
- **Running**: chats and tasks working now.
- **Recently finished**: the past week's chats.

**Mark all read** clears the unread replies.

## Start a chat

1. Choose a device in the sidebar.
2. Under **Agent**, pick the agent, and change its model, effort or **Mode** if you like. Extra settings are under **More options**.
3. Under **Where it works**, choose a **Folder**. Empty means the home folder.
4. Type your message and press Enter.

If the agent isn't signed in on that device, you'll see a **Sign in** button (see [Agents](agents.md#sign-an-agent-in)). If the device is offline, your message waits for it.

To have the agent work on its own git branch, fill in **Branch (optional)**. That makes the chat a [workspace](#work-on-code-in-a-workspace).

## Send messages

- **Enter** sends, **Shift+Enter** adds a new line.
- Attach images with the image button or paste them: up to 4 per message, 2.5 MB each.
- **/** shows the agent's slash commands. Pick one with the arrow keys and Tab.
- Change the mode, model and other settings in the row under the box. On a phone they're behind **Settings**.

While the agent is working:

- **Enter** queues your message until it's done.
- **Alt+Enter** stops the agent and sends your message now.
- **Stop** (the square) stops the agent without sending anything.

A message that couldn't be sent is marked **Not sent**, with **Retry** and **Discard**. After an agent error, **Try again** puts your last message back in the box.

## Approve what the agent wants to do

When an agent wants to do something its device's rules say to ask about, a card appears in the chat and your Inbox. It shows the command or file (with the diff) and how risky it looks. Choose:

- **Allow once**: just this time.
- **Allow for this chat**: that exact command or file, for the rest of this chat.
- **Always allow** (admins): that exact command or file, in any chat you start on the device. Undo it in **Device settings**.
- **Deny**: the agent is told no.

A request nobody answers is denied after 30 minutes, unless you change that.

### Choose what needs asking

Open the device, choose **Device settings**, then **Permissions**:

- **When you start a chat, risky actions…**: **Ask me**, **Allow without asking** or **Deny without asking**.
- **When a task starts one…**: the same, plus **Ask me about dangerous actions** (the default). Commands like `docker ps`, `df -h`, running tests and edits to ordinary files in your home folder just run. Deleting things, `sudo`, stopping or restarting services, pushing code, piping a download into a shell, and touching keys, dotfiles or system files still ask. **Ask me about everything** asks for each command and edit.
- **Always allow**: kinds of action that never ask, such as **Read files**, **Search** or **Run commands**.
- **Folders agents may work in**: by default, only the home folder and its subfolders.
- **Max chats at once**, **Deny unanswered requests after (minutes)**, **The orchestrator may start chats here** and **Allowed agents**.

Choose **Save policy**.

A `policy.local.json` file on the device can make these rules stricter. The page then says some settings are kept stricter.

## Read what the agent did

- **Tool cards** show each command, file read, edit or fetch. Click one to open it.
- **Diffs** show the changes to each file.
- **Thinking** is folded away. Click it to read it.
- **Plan** is the agent's checklist.
- **Subagents** get one card each, with their instructions, steps and result.

Replies, code blocks and output have a **Copy** button on hover. **Show earlier messages** loads older ones. In a chat with a folder (that isn't a workspace), **Changes** shows the folder's uncommitted changes.

## Manage your chats

A device's chats are listed on the left of its page. **New chat** starts another.

- **End chat** stops the agent and keeps the history. **New chat in this folder** starts again in the same place.
- **Delete** (the bin icon in the list, or in an ended chat) removes the history from the server for all your browsers. **This can't be undone.** A running chat is ended first. Admin browsers only.

## Run one task on several devices

An orchestrator agent splits the task up, starts a chat on each device it needs, and reports back.

1. Open **Tasks** and choose **New task**.
2. The first time, choose a device to host tasks, ideally one that's usually on.
3. Under **Devices it may use**, tick the devices. The orchestrator can't touch any others.
4. Check the **Orchestrator agent**. **Limit device chats** and **Time limit (minutes)** are off by default; without a time limit a task can run for up to 7 days.
5. Describe the task and press Enter.

The orchestrator's chat is on the left and its device chats are under **Devices** on the right. A device chat that needs your approval opens by itself.

- **Stop everything** stops the orchestrator and every device chat in the task.
- **End task** ends them all. The history stays.
- **New task with these devices** starts another once a task has ended.

Each device applies its own [permission rules](#choose-what-needs-asking). A device only takes part while **The orchestrator may start chats here** is on (the default).

To tell the orchestrator what a device is for, fill in **Notes for the orchestrator** in its **Device settings**, for example "Home NAS. Media is in /srv/media." To orchestrate with your own API key, see [the built-in orchestrator](agents.md#the-built-in-orchestrator).

## Work on code in a workspace

A workspace is an agent working on a git branch in its own copy of a repository. Your copy isn't touched, and several agents can work on one repository at once.

Start one by filling in **Branch (optional)** on a new chat, or with **Workspaces → New workspace**. The **Workspaces** board shows the workspaces on your online devices.

In a workspace's chat, the **Workspace** button opens four tabs:

- **Review**: everything that changed. Click a line to comment, then **Add comment** (or Ctrl+Enter). **Send to agent** sends all your comments as one message.
- **Terminal**: a shell in the workspace's folder.
- **Run**: run one command, such as `npm test`. It's stopped after 10 minutes.
- **Git**: **Commit**, **Push** and **Open pull request**, and see the pull request's checks. Pull requests need the GitHub CLI (`gh`) signed in on the device. Push first.

Terminals, committing, pushing, opening pull requests, running commands and archiving need an admin browser.

**Archive workspace** deletes the workspace's folder on the device and keeps the branch and its commits. You're asked before uncommitted changes are discarded.

## Use a terminal

Open a device and choose **Terminal** for a shell in its home folder, running as the same user as `voleryd`. Admin browsers only. The shell keeps running when you leave and reattaches when you come back.

## Get notifications

Volery can notify you when an agent needs your approval or finishes, even with Volery closed. It's set per browser:

1. Open **Settings**.
2. Under **Notifications**, choose **Turn on notifications** and allow them.

If it says "This server doesn't offer notifications", ask whoever runs your server.

## Link another browser

1. On the new browser, open your Volery address and choose **Link this browser**. It shows a code.
2. On a linked admin browser, open **Settings → Browsers and apps** and choose **Link**.
3. Paste the code under **Link code** and choose **Continue**.
4. Check that the safety code matches the one on the new browser. If it doesn't, cancel: someone else may be trying to join.
5. Name it, choose whether it's an **Admin**, and choose **Codes match, link**.

To stop using a browser, choose **Sign out and delete keys** at the bottom of **Settings**. If it's shared, lost or sold, also remove it from another browser.

### Admins and members

- An **Admin** can add and remove devices and browsers, change roles and settings, and delete history.
- A **Member** can chat, approve agent requests and work in workspaces.

Admins change roles or remove browsers under **Settings → Browsers and apps**. Removing a browser locks it out and replaces the account keys, so it can't read anything new.

## Keep your recovery key safe

The recovery key is the only way back in if you lose every linked browser. On a new browser, choose **Use a recovery key**.

Volery doesn't store it and can't reset it. Keep it offline, for example in a password manager or on paper.

If **Settings → Recovery key** says "One step left: confirm your recovery key" (older accounts), choose **Enter recovery key**, type it and choose **Confirm recovery key**. Until then, the backup of your account keys isn't locked to the recovery key.

## Choose how long history is kept

**Settings → History → Keep chat history**: **Keep forever**, **30 days**, **90 days** or **1 year**. Chats with no activity for that long are deleted for every browser. Admin browsers only.

## Keyboard shortcuts

| Keys | What it does |
| --- | --- |
| Ctrl K (⌘K on a Mac) | Search chats, devices, actions, and messages in chats this browser has loaded |
| Enter | Send a message (or queue it while the agent works) |
| Shift+Enter | New line |
| Alt+Enter | Stop the agent and send your message now |
| / | Show the agent's slash commands |
| Ctrl+Enter (⌘+Enter) | Add a review comment in a workspace |
| Esc | Close search, a dialog or the slash command list |

## Desktop app

Volery also runs as an app, with the same interface as the website. The interface is built into the app, so it opens instantly and only talks to your server for data.

Get it from the [latest release](https://github.com/harry-betts/Volery/releases/latest) (`.AppImage`, `.deb` or `.rpm` for Linux, `.dmg` for macOS, `-setup.exe` for Windows; not code-signed yet, so macOS and Windows warn on first open), or on Linux build and install it from a checkout:

```bash
scripts/install-desktop.sh
```

On first start, enter the address you open Volery at. Then choose **Link this app** and paste the code into **Settings → Browsers and apps → Link** in a browser that's already signed in.

When a new version is out, update your server, then the app: **Settings** says when the app is older than the server.

While the app is open it shows a system notification when an agent finishes or needs your approval and the window isn't in front. Turn that off in **Settings**.

## iPhone and iPad app

The same app for iOS 16.4 and later, laid out for a phone: tabs along the bottom, chats full screen, and a row of extra keys (esc, tab, ctrl, arrows) in the terminal. It isn't in the App Store, so you build it and put it on your phone yourself.

**With a Mac** (Xcode, Rust, Node and `wasm-bindgen` installed), plug in your iPhone and run:

```bash
scripts/build-ios.sh
```

That opens the project in Xcode: choose your team under Signing & Capabilities, pick your iPhone and press Run. A free Apple account works, but Apple makes you re-install the app every 7 days.

**Without a Mac**, run the **iOS** workflow in your fork's Actions tab (or push to a branch named `ios-app`). It produces an unsigned `Volery.ipa`, which a sideloading tool such as [SideStore](https://sidestore.io) or [Sideloadly](https://sideloadly.io) signs with your Apple account and installs.

On first start, enter the address you open Volery at, then choose **Link this app** as with the desktop app. To update it, build or sideload it again; **Settings** says when it's older than your server. There are no notifications while the app is closed yet.

# Using Volery

This covers the web app once you've [added a machine](getting-started.md).

## Find your way around

The sidebar has:

- **Search**: chats, devices and actions. Ctrl K (⌘K on a Mac).
- **New chat**: ask one device, or **All devices**.
- **Inbox**: what needs you. Amber counts approvals, blue counts unread replies.
- **Devices**: your machines and their health. The dot is green when online, pulsing blue while an agent works, grey when offline. **+** adds a device.
- **Tasks**: questions and jobs across several devices.
- **Workspaces**: coding work on your devices.
- **Settings**, at the bottom.

### The Inbox

The home page, with everything from every device:

- **Needs attention**: only what's worth interrupting you for: failed services, a disk 95% full or more, a device that's been offline for over an hour, no agent signed in, and scheduled checks that found something. Click one to open a read-only chat with the question filled in (or, for a check, what it found). With nothing wrong, the section isn't shown.
- **Needs your approval**: requests you can answer there.
- **Waiting for your reply**: finished chats you haven't read.
- **Running**: chats and tasks working now.
- **Recently finished**: the past week's chats.

**Mark all read** clears the unread replies.

## Start a chat

1. Choose a device in the sidebar, or **New chat**. The heading (**Ask NAS**) switches to another device, or to **all devices**, keeping what you typed. Example questions under the form fill the box.
2. Pick the **Agent** and **Model**, and a **Folder** (empty means the home folder). Switch on **Read-only** to let the agent look but not change anything: the device starts it in its read-only or plan mode, denies every edit, command, delete or move it asks to make, whatever its permissions, and the chat shows a **Read-only** badge. An agent without such a mode won't start read-only. It isn't a sandbox: it relies on the agent asking before it acts.
3. If you like, open **More options** for effort, **Mode**, a new git branch and anything else the agent offers. When it's closed, it lists what you've changed.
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

Open the device, choose **Device settings**, then **Permissions**. Start from **Careful** (asks before anything that changes the machine, in chats and tasks), **Balanced** (the default: chats ask before changes, tasks only about dangerous actions) or **Trusting** (edits and everyday commands run without asking; deleting files, moving them and commands that look dangerous, like `rm -rf` or `sudo`, still ask), then fine-tune:

- **When you start a chat, risky actions…**: **Ask me**, **Allow without asking** or **Deny without asking**.
- **When a task starts one…**: the same, plus **Ask me about dangerous actions** (the default). Commands like `docker ps`, `df -h`, running tests and edits to ordinary files in your home folder just run. Deleting things, `sudo`, stopping or restarting services, pushing code, piping a download into a shell, and touching keys, dotfiles or system files still ask. **Ask me about everything** asks for each command and edit.
- **Always allow**: kinds of action that never ask, such as **Read files**, **Search** or **Run commands**.
- Under **Folders, limits and agents**: **Folders agents may work in** (by default, only the home folder and its subfolders), **Max chats at once**, **Deny unanswered requests after (minutes)**, **Tasks may start chats here** and **Agents that may run here**.

Choose **Save policy**.

A `policy.local.json` file on the device can make these rules stricter. The page then says some settings are kept stricter.

## Read what the agent did

- **Tool cards** show each command, file read, edit or fetch. Click one to open it.
- **Diffs** show the changes to each file.
- **Thinking** is folded away. Click it to read it.
- **Plan** is the agent's checklist.
- **Subagents** get one card each, with their instructions, steps and result.

Replies, code blocks and output have a **Copy** button on hover. **Show earlier messages** loads older ones. In a chat with a folder (that isn't a workspace), **Changes** shows the folder's uncommitted changes.

A chat that changed something ends with **What this chat changed**: the files edited, deleted or moved and the commands run.

### See what agents changed on a device

Open the device and choose **Changes**: the files agents edited, deleted or moved there, and anything that failed or was refused, by day, with a link to the chat. **Everything** also lists every command they ran. The device keeps the newest 2,000 entries itself, so this covers chats and tasks nobody opened.

## Check on your devices

**Devices** shows each machine's CPU, memory and disk, how long it has been up, free space, whether system updates are waiting, and when an agent last worked there. Problems get a short line on the card; click one to ask an agent about it in a read-only chat. Memory and disk use below 95% show only on the meters.

### Scheduled checks

A device can look itself over on a schedule and tell you only when something's wrong. Open **Device settings → Scheduled checks** and choose **Add a check**:

- **What to check** starts as a health check (disk, memory, failed services, errors in the logs, updates waiting). It runs read-only.
- **When**: every day at a time, or every few hours.
- **Agent**: the one that runs it, and only that one.
- **Tell me**: only when it finds a problem, or after every run.
- **Also add it to** your other online devices.

The time of day is the device's clock; the list shows it in your time too. Past runs are under **Earlier runs**, including ones that couldn't run. If the device was off at the time, the check runs when it's back.

The device runs the check itself, even with no browser open. A problem sends a notification and shows under **Needs attention**; **Run now** runs it straight away. Check chats are labelled **Scheduled check** in the device's chat list and don't fill the inbox.

## Manage your chats

A device's chats are listed on the left of its page. **New chat** starts another.

- Click a chat's name at the top to **rename** it; the new name shows in all your browsers. Clear it to go back to the automatic name.
- **End chat** stops the agent and keeps the history. **New chat in this folder** starts again in the same place.
- **Delete** (the bin icon in the list, or in an ended chat) removes the history from the server for all your browsers. **This can't be undone.** A running chat is ended first. Admin browsers only.

## Run one task on several devices

An orchestrator agent splits the task up, starts a chat on each device it needs, and reports back.

1. Choose **New chat → All devices**, or **Ask all devices** on the Devices page.
2. The first time, Volery picks an online device to host tasks (plan them and start the chats); you can pick another under **More options** later, or in Device settings.
3. Under **Devices it may use**, untick any device it shouldn't use (every online device starts ticked). The orchestrator can't touch any others. Switch on **Read-only** so the chats it starts on each device can only look.
4. **More options** has the **Device that plans it** (any of your devices; one that doesn't host tasks yet is set up to), the **Agent that plans it** and its settings (model, effort and so on), **Limit device chats** and **Time limit (minutes)**. The limits are off by default; without a time limit a task can run for up to 7 days.
5. Describe the task and press Enter.

The orchestrator's chat is on the left and its device chats are under **Devices** on the right. A device chat that needs your approval opens by itself.

- **Stop everything** stops the orchestrator and every device chat in the task.
- **End task** ends them all. The history stays.
- **New task with these devices** starts another once a task has ended.

Each device applies its own [permission rules](#choose-what-needs-asking). A device only takes part while **Tasks may start chats here** is on (the default).

To tell the orchestrator what a device is for, fill in **What tasks should know about this device** under **Tasks across devices** in its **Device settings**, for example "Home NAS. Media is in /srv/media." To orchestrate with your own API key, see [the built-in orchestrator](agents.md#the-built-in-orchestrator).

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

To make sure the key you wrote down is right, choose **Check that the key you saved works** under **Settings → Recovery key**. It's checked in the browser and isn't sent anywhere.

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

## Desktop and iOS apps

See [Install the apps](apps.md).

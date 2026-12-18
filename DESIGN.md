# Volery — Design Document v0.4

> **Status:** v0.4, 2026-12-15. Redesign after the [independent review](docs/reviews/2026-12-15-independent-design-review.md). The code implements R0 ([ADR 0005](docs/decisions/0005-review-fixes.md)) and R1's foundations ([ADR 0006](docs/decisions/0006-r1-protocol-v2.md)); §15 lists exactly what's built and what's left.
>
> **Owner decisions (§14) are all settled:** full PQ signatures on everything, both fleet/sysadmin and coding as first-class, direct tailnet mode later, cloud device as the main paid feature.

## 0. What changed from v0.3, in one page

| Area | v0.3 | v0.4 |
|---|---|---|
| Product focus | Device-first chat + orchestrator | **Fleet/sysadmin and coding, both first-class** on shared foundations. Work (inbox, workspaces, tasks) is the primary object; devices are where it runs |
| History | One account log of signed 250 ms token batches, replayed in full by every browser | **Durable compacted records per session** + **live stream that isn't stored**; session index, paging, retention, browser cache |
| Device state | Log entries every 60 s | **Replaceable slots** (latest value only) |
| Browser↔device | Only session messages | Adds an **encrypted RPC channel** (git, files, diffs, directory pickers) and **live channels** (terminals, logs) that are never stored |
| Daemon | One process; restarts kill every agent | **`voleryd` (network, policy, keys) + `volery-sessiond` (agents, terminals, persistence)**; sessions survive restarts and resume via ACP |
| Trust root | One account root key shared by every browser, never changeable | **Per-browser admin keys**; roster changes signed by a current admin; account KEM key rotates on browser removal |
| Signatures | PQ composite on every 250 ms stream batch | **PQ composite (Ed25519 + ML-DSA-65) on everything**: records, live events, RPC, identities, roster, grants (decided §14.1). Far fewer signatures than v0.3 because records are compacted |
| Orchestrator | ACP agent on one global host, via an MCP bridge | **Built-in model-agnostic orchestrator (bring your own key)** run by any orchestrator-capable device chosen per task, including an optional hosted **cloud device**; ACP agents remain an option. Signed task grants (done) |
| Approvals | 30-minute timer then deny | **Wait + encrypted push notification**; rules by command prefix/path, deny-first; decision log |
| Coding | None | **Repos and worktree workspaces, real diff review with line comments back to the agent, terminal, commit/push/PR via the device's own `gh`, checks, run scripts, previews, parallel agents** |
| Hosted business | Device-count tiers | Generous free tier; pay for **always-on cloud device**, push reliability, longer retention, teams |

## 1. Product

### 1.1 Who it's for
- **One person running AI agents across a handful of their own machines** (servers, laptop, Pi, VPS) who today SSHes into a "central" box to drive them.
- **Developers** who want to run and supervise coding agents on their own machines from anywhere, with real review tools.
- **Later:** small teams sharing a fleet.

### 1.2 What it does
1. **Ask about one device or all of them**; across several, an orchestrator plans, delegates to each device's agent, waits and reports.
2. **See each device's health and what agents did on it** (activity log, changes summaries), and **scheduled checks** that alert you only when something's wrong.
3. **Approve risky actions** from anywhere, with push notifications; per-device risk presets and read-only chats.
4. **Chat with the agent on any device** (Claude Code, Codex, Hermes, OpenCode, Goose, Gemini CLI, OpenClaw, any ACP agent) from a browser or the desktop and mobile apps.
5. **Coding workflows:** isolated workspaces per branch, diff review, terminals, PRs.
6. **Everything end-to-end encrypted with post-quantum key exchange**; the server routes and stores ciphertext.

### 1.3 Positioning (revised 2026-12-17: system administration first)
Volery's main purpose is **AI-powered system administration across your own machines**: ask once about one machine or all of them, see what the agents changed where, approve what's risky, and let scheduled checks watch the fleet and tell you only when something's wrong. Coding on your machines (workspaces, diff review, PRs) stays fully supported on the same foundations, as a deeper feature rather than the front page. They share almost everything (sessions that survive restarts, encrypted RPC and terminals, diffs, approvals, push, the inbox). A workspace is either a plain folder (sysadmin) or a repo + worktree (coding).

What this means for the interface (§1.4): asking across devices is the front door (no host setup), the Devices page is a health overview, every device keeps an activity log of what agents ran and changed, and scheduled checks raise alerts.

(Decided 2026-12-15 as "both first-class"; on 2026-12-17 the owner made cross-machine system administration the main purpose.)

What sets Volery apart from Happier, Paseo and others, whichever way it's used:
- **multi-device orchestration** with a model-agnostic orchestrator (e.g. "implement on the laptop, run the GPU tests on the workstation", or "update every machine and report");
- **post-quantum, signed-roster trust**;
- **self-hosted first**, Tailscale-style business model.

How "both" stays realistic:
- **Shared foundations first** (R1), so neither side is built twice.
- **Coding gets the features people actually use daily** (worktrees, diff review with comments, terminal, PRs, checks) using proven UX from Conductor, Vibe Kanban and Happier, rather than chasing every feature competitors ship (voice, built-in browsers, kanban extras) before they're asked for.
- **Ship order is by shared value:** daily-driver basics and the orchestrator (R2) and the coding core (R3) both land before hosted extras.

### 1.4 What the interface leads with
- **One box to ask**, about one device, several or all. Several devices make a task; the host is picked automatically.
- **Devices as a health overview:** disk, memory, failed services, pending updates, uptime, agents signed in, with "Ask an agent about this" on each problem, and a **Needs attention** list in the inbox.
- **Activity log per device** (commands run, files changed, approvals, by which chat) and a **changes summary** at the end of each chat.
- **Scheduled checks** that run on the device, read-only, and notify only when they find a problem.
- **Risk presets** per device (careful, balanced, trusting) and **read-only chats**.
- Coding (workspaces, diffs, PRs) one level down.

### 1.5 Non-goals
Running agents in our cloud by default (the cloud device is opt-in and enrolled like any device); replacing SSH or the network layer; hiding traffic metadata from the server; a general chat assistant.

## 2. Principles
1. **The server is a blind switchboard.** It sees who talks to whom and when; never content.
2. **Devices are the authority for their own work.** The device decides what runs, records what happened, and enforces policy. Browsers approve; nothing else can.
3. **Durable vs live.** Only things worth reading later are stored. Streams, terminals and status are delivered live and dropped.
4. **Proportionate crypto.** PQ where it protects against recorded-traffic attacks and long-lived forgery; cheap where it doesn't.
5. **Survive restarts.** Daemon upgrades, reboots and network loss must not lose sessions.
6. **Work-first UI.** People think in tasks and branches, not hosts.
7. **Boring, borrowed UX.** Copy what works in comparable tools.

## 3. Architecture

```
 Browser / Tauri app ──┐                       ┌── Device: voleryd ── volery-sessiond ── agents (ACP), PTYs, git
   (core in WASM)      │   WSS (PQ-hybrid TLS) │      (network,        (survives restarts;
                       ├──── Volery server ────┤       policy, keys)    owns processes)
 Push service ◀── encrypted push ──┘ (routing, │
                                     storage    ├── Device …
                                     of cipher- │
                                     text)      └── Cloud device (optional, hosted, enrolled like any device)

 Optional direct mode (R5): browser ↔ device over a tailnet, same protocol, no server storage.
```

- **Server** (`volery-server`): authenticates endpoints by key, routes envelopes, stores durable records and slots, keeps the per-session index, relays encrypted push, enforces quotas. Never parses payloads.
- **`voleryd`**: the device's network identity. Holds keys, verifies the roster, enforces policy, speaks to the server, serves RPC, and controls `sessiond`.
- **`volery-sessiond`**: per-user supervisor (systemd user service / launchd agent) that owns agent processes, PTYs and the local session database. `voleryd` can restart or upgrade without killing it. If `sessiond` itself dies or the machine reboots, sessions are resumed through ACP `session/resume` or `session/load` where the agent supports it; otherwise marked `lost`.
- **Clients**: one React UI; the Rust core runs as WASM in a Web Worker (browser) or natively (Tauri, R5).
- **Cloud device** (hosted, paid): a small VM running `voleryd` with the built-in orchestrator. The user enrols it with a normal join code and can revoke it. It solves "something must always be on" without giving the server any keys.

## 4. Data model

| Object | What it is | Stored where |
|---|---|---|
| **Account** | Roster + crypto keys; for hosted also a billing identity (email + passkey) kept separate from crypto identity | Server (public parts, ciphertext) |
| **Endpoint** | A client (browser/app, may be admin) or a device (may be orchestrator-capable; cloud devices flagged) | Roster |
| **Repo** | Device + path + remote + default branch + scripts (from `.volery.toml` or UI) | Encrypted account data |
| **Workspace** | Unit of work on one device: either a **plain folder** (sysadmin) or **repo + branch + git worktree + base commit**. Has status, linked PR, archived flag | Device (authoritative) + encrypted index entry |
| **Session** | One agent conversation in a workspace. Agent, model/mode, state (`running`, `waiting`, `idle`, `lost`, `ended`) | Device + session index |
| **Record** | A durable, compacted entry in a session: user message, assistant message, tool call + final result/summary, permission decision, turn end, note. Indexed 0,1,2… by the device | Server (ciphertext), browser cache |
| **Live event** | Streaming deltas, tool progress, terminal output, typing/presence | Never stored |
| **Slot** | Replaceable latest value: device status/load, agent list, device policy, notes | Server keeps latest only |
| **Task** | Orchestrated multi-device job: orchestrator session + child sessions + **signed grant** | Like sessions |
| **Notes** | Per-device and per-repo notes for the orchestrator | Encrypted slot (synced, not localStorage) |

## 5. Trust and cryptography v2

### 5.1 Keys
- **Endpoint identity** (every browser and device): composite signing key (Ed25519 + ML-DSA-65) and X-Wing KEM key. One signing key per endpoint signs everything it sends.
- **Admin keys**: each *browser* may be an admin. There is no shared account root key any more. The roster lists admin endpoint ids.
- **Recovery admin**: the recovery kit derives an admin key (offline). Used only to restore access.
- **Account KEM key (AKK)** and **account storage key (ASK)**: shared by the account's browsers for reading history and account data. **Rotated whenever a browser is removed**; old session keys are re-wrapped to the new AKK in the background by a remaining browser, and the new AKK/ASK are delivered to remaining browsers wrapped to their own KEM keys.

### 5.2 Roster v2
- Version N+1 must be signed by an admin listed in version N (or the recovery admin). Optional threshold: changes that add an admin or a device need *k* admin signatures (default k = 1; k = 2 offered for high-value accounts and teams).
- Revoked admins can't sign. Hash-chained, rollback-protected, revocation permanent (as today).
- Devices pin the account's **admin set** (initially the enrolling browser's fingerprint in the join code) and follow it through the chain.
- Teams (R5) are roles on top of this: admin, member, viewer.

### 5.3 Session keys and forward secrecy
- Each session has epoch keys wrapped to AKK and to the session's device (and orchestrator host, for children).
- **Device forward secrecy:** epochs rotate per turn and every 24 h. The device keeps only the current epoch key in `sessiond`'s encrypted database. **Durable records are additionally wrapped only to AKK** (not to the device's long-term key), so a stolen device key plus the server database reveals at most the current epoch. Browsers keep all epochs (history is mandatory).
- **Live and RPC channels** use short-lived keys agreed per subscription (X-Wing to the device, response wrapped to the requesting browser only), never stored.

### 5.4 Signatures (decided 2026-12-15)
- **Everything is signed with the composite Ed25519 + ML-DSA-65 key**: durable records, live events, RPC requests and replies, slots, roster versions, task grants, policies. No Ed25519-only path, no gaps, one signature scheme. Both halves must verify.
- Cost is acceptable because v0.4 signs **compacted records** instead of 250 ms stream batches: a long session is on the order of hundreds of records (~3.4 KB of signature each). Live events are batched at up to 4 per second per active session; at ~3.4 KB each that's ~14 KB/s while an agent is streaming, nothing when idle.
- If hosted bandwidth turns out to matter, the lever is **coarser live batching** (e.g. 1 s), not weaker signatures.
- All key exchange is X-Wing (PQ hybrid); TLS uses X25519MLKEM768. The suite stays `0x01`.

### 5.5 Other trust mechanisms (unchanged or done)
Pairing MACs for device enrolment and browser linking; signed task grants verified by every target device; policies signed by an admin; fleet tool tokens; the server verifies each envelope's signature and sender membership before storing or forwarding it.

### 5.6 Releases
`voleryd`/`sessiond` binaries and the installer are signed with an offline release key (composite Ed25519 + ML-DSA-65, `volery-release`). The **join code carries the release-key fingerprint**, so a compromised server can't serve a backdoored daemon at enrolment. Auto-update verifies signatures. npm adapters are installed once per version (`voleryd agents install`) and pinned.

### 5.7 Push notifications
Browsers register Web Push subscriptions (encrypted slot). The device encrypts a minimal message ("NAS needs approval: `apt upgrade`") per RFC 8291 to the subscription key; the server only signs (VAPID) and relays. Content is never visible to the server or the push service. Pushes are suppressed while the user is active in a browser.

## 6. Protocol v2

### 6.1 Wire
Same CBOR-over-WebSocket framing, plus: version negotiation in `Hello` (server advertises min/max), idempotency keys on every write, server timestamps on delivery, bounded flow control (credits per subscription).

### 6.2 Envelope classes
| Class | Stored? | Addressed to | Used for |
|---|---|---|---|
| `Record` | Yes, with `(session, index)` | Session participants | Durable session content |
| `Live` | No | Current subscribers of a session or channel | Token stream, tool progress, terminals |
| `Rpc` / `RpcReply` | No | One device / the requesting client | git, files, diffs, directory listing, capability probes |
| `Slot` | Latest only, keyed `(endpoint, name)` | Account browsers (+ device for its own policy) | Status, agents, policy, notes, push subscriptions |
| `Control` | Yes | Server + all | Roster versions, key rotation notices |

Records carry `(session, index, ts, kind)` in the clear for the server's index; everything else is ciphertext.

### 6.3 Server API (in addition to routing)
`ListSessions(after, limit, filter)`, `GetRecords(session, before|after, limit)`, `Subscribe(session|channel)`, `GetSlots(account)`, `SetRetention(session|account)`, `DeleteSession`. Gaps are detected by index and fetched, never fatal.

### 6.4 Browser cache
Records, the session index and the last cursor are cached in IndexedDB, encrypted with the local wrap key. Reloads fetch only what's new. Search runs over the local cache.

## 7. Server v2
- Storage behind a trait: **SQLite** (self-host, connection pool / blocking thread) and **Postgres + object storage** (hosted).
- Connections indexed by account; bounded channels; slow consumers dropped; per-IP and per-account rate limits; quotas (records, bytes, sessions).
- Retention jobs (per account/session), storage accounting per account.
- Hosted: sticky routing of an account's sockets to one node (consistent hashing), Prometheus metrics, backups, status page, a separate billing identity, Stripe.
- Push relay (VAPID). Health and admin endpoints.

## 8. Device v2

### 8.1 Processes
- `voleryd`: network, keys, roster, policy, RPC server, push encryption; restartable at any time.
- `volery-sessiond`: owns agent processes and PTYs, the local SQLite (sessions, epoch keys encrypted at rest, outbox, decision log). Reattaches to `voleryd` over a Unix socket with a capability token.
- Agent processes are **reused**: one ACP connection per (agent, workspace) hosting many sessions; idle shutdown.

### 8.2 Agent drivers
An internal `AgentDriver` trait. **ACP** is the default driver for everything. Native drivers for Claude Code (Agent SDK / stream-JSON) and Codex (`app-server`) may be added if the ACP adapters prove limiting (Zeron and Vibe Kanban do this). Use more of ACP: `session/resume`/`load`/`list`, modes and config options (model, effort), slash commands, usage, image and resource prompts, `auth` status ("installed but not logged in" on the device card).

### 8.3 Daemon-executed tools
`voleryd` advertises ACP **terminal** (and optionally **fs**) client capabilities. Agent commands then run through `sessiond` PTYs: real terminals in the UI, kill buttons, exit codes, and **policy enforced on the actual command line** rather than the agent's self-reported tool kind.

### 8.4 Permissions
- Rules: `(kind, command prefix | path glob) → allow | ask | deny`, deny first. Scopes: once, session, workspace, always (always = policy change, needs an admin).
- Approvals **wait** (with push), optional timeout per rule.
- Per-device append-only decision log, mirrored as records.
- Map onto agent-native modes where present (e.g. Claude Code plan / accept-edits).
- Local `policy.local.json` can only tighten (fixed in ADR 0005).

### 8.5 Ops
Re-detect agents on SIGHUP and periodically; `voleryd doctor`; signed auto-update; multi-arch builds from CI; run under a dedicated user if agents must not read the daemon's keys.

## 9. Coding workflows

| Capability | Design |
|---|---|
| **Repos** | Registered per device (UI or `.volery.toml`: setup, run, test commands, ports). Directory picker backed by RPC `fs.list` and recent repos |
| **Workspaces** | `git worktree add` per workspace on a new or existing branch, recorded base commit. One worktree per agent by default, so parallel agents never collide. Archive removes the worktree |
| **Diff review** | RPC `git.diff` (against base, including untracked files), split/unified views with syntax highlighting. **Line comments become a structured prompt** to the same session (file:line anchors) |
| **Terminal** | PTY per workspace owned by `sessiond`, streamed on a live channel to xterm.js, with a replay buffer; the same PTYs back agent-run commands (§8.3) |
| **Git** | Commit, push, and **open PR via the device's own `gh`** (no forge credentials in Volery). PR link and **checks** (`gh pr checks`) shown as workspace status |
| **Run and preview** | Run scripts with an allocated `VOLERY_PORT`. Preview phase 1: link to `http://device:port` on the user's tailnet; phase 2: E2EE HTTP tunnel through the relay |
| **Parallel agents** | Workspace board (kanban: queued, running, needs review, done), concurrency limit per device |
| **Agent controls** | Model/effort/mode pickers, slash commands, image paste, message queue and steer, usage |
| **Orchestrated coding** | `fleet_start_session` gains `repo`, `branch`, `workspace`; results include files changed and PR URL ("implement on the laptop, run GPU tests on the workstation") |

Sysadmin work uses plain-folder workspaces and gets the same terminal, diff (for config files) and approvals.

## 10. Orchestrator v2
- **Built-in orchestrator** in `voleryd`: a small tool loop with bring-your-own-key providers (Anthropic, OpenAI-compatible, OpenRouter, local Ollama). This is what makes "any model" true, and it's safer than putting a general-purpose coding agent with shell access in the orchestrator seat. "ACP agent as orchestrator" stays available.
- **Per-task placement:** any device flagged orchestrator-capable, chosen when creating the task (default: most available), including the cloud device. The host may also delegate to itself through a normal child session.
- **Signed task grants** (done): devices, host, expiry; checked by every target device.
- **Tools:** `list_devices`, `start_session` (with workspace/repo/branch), `send`, `wait` and `read` returning **structured results** (`status`, `final_message`, `tool_summaries`, `files_changed`, `approvals_pending`, `pr_url`), `cancel`, `ask_user`, `notes_get/set` (synced, encrypted).
- **Limits:** sessions, wall time (continuously enforced, done), token budget for the built-in orchestrator.
- **Safety:** device output is data; the orchestrator can't approve; destructive steps on devices still need a person.

## 11. UI v2
- **Home = Inbox:** needs approval → waiting for your reply → running → recently finished, across all devices, with unread state.
- **Navigation:** Inbox · Workspaces (board) · Tasks · Devices · Settings. Devices become a filter and a status page, not the main path.
- **Session view:** virtualised list, timestamps (done), model/mode bar, attachments, queue/steer, collapsible tool calls with real terminals and diffs (diff done).
- **Workspace view:** chat + diff panel + terminal + checks, Conductor-style.
- **Task view:** orchestrator chat + per-device lanes + final structured report card.
- **⌘K palette**, keyboard-first; mobile-friendly web; Tauri apps in R5.
- Keep the current visual language: Inter/JetBrains Mono, 15.5 px chat text at 72 ch, calm dark default.

## 12. Hosted business v2 (cloud device decided 2026-12-15)
- **Free:** self-hosted, unlimited. Hosted free tier as generous as Tailscale's personal plan (e.g. up to 10 devices), short retention.
- **Paid (personal):** the **cloud device** (always-on orchestrator and runner), reliable push, long retention, more storage.
- **Teams:** per-user pricing, roles, shared fleets, audit export, SSO.
- No server-side plaintext features; the threat model is a selling point.

## 13. Threat model v2 (changes)
| Adversary | v0.4 position |
|---|---|
| Stolen browser | Remove it: its admin key stops being able to sign, AKK/ASK rotate, devices ignore it. It keeps whatever history it already downloaded |
| Stolen device key + server DB | At most the current epoch of that device's sessions (§5.3) |
| Compromised server | Still can't read or forge content, add members, or serve a backdoored daemon (signed releases pinned via join code). Still sees metadata; can still serve a malicious web bundle to browsers (Tauri apps fix this) |
| Same-user process on a device | Inside the trust boundary; dedicated daemon user recommended |
| Prompt injection via device output | Can't approve, can't exceed the grant, can't bypass device policy |

## 14. Decisions for the owner
1. ~~Per-message PQ signatures~~ **Decided:** full post-quantum composite signatures on everything (§5.4).
2. ~~Positioning~~ **Decided:** both, first-class for fleet/sysadmin and for coding, on shared foundations (§1.3).
3. ~~Direct mode over a tailnet~~ **Decided:** yes, later (R5), as an optional transport. Same protocol and encryption; the browser connects straight to a device over Tailscale/Headscale, nothing is stored on the server for that connection, and the server stays the default path and the source of history.
4. ~~Cloud device as the main paid feature~~ **Decided:** yes (§12). Enrolled and revocable like any device; the server never gets its keys.

All §14 decisions are settled as of 2026-12-15.

## 15. Roadmap
| Phase | Contents | Status |
|---|---|---|
| **R0 Stop the bleeding** | Policy merge, exact-command session approvals, signed task grants, fleet tokens, child cleanup and time limits, ephemeral status, sessions-lost notice, timestamps, real diff, pinned adapters, 15-min enrolment, corrected security docs | **Done** (ADR 0005); CI and signed releases landed in R1 |
| **R1 Foundations** | History v2 (records/live/slots, index, paging, retention, cache); per-browser admin keys + AKK rotation; `sessiond` + persistence + ACP resume; agent process reuse; RPC + live channels; daemon pipelining and bounded queues; server per-account routing, rate limits, quotas; CI; signed releases | **Done** (ADR 0006): history v2 (records, live overlay, slots, index, paging, retention, encrypted browser cache); per-browser admin keys, recovery signer, key rotation on browser removal; `sessiond` with event replay, per-turn key rotation, ACP resume and shared agent processes; encrypted RPC; bounded queues, rate limits, quotas, account-indexed routing; CI; PQ-signed releases with pinned keys and verified `voleryd update` |
| **R2 Daily driver** | Encrypted push; Inbox home; ⌘K; virtualised chat; model/mode/slash/attachments/queue-steer; built-in BYO-key orchestrator; per-task placement; structured fleet results; `ask_user`; synced notes | **Done**: Inbox home with unread state; Ctrl/Cmd+K palette; long chats render lazily (content-visibility); agent modes, model/config options, slash commands, image attachments, queue and stop-and-send; built-in BYO-key orchestrator (Anthropic, OpenAI-compatible, local Ollama) with token budget; per-task host choice among several capable devices; structured fleet results; synced encrypted device notes; end-to-end encrypted Web Push. New chats choose model, effort, mode and other agent settings up front (defaults named, learned by the device); agents are signed in to their providers from the web app (the device runs the agent's own login in a PTY, the code is pasted in the browser, credentials stay on the device). Asking the user is by convention: the orchestrator ends its turn with a question, answered in the task chat |
| **R3 Coding** | Repos, worktree workspaces, diff review with line comments, terminals, git/PR/checks, run scripts and ports, tailnet previews, workspace board, orchestrated coding | **Mostly done**: worktree workspaces (new or existing branch, recorded base, archive keeps the branch); review against the base with line comments sent as a structured prompt; command runner; commit, push, PR and checks via the device's `gh`; workspace board; orchestrated coding (`branch` on `fleet_start_session`, files changed in results). interactive terminals (PTY in sessiond, xterm.js, snapshots for reattaching). **Left:** run scripts with allocated ports and previews, `.volery.toml` repo settings, per-device concurrency limit for workspaces |
| **R4 Hosted** (parallel with R3) | Postgres + object storage, multi-node, billing identity, plans, quotas, metrics, backups; **cloud device** | **Partly**: per-account quotas, rate limits, health check, Prometheus metrics, online backups, cloud device container image. **Left:** Postgres + object storage and multi-node, billing identity and plans (needs a payment provider account), provisioning a cloud device per customer |
| **R5 Apps and teams** | Tauri desktop/mobile with native push and verified bundles; teams on admin keys with roles; direct mode | **Partly**: team members (admin or member browsers). Desktop app (`desktop/`: Tauri around the same UI and WASM core, bundled, with native notifications while open). iPhone and iPad app (`ios/`, the same UI with a phone layout), built from source; not yet tested on a device. **Left:** signed desktop builds (the release workflow signs them as soon as the signing secrets exist: docs/releasing.md), App Store or TestFlight builds, an Android app, native push while the app is closed, k-of-n admin thresholds and roles beyond admin/member, direct tailnet mode |
| **Hardening (2026-12-15)** | Audit of every crate and the UI, fixes, second review of the fixes | **Done**: ~200 verified findings fixed across daemon (Stop answers pending approvals, startup timeouts, agent error details, sessiond crash recovery, process-group kills, `session/load` and `session/set_model`), server (pings and idle timeouts, ordered inbox replay, byte-capped pages, quota accounting, link limits, security headers, SIGTERM), keys (removed browsers locked out via a kit-sealed backup, roster rollback refused in browsers and devices, retried key handoff, only opener/device hand out session keys), browser runtime (one connection, timeouts, heartbeat, unsent messages with Retry) and UI (phone layout, modal focus, per-device forms, approval wording with diffs, copy, agent catalog). 23 mainstream ACP agents detected (docs/agents.md). Install/upgrade, Docker and release builds fixed |

R1's history model and `sessiond` gate both coding (R3) and hosted (R4): don't build either on the v0.3 log.

## 16. Open questions
- CRDT documents per session (Zeron) vs device-authoritative records: records are simpler and match "device is the authority"; revisit if multi-writer sessions appear.
- Account-data search beyond the local cache.
- How much of Happier/Paseo to reuse directly (licences allow it) versus reimplementing in Rust.
- Windows support for `sessiond` (PTYs via ConPTY).

# Volery: independent design review

- **Date:** 2026-12-15
- **Scope:** DESIGN.md v0.3, README, docs/, ADRs 0001–0004, and the code in `crates/*`, `ui/src`, `deploy/` at commit `01a7e92`.
- **Method:** I read the documents first, then the code. I ran `cargo test --workspace --exclude volery-core-wasm`: all ~44 tests pass (KATs, protocol tamper tests, 2 server flow tests, 1 whole-system e2e). I ran one small throwaway program to confirm a policy bug (§3.1). I researched 17 comparable products and protocols on the web; URLs are in §7.
- **Reviewer stance:** I have no stake in the current design, so findings are stated plainly.

---

## 0. Executive summary

The implementation is careful for M0–M5:

- Crypto is isolated in one crate and backed by known-answer tests (KATs).
- Encodings are canonical, and headers are authenticated twice: by the AEAD and by the signature.
- Rosters are signed, hash-chained and pinned.
- The UI talks to the core only through a `Core` seam, and its types are generated from Rust.

The problems are in the architecture, not in code quality. Six of them matter most.

1. **History is modelled as a cryptographic message log instead of a data store.**
   - Every streamed token batch (one per 250 ms) becomes a permanently stored envelope. Each one carries a ~3.4 KB composite signature and is hash-chained per sender.
   - Each browser must replay the **entire account log from cursor 0 on every page load**, in strict order. Nothing is persisted locally, and nothing can be paginated, compacted or pruned.
   - Devices also post a signed, wrapped `DeviceInfo` envelope every 60 s, which is stored forever. That alone is roughly 8 MB per device per day of history that every browser re-downloads, re-verifies and re-decrypts on every reload. This is the single biggest problem. It blocks a hosted business, mobile use and long coding sessions.

2. **The crypto costs more than the owner's stated threat model justifies, and it costs in the wrong places.**
   - Hybrid PQ key encapsulation (KEM) for key wrapping is the right call: it is what defends against "harvest now, decrypt later".
   - A per-chunk ML-DSA signature on every streamed delta buys almost nothing today, while costing bandwidth, storage and CPU.
   - The design also gives **every browser the permanent, non-rotatable account root key (ARK)**. Losing any one browser therefore compromises the account forever, and this model cannot be extended to teams.

3. **The daemon is stateless and owns the agent processes.**
   - Restarting or upgrading `voleryd`, or rebooting, kills every agent. Sessions become unreachable, and the UI shows them as "working" indefinitely, with ghost approvals.
   - For long-running coding agents this is disqualifying. ACP `session/load`/`session/resume` are not used at all.

4. **Orchestrator authority is not enforced where it matters.**
   - Target devices accept sessions from *any* roster device flagged `orchestrator_host`. The user's per-task device list is enforced only by the host's own daemon.
   - The fleet MCP bridge authenticates callers by a session id passed in `argv`, which is visible in `ps`.
   - The "orchestrator host must be on" requirement recreates the exact pain the owner wants to remove ("one central machine that must be on").

5. **There is no coding-workflow model at all.**
   - Sessions have a free-text `cwd` and nothing else: no repo, branch, worktree, diff, terminal, checks, PR, preview, file browser, attachments, modes or model switching.
   - The "diff" renderer prints every old line as `-` and every new line as `+`. It is not a diff.
   - Every comparable coding tool (Conductor, Vibe Kanban, Happier, Paseo, Zeron, pohunek, Claude Remote Control `--spawn worktree`) treats **workspace = git worktree** as the core object.

6. **The competitive position needs an honest look.** Happier (MIT) already ships most of this product:
   - relay with E2EE and QR pairing, self-hostable
   - a daemon per machine, any agent via ACP
   - web, desktop and mobile apps
   - worktrees, diff review with line comments, PRs, terminal, push notifications

   Paseo (Apache-2.0) is similar. Volery's genuine differentiators are the multi-device orchestrator, the sysadmin/fleet focus and PQ crypto. Concentrate effort there, and borrow or reuse aggressively everywhere else.

What I would do (detail in §6):

1. Fix the history model: durable per-session records plus ephemeral live streams, a persisted client cache and pagination.
2. Make the crypto proportionate: suite 0x02 with Ed25519 per envelope and ML-DSA for identity/roster, per-client admin keys, and a rotatable ARK.
3. Make agent sessions survive daemon restarts.
4. Add a device RPC channel and a Workspace (worktree) model for coding.
5. Bind orchestrator authority cryptographically and allow any device, or a hosted "cloud device", to orchestrate.
6. Fix the concrete bugs in §3.

---

## 1. What the owner asked for vs. what the design optimises for

| Owner goal | Design/code today | Fit |
|---|---|---|
| No central SSH box that must be on | Devices dial out (good), but multi-device tasks need a single, global `orchestrator_host` daemon that must be online | Partial: the "always-on box" survives, renamed |
| Tailscale/Headscale-style coordination server, hosted for money | Server is a log and router with SQLite under a global mutex; in-memory presence; no quotas or rate limits; no Postgres | Not yet hostable (§4.4) |
| Harness on each device wrapping any agent | ACP over stdio, one agent process per session, restarts kill sessions | Works for demos; fragile for real use (§4.5) |
| Polished web control panel | Clean visual base (Inter/JetBrains Mono, semantic tokens, readable 72ch measure). No timestamps, no virtualisation, no ⌘K, no notifications, no search, broken diffs | Good start; information architecture (IA) is device-first, not work-first (§4.7) |
| Orchestrator AI of any model/vendor | "Any ACP agent installed on the orchestrator host"; built-in BYO-key orchestrator deferred to M7 | Model-agnostic only indirectly |
| E2EE + PQ | Implemented thoroughly; actually over-applied (§4.2) | Over-engineered in places, under-engineered in others (ARK) |
| History readable from any browser | Yes, via AKK wraps, but by replaying the full log on every load | Correct but doesn't scale (§4.1) |
| Rust everywhere except the UI | Yes; agents still need Node for the Claude and Codex adapters (`npx -y`, unpinned) | Fine; pin adapters |
| Coding workflows (new) | Absent | Large gap (§5) |

---

## 2. What is good and should be kept

- **Outbound-only daemons with a relay server.** This is industry consensus: Happy/Happier, Paseo, Omnara, Claude Remote Control and Zeron all work this way.
- **One Rust crypto/protocol core compiled native + WASM, behind a `Core` TS interface.** This is the right seam for Tauri later.
- **The crypto crate itself:**
  - `#![forbid(unsafe_code)]`, a versioned suite byte and domain separation.
  - libcrux ML-KEM/ML-DSA with official vectors, also run under WASM.
  - The X-Wing implementation was checked against draft vectors.
  - The ADR is honest about audit status.
- **Signed, hash-chained, pinned roster** that both endpoints *and* the server verify. Devices pin the ARK fingerprint from the install command. This is Tailnet-Lock-like and genuinely good.
- **Enrolment pairing MAC** with a secret the server never sees, plus a safety code. It is close to OpenClaw's pairing hygiene, with single-use, short-lived tokens.
- **History wrapped to an account KEM key.** This is the same trade-off as Happy (session keys wrapped to an account key) and 1Password. It is the right answer for "readable from any browser".
- **"Only a client can approve" enforced on the device**, and orchestrated sessions get stricter defaults.
- **Local policy can only tighten** (once the bug in §3.1 is fixed).
- **Types generated from Rust (`ts-rs`).**
- **ACP updates passed through mostly verbatim** to keep the mapping thin.
- **A mock ACP agent and a real multi-process e2e test.**
- **Honest docs.** security.md states the web-bundle limit, the absence of AKK rotation and the lack of an audit, and agents.md says which adapters were actually exercised.
- **UI typography and readability choices** (ADR 0002) directly address the owner's dislike of Hermes' UI.
- **AGPL server + permissive clients licensing.**

---

## 3. Things that are actually broken or risky in the code

These are ranked by severity. All were verified by reading the code; §3.1 was also verified by running it.

### 3.1 Local policy can *loosen* the account policy (bug, security)

`DevicePolicy::restrict` (`crates/protocol/src/payload.rs`) intersects lists where **empty means "everything"**. If the remote list is `["claude-code"]` and the local list is `["hermes"]`, the intersection is `[]`, which means *all installed agents*. I confirmed this by running it: `agents=[] cwds=[]`.

`allowed_cwds` has the same problem: disjoint lists collapse to `[]`, meaning "home directory", which neither side allowed. The intersection also uses exact string equality, so a remote `/` and a local `/srv` give `[]`.

This breaks the documented invariant "local root always wins / can only restrict".

**Fix:** represent the lists as `Option<Vec<_>>` (None = unrestricted), or make an empty intersection produce an explicit deny-all sentinel. Intersect paths by prefix containment. Add property tests.

### 3.2 Fleet MCP bridge trusts any local process that knows a session id (security)

`voleryd fleet-mcp --session <hex> --socket <path>` passes the orchestrator session id in argv, which is world-readable via `ps`/`/proc`. The daemon accepts any connection on `~/.config/volery/fleet.sock` that names a valid orchestrator session (`orchestrate.rs::on_fleet`).

Any process running as the same uid can therefore drive the whole fleet within the task's limits. That includes a prompt-injected agent in an *unrelated* session on the orchestrator host. The socket is also `chmod`ed *after* `bind`, which leaves a short window.

**Fix:**
- Pass a random per-session capability token through the environment or an inherited file descriptor, never through argv.
- Check `SO_PEERCRED` (where available) against the agent's process tree.
- Create the socket in a 0700 directory.

### 3.3 Orchestrator authority is not bound to the user's task (security, design)

Target devices check only two things: that the sender is a device with `orchestrator_host = true`, and that `orchestrator_may_start` is set (`run.rs::open_session`). The `TaskSpec` device list and the limits are enforced solely by the host's daemon.

DESIGN §7 claims a stolen device "cannot touch other devices except via a task the user started". That is true only if the stolen device isn't the orchestrator host. If it is, it can open sessions anywhere, with any prompt, at any time.

**Fix:** the client signs a **task grant** containing task id, host id, allowed device ids, expiry, max sessions and permission defaults. It goes into the orchestrator session's `SessionOpen`, and the host forwards it inside every child `SessionOpen`. Targets verify the client signature, membership and expiry.

### 3.4 History and `DeviceInfo` grow without bound and are fully replayed by every browser (scalability, cost)

The facts:
- `send_device_info` runs every 60 s and seals a `Direct` envelope to `Recipients::clients()`. The server appends it to `log` with `for_clients = 1`, and nothing ever deletes from `log` (`db.rs`).
- Each such envelope is roughly 5–6 KB: a 3,373 B composite signature, one ~1.2 KB X-Wing wrap, a ciphertext padded to 1 KiB, and the header.
- That is about 1,440 envelopes, or ~8 MB, per device per day. For 5 devices it is ~40 MB/day and over 1 GB/month.
- The client worker keeps `lastCursor` only in memory. Every page load therefore runs `Sync { after: 0 }`, which streams and then X-Wing-unwraps and ML-DSA-verifies **every** envelope in WASM.

Within weeks, opening the app will take minutes, and the hosted storage bill scales with idle time.

**Fix (short term):** stop storing `DeviceInfo`. Send it as an ephemeral, non-logged push, or store only the latest per device (a "replaceable" slot). Persist the decrypted state and the cursor in IndexedDB.

**Fix (real):** see §4.1.

### 3.5 Daemon restart orphans everything (reliability, UX)

These facts are acknowledged in ADR 0004 but their consequences are not:
- Agent processes are children of `voleryd` (`kill_on_drop`). Session crypto state (`Session` chains and keys) is only in memory, and so is the outbox.
- After a restart:
  - Messages for old sessions are dropped ("unknown session") and acked, so they are lost.
  - No `SessionEnd` is ever emitted.
  - The UI keeps those sessions in `working`/`idle` forever.
  - `pendingApprovals()` keeps showing their permission cards, and approving one does nothing.
- An auto-upgrade or a reboot equals data loss for in-flight work.

**Fix:** persist session state (see §4.5). On startup, emit `SessionEnd{reason:"daemon restarted"}` for every session found in the persisted index that can't be resumed.

### 3.6 "Allow for this session" approves the whole tool *kind* (security, UX)

`session_allow.insert(p.kind)`: approving `ls` with "Allow this kind for the session" auto-approves every later `execute`, including `rm -rf ~`. The UI label says "this kind", but most users will read it as "this command".

Claude Code scopes "don't ask again" to a command prefix or path pattern. The DESIGN's `deny = ["shell:rm -rf /*"]` rules and the `always` scope were never implemented.

**Fix:** session rules keyed by (kind, normalised command prefix or path glob), deny rules evaluated first, and a visible rule list per session.

### 3.7 The daemon event loop is serial on network round-trips (reliability)

`send_in` → `flush()` awaits a server reply for every envelope (with a 30 s timeout), and `on_push` awaits an `Ack` round-trip per envelope. All of this happens on the single loop that also handles permissions, agent events and fleet calls.

A slow server stalls every session and every approval on the device. Meanwhile unbounded mpsc channels (`Ev`, agent events, server push) grow without backpressure.

**Fix:**
- Use a dedicated writer task with a bounded queue, and pipeline sends with acks matched by `rid`.
- Batch acks.
- Make every channel bounded.

### 3.8 Unbounded, unauthenticated server work (DoS)

- `LinkOffer` is unauthenticated and inserts a row per request. Old rows are purged only on the next insert.
- `Enrol`, `GetRosterFor` and `FetchBackup` are unauthenticated.
- There are no rate limits anywhere, despite DESIGN §5.1.
- Every client and device connection uses `mpsc::unbounded_channel`.
- `Sync` reads the account log in a loop into an unbounded channel.
- `push_clients`/`push_all` iterate **every online connection on the server** for each message: O(total connections) per envelope, behind one global `Mutex<HashMap>`.
- The DB is one `Mutex<rusqlite::Connection>`, used with blocking calls inside async tasks.

This is fine for a 5-device self-host but not for a hosted multi-tenant service.

**Fix:** see §4.4.

### 3.9 The daemon binary is downloaded unsigned from the server

`install.sh` fetches `voleryd-$OS-$ARCH` from `${VOLERY_SERVER}/download/` and executes it. The whole E2EE model says "the server can't add a device or read content", yet the server (or anyone who can tamper with the download) can serve a backdoored daemon at enrolment and at every upgrade.

The detected Claude and Codex adapters run `npx -y @agentclientprotocol/...` with **no version pin**, which fetches whatever is latest on npm at session start.

The Dockerfile also only ships `voleryd-linux-x86_64`.

**Fix:**
- Sign release binaries (minisign or Sigstore) and embed or pin the public key in `install.sh`. Publish checksums in the repo.
- Pin adapter versions, preferably installed once, not via `npx -y`.
- Build multi-arch.

### 3.10 Forward-secrecy claim is weaker than documented

security.md says "a stolen device can't read past sessions it already rotated away from". In reality:
- Every epoch key is also wrapped to the device's **static** X-Wing key (DKK) in `Open`/`Rekey` envelopes.
- The server keeps those envelopes forever.
- DKK never rotates.

So anyone with the device's DKK plus the server's log can recover every epoch key. Rotation is also only count-based (every 1,000 envelopes). The DESIGN's rotation on participant change, on revocation and every 24 h is not implemented.

**Fix:** either drop the forward-secrecy claim (proportionate, given the owner's threat model), or rotate DKK periodically and stop wrapping to the device in stored envelopes.

### 3.11 Smaller defects

- **No timestamps anywhere.** Not in `Header`, not in `Payload`, not in `Push::Deliver`. The UI sets `lastActivity = Date.now()` at replay time, so after a reload every session looks "just active". A chat UI without message times is a readability regression.
- **The client UI reducer copies `items` on every envelope** (`[...prev.items]`). That is O(n²) over long sessions, there is no list virtualisation, and every session of the account is held in memory.
- **`orchestrate.rs` never removes entries from `children`** (a memory leak). `max_minutes` is checked only when a child starts, not enforced on running children. When the orchestrator session ends, its children are not cancelled; only the UI's "Stop everything" button sends cancels.
- **The fleet MCP helper processes one tool call at a time.** `fleet_wait` can block for up to 1,800 s, so parallel tool calls from the orchestrator are serialised. Whether agents' MCP tool timeouts tolerate a 30-minute call is not verified per agent.
- **Rekey race.** A client message sealed under the old epoch after the device has rekeyed and called `forget_old_keys()` is undecryptable and rejected with no recovery. There is also no "request resend" path for gaps (`OutOfOrder` is terminal for that sender in that session).
- **Every tool call auto-approved by policy still emits two signed envelopes** (`PermissionRequest` + `PermissionResolved`, with full raw args) into permanent history.
- **Code mismatches:** `ENROL_TTL` is 3,600 s against the DESIGN's 15 min. The `ciborium_to`/`ciborium_from` helpers in `config.rs` actually write JSON.
- **The approval timeout auto-denies after 30 minutes by default.** For overnight coding runs that silently fails the run. It should surface as "blocked, waiting for you" with a push notification, not as a denial.

---

## 4. Critique by area

Findings carry an ID, impact (H/M/L), effort (S/M/L) and **[CODE]** when they are needed for coding workflows.

### 4.1 Protocol and data model: history as an append-only crypto log — H / L / [CODE]

**What it is.**
- There is one account-wide log of envelopes.
- Each session is a sequence of envelopes per sender, linked by `seq` + `prev` hash.
- Streamed agent output is raw ACP deltas batched every 250 ms.
- The server can't index anything except `(account, for_clients, cursor)`.
- Clients rebuild state by replaying from the first envelope, and must do so in order because of the hash chains.

**Why it matters.**
- There is no "open session X and show the last 50 messages".
- There is no session list without replaying everything, and no deletion or retention per session.
- There is no compaction of token deltas into messages, and mobile is impossible.
- Search can only be built after a full replay.
- Hosted storage cost is proportional to tokens streamed plus idle device time.
- A single lost envelope permanently breaks that sender's chain in that session.

**What comparable tools do.**
- Happy stores per-session messages encrypted with a per-session key wrapped to the account key; the server stores the wrapped key and paginates (https://happy.engineering/docs/how-it-works).
- Zeron stores each chat as an append-only **Loro CRDT document** per chat, synced through Durable Objects (https://github.com/zeronsh/zeron/blob/main/ARCHITECTURE.md).
- Claude Remote Control stores the transcript server-side (no E2EE).
- OpenClaw explicitly does **not** replay events; clients refresh state after gaps (https://docs.openclaw.ai/concepts/architecture).
- ACP itself separates the live stream (`session/update`) from history (`session/load` replays on demand).

**Recommended change.**

1. **Split durable from ephemeral.**
   - *Live stream:* token deltas, tool progress, terminal output and presence go to whoever is subscribed right now. They are encrypted with the session key but **not stored**.
   - *Durable records:* the daemon (the authority for its session) writes compacted records at natural boundaries: user message, assistant message (final text), tool call with final status/output summary, permission decision, turn end. Each record carries `sent_at`, a record id and an index.
2. **A server-visible per-session index:**
   - opaque session id, account, device id
   - `created_at`, `updated_at` timestamps
   - record count, size
   - encrypted title/summary blob

   Then add pagination: `GetSessions(after)`, `GetRecords(session, before, limit)`. That is metadata the server already sees (who talks to whom, when), so it isn't a confidentiality regression under the stated threat model.
3. **Replace the per-sender hash chain with per-record signatures.** Use monotonic indexes assigned by the session authority (the device). Detect gaps by index and fetch missing records instead of failing.
4. **Persist a client cache in IndexedDB**, encrypted with the existing local wrap key, keyed by session and record. Store the cursor too, so reloads are incremental.
5. **Make device state a replaceable slot** (latest `DeviceInfo` per device), not log entries.
6. **Add per-session retention and delete.** Hosted plans need this anyway (DESIGN §14 promises "30-day history" on Free).

### 4.2 Crypto and trust model: proportionality and the shared root key — H / M

**What it is.**
- Every envelope, including each 250 ms stream batch, carries an Ed25519 + ML-DSA-65 composite signature (3,373 B). The server verifies every signature, and clients verify every signature on every replay.
- The ARK (signing key for the roster) and AKK/ASK are **shared by every browser** and **can never change** (`verify_successor` rejects `ark_pk` changes).
- Recovery is a 256-bit kit; linking is QR-like.

**Why it matters.**
- **PQ signatures don't defend against harvest-now-decrypt-later.**
  - Recorded traffic can be *decrypted* later by a quantum computer, which is why the PQ KEM (X-Wing) is right.
  - A signature, however, only needs to resist forgery *at verification time*. Today no one can forge Ed25519.
  - The owner states a malicious server isn't a realistic threat yet. The per-message ML-DSA is therefore paying ~3.4 KB plus CPU per chunk for protection against an adversary who doesn't exist yet, and who couldn't use it against already-verified history anyway.
  - PQ signatures *do* matter for long-lived trust anchors (roster, identity keys), because those must stay unforgeable for years.
- **A shared, immutable ARK is the weird part of this design.**
  - Any one compromised browser (malicious extension, stolen laptop, XSS via a future bug, or the acknowledged malicious-bundle case) obtains the permanent root of trust for the account.
  - Revoking that browser doesn't help: it still holds the ARK, can sign a new roster adding attacker devices, and endpoints will accept it, because the ARK is unchanged and the chain is valid.
  - The only remedy is a brand-new account.
  - It also makes **teams (M9) impossible** without a redesign: every member would be root.
  - Tailscale's Tailnet Lock, which the DESIGN cites, uses *per-node* signing keys and supports disablement/rotation with disablement secrets (https://tailscale.com/kb/1226/tailnet-lock).
- **Custom group scheme.** The custom wrap is fine (it is essentially HPKE with X-Wing). But "history readable by every client" plus "AKK not rotated on browser removal" means removing a browser is cosmetic for confidentiality (security.md admits this).
- **Features the E2EE choice blocks or complicates, and how others handle them:**

| Feature | Status |
|---|---|
| Server-side search | Impossible; client search only after full replay |
| Rich push notifications | Need encrypted Web Push payloads; not designed |
| Hosted/cloud orchestrator | Impossible unless the user enrols a hosted device |
| Team sharing | Blocked by the shared ARK |
| Server-generated session titles/summaries | Impossible |
| Web-bundle integrity | Unsolvable in browsers; Tauri later |

  None of these is fatal, but the DESIGN should state them as product costs of the "E2EE + PQ" requirement. Happier offers a server-side **plaintext mode** that clients can refuse with "require E2EE" (https://docs.happier.dev/security/encryption). That is a pragmatic precedent if the hosted product ever wants server-side features.

**Recommended changes.**
1. **Suite 0x02, "proportionate".**
   - Keep X-Wing for every key wrap.
   - Per-envelope/record signatures: Ed25519 only.
   - Long-lived keys (endpoint identity keys, roster, admin keys): composite Ed25519 + ML-DSA-65, with each endpoint's Ed25519 key certified by its composite identity in the roster.
   - This cuts ~3.3 KB per record and nearly all ML-DSA verify cost.
   - Optional: a composite signature over a per-session Merkle root or hash at each turn end, so history becomes PQ-authenticated in retrospect at near-zero cost.
2. **Replace the shared ARK with per-client admin keys.**
   - Each trusted client has its own composite signing key. The roster lists which keys are admins, and a roster change must be signed by an admin key listed in the *previous* version.
   - Revoking a client removes its admin right; it can't sign new rosters.
   - Add an optional 2-of-N or a "recovery key" admin for high-value accounts.
   - This is also the foundation for teams (roles per key).
3. **Implement AKK/ASK rotation on client revocation.** New sessions use the new AKK; old history stays readable by re-wrapping old session keys in the background (Happy's model).
4. **Narrow the honest claims in security.md** (forward secrecy, §3.10; "removal is immediate", which holds for access but not confidentiality).
5. **Design encrypted push now** (see §4.7). It is a top-3 UX feature for an approvals product.

### 4.3 Protocol details — M / S–M

- **Wire protocol is a bespoke CBOR request/response over one WebSocket.** That is fine, but:
  - there is no idempotency key on `Send` (envelope id uniqueness is never enforced by the server);
  - there is no protocol/version negotiation in `Hello` (DESIGN §8.4 says the server advertises min/max);
  - there are no server timestamps in `Deliver`.

  Add all three. OpenClaw requires idempotency keys on side-effecting methods (https://docs.openclaw.ai/concepts/architecture), and ACP v2 adds idempotency keys too (https://agentclientprotocol.com/rfds/updates).
- **There is no client→device request/response channel.** Everything is a session message or a `Direct` envelope stored in the log. Coding features (diffs, file reads, terminals, git ops, directory picker, agent capability probes) need an **ephemeral, E2EE device RPC**: `Kind::Rpc`, not logged, wrapped to the device, with the response wrapped to the requesting client only. See §5. **[CODE]**
- **Payloads are a closed enum mixing session, device and task concerns.** Version payloads (`schema` field) and reserve an "unknown payload" path so old UIs degrade gracefully when daemons add types.
- **ACP passthrough is good, but only half used.** The daemon drops these ACP features:
  - `available_commands_update` (slash commands)
  - `current_mode_update` / `session/set_mode`
  - `session/set_config_option` (model selection)
  - usage updates
  - image/resource content blocks in prompts (prompts are text-only)
  - `session/load`/`resume`/`list`/`close`
  - client `fs/*` and `terminal/*` capabilities

  These are exactly the knobs coding users expect (§4.5). **[CODE]**

### 4.4 Server design and hosted scalability — H (for the business) / L

**What it is.** One process with:
- one SQLite connection behind a `Mutex`, blocking calls in async handlers;
- in-memory presence and a roster cache, so it can't run more than one node;
- O(total online connections) fan-out per message, unbounded channels, no rate limits, no quotas, no metrics, no account/billing identity (accounts *are* rosters);
- envelope signature verification on the hot path.

**What comparable tools do.**
- Happier's relay "stores and forwards content it cannot read", self-host or hosted (https://github.com/happier-dev/happier).
- Paseo's relay is a separate Elixir service, opt-in, with Noise NK end to end (https://github.com/getpaseo/paseo-relay, https://paseo.sh/docs/security).
- Zeron uses one Durable Object per chat, device and registry, which naturally shards by account and object (https://github.com/zeronsh/zeron/blob/main/ARCHITECTURE.md).
- Tailscale's coordination server is "a shared drop box for public keys" with the data plane elsewhere (https://tailscale.com/blog/how-tailscale-works).

**Recommended change.**
- **Self-host:**
  - Keep a single binary with SQLite, but use a connection pool or a dedicated DB thread (`spawn_blocking`).
  - Index connections by account (`HashMap<Account, Vec<Conn>>`).
  - Bound every channel and drop slow consumers.
  - Add per-IP and per-account rate limits (tower-governor) and size/count quotas.
- **Hosted:**
  - Storage behind a trait with a Postgres implementation, plus blob storage for large records.
  - Presence/fan-out keyed by account: sticky routing of all of an account's sockets to one node (consistent hashing), or NATS/Redis pub-sub.
  - Per-account storage accounting and retention jobs.
  - A separate **account/billing identity** (email + passkey, or OIDC) distinct from crypto identity; ADR 0003 already anticipates this.
  - Metrics (Prometheus), structured audit of server-side actions, backups.
- **Drop server-side signature verification on the hot path**, or keep it but cheap (Ed25519 under suite 0x02). The server's job is authorisation (sender in roster, recipient in account), which needs only the authenticated socket identity plus roster membership.

### 4.5 Daemon design: lifecycle, persistence, ACP use, permissions — H / M–L / [CODE]

**What it is.**
- `voleryd` spawns **one ACP agent process per session** (`agent_task` → `Agent::spawn`), as a child of the daemon.
- It advertises no client capabilities, keeps everything in memory, and runs one event loop.
- Agents are detected by `which`.
- Claude and Codex go through `npx -y` adapters.

**Why it matters.**
- Coding agents run for hours, and people upgrade daemons and reboot laptops.
- A daemon that owns the agent PIDs and forgets everything on restart is the opposite of what comparable tools converged on:
  - **pohunek** runs each session in a `pohunek-sessiond` worker (systemd transient unit/launchd job) that owns the PTY. The same PID survives daemon restart and upgrade, and after a reboot the session is marked `lost` and resumed explicitly (https://github.com/zajca/pohunek).
  - **Open Walnut** keeps sessions alive across server restarts via per-host daemons (https://github.com/EvanZhang008/open-walnut).
  - **Claude Remote Control** supports `--continue`/`--session-id` resume and `--spawn worktree` (https://code.claude.com/docs/en/remote-control).
  - **ACP** has `session/load` (replay), `session/resume` (no replay, completed April 2026) and `session/list` (completed) (https://agentclientprotocol.com/protocol/overview, https://agentclientprotocol.com/rfds/updates).
- **One process per session** costs hundreds of MB and seconds of startup per session for Node adapters. ACP supports many sessions per connection.
- **The integration strategy has a fragility gradient.** Omnara abandoned terminal and session-file scraping of Claude Code because it was "unfeasible to maintain" (https://github.com/omnara-ai/omnara). ACP is a better bet than scraping, but Claude Code and Codex reach ACP only through adapters (`claude-agent-acp`, `codex-acp`; https://github.com/agentclientprotocol/claude-agent-acp, https://github.com/agentclientprotocol/codex-acp). Zeron and Vibe Kanban use **native drivers for the big two** (Claude `stream-json`/Agent SDK, `codex app-server`) plus ACP for the long tail. ACP-only is acceptable if adapters are pinned and an internal `AgentDriver` trait leaves room for native drivers later.

**Recommended changes.**
1. **A session supervisor separate from the network daemon.**
   - Run each agent (or one agent process per agent type hosting many ACP sessions) under a supervisor that survives `voleryd` restarts: a systemd transient unit or launchd job, or a small `voleryd-sessiond` with a Unix socket.
   - Persist to a local SQLite DB:
     - the session index (Volery session id, ACP session id, agent, cwd/workspace, state, last record index)
     - session keys (encrypted at rest)
     - the outbox
   - On restart, reattach. If the process is gone, call ACP `session/resume` (or `session/load`) when the agent advertises it. Otherwise mark the session `lost` and tell clients.
2. **Reuse agent processes.** One ACP connection per (agent, cwd/workspace), many sessions, with idle shutdown.
3. **Advertise ACP `terminal` (and optionally `fs`) capabilities.** Then commands run through the daemon, which gives the UI real live terminal output, a kill button and exit codes, plus policy checks at the point of execution rather than via the agent's self-reported `kind`. **[CODE]**
4. **Expose `session/set_mode`, `session/set_config_option` (model, effort), slash commands, image attachments and usage** in the UI. **[CODE]**
5. **Permissions:**
   - Rules: kind + command-prefix/path-glob, deny first, with scopes once/session/workspace/always.
   - A per-device append-only decision log (promised in DESIGN §9, not built).
   - Map to the agent's native modes where they exist (Claude Code `default`/`acceptEdits`/`plan`/`bypassPermissions` via ACP modes).
   - Waiting for approval should be a **state** with a push, not a 30-minute timer to deny.
6. **Pin adapter versions** and install them once (`voleryd agents install claude-code`). Don't let `npx -y` fetch latest at every session start.
7. **Detect "agent installed but not logged in"** at detection time (ACP `auth/status`, completed Dec 2026 per the ACP updates page) and show it on the device card.

### 4.6 Orchestrator design — H / M

**What it is.**
- One global `orchestrator_host` device.
- The orchestrator is any ACP agent on that host, given a stdio MCP server (`voleryd fleet-mcp`) that tunnels to the daemon.
- Tools: list/start/send/wait/read/cancel. `fleet_ask_user` and `fleet_notes_*` are designed but not built, and notes live in browser `localStorage`, so they don't sync.
- The host can't delegate to itself ("do this work directly").
- Child transcripts are flattened to text with "untrusted data" fences.

**Why it matters / what's weird.**
- **It reintroduces the always-on central machine.** If the home server is off, tasks don't work. That is exactly the owner's complaint about today's SSH box. The difference is that it holds no SSH keys, which is real progress, but the availability problem is unchanged.
- **"Any model/vendor" is indirect.** You get whatever model the installed agent on the host uses. A user who wants "GPT-5 orchestrating Claude Code on three boxes" must install Codex on the host. The built-in BYO-key orchestrator (M7) is the feature that actually delivers "any model". It is also *simpler* and *safer*: a small tool loop owned by the daemon, with no MCP bridge, no socket and no general-purpose coding agent with shell access sitting in the orchestrator seat.
- **The orchestrator is itself a full coding agent with shell access on the host**, and it reads untrusted output from devices. The "untrusted data" fences are good hygiene but not a control. Its own permission requests do go through approvals, but the default policy auto-allows `read`/`search`/`think` on the host.
- **Authority binding** is covered in §3.3, and the socket auth in §3.2.
- **Comparable tools:** Paseo (`/paseo-handoff`, `/paseo-committee`), amux (shared task board with atomic claiming and agent-to-agent messages), codex-orchestrator (MCP with project boards and a "Git Director"), and Happier (sessions can call other agents as subagents) all expose orchestration as MCP tools over a control plane (https://github.com/getpaseo/paseo, https://github.com/mixpeek/amux, https://github.com/christianreiss/codex-orchestrator, https://github.com/happier-dev/happier). None is truly multi-*device* plus E2EE plus model-agnostic, which is Volery's real niche, so it deserves the most care.

**Recommended changes.**
1. **Per-task orchestrator placement.**
   - Any device can be "orchestrator-capable" (a roster flag per device, not a global singleton).
   - The user picks one at task creation, defaulting to the most-available device.
   - Offer a **hosted "cloud device"** as a paid tier: a per-user microVM running `voleryd` with the built-in orchestrator, enrolled into the roster like any device and revocable like any device. This sells "always on" without breaking E2EE, because the user explicitly trusts that device. It is the analogue of Tailscale's paid features layered on a free model.
2. **Pull the built-in orchestrator (BYO key; Anthropic, OpenAI-compatible, OpenRouter, Ollama) forward from M7 to the next milestone.** Keep "ACP agent as orchestrator" as an option.
3. **Use signed task grants** (§3.3). Enforce `max_minutes` on running children, and cancel all children when the orchestrator session ends or the grant expires.
4. **Return structured results, not flattened text:** `fleet_wait` should return JSON with `{status, final_message, tool_summaries[], files_changed[], approvals_pending[]}`. Add `fleet_ask_user` and synced, encrypted notes (ASK-encrypted account data, not localStorage).
5. **Allow the host to be a worker too.** Self-delegation via a normal child session gives a uniform audit trail.
6. **Run the fleet tool server in-process** (daemon-owned MCP over a per-session inherited fd or capability token), so tool calls can run concurrently.

### 4.7 UI/UX and information architecture — M–H / M / [CODE]

**What exists.**
- Fleet (device cards), a Device page (sessions + new chat with a free-text folder), Approvals, Tasks (list/new/lanes) and Settings.
- Good typography and readable measure, Markdown sanitised with DOMPurify, permission cards, thought folding, plan rendering, and a lane view for tasks.

**Problems.**
- **The IA is device-first.** Users think in *work*: "the auth refactor", "why is the NAS full". Coding users think in *repos/branches*. Conductor, Vibe Kanban and Happier make the workspace or task the primary object, with the device/agent as an attribute (https://www.conductor.build/docs/, https://github.com/BloopAI/vibe-kanban).
  - Make the home page a unified **Inbox / Activity** feed: needs approval → waiting for reply → running → recently finished, across all devices.
  - Make sessions, tasks and workspaces first-class, with devices as a filter.
- **No timestamps** (§3.11), no unread state, no session titles beyond the first prompt, no rename, no archive.
- **No notifications.** An approvals product without push forces the user to keep a tab open. Claude Remote Control pushes "when actions required" and suppresses pushes while you're active at the terminal (https://code.claude.com/docs/en/remote-control). Happier deep-links a push into the exact session.
  - **Design:** the browser registers a Web Push subscription. The *device* encrypts a minimal notification ("NAS needs approval: `apt upgrade`") to the subscription's `p256dh` key per RFC 8291, and the server only relays it with its VAPID signature. The server never sees the content. Alternatively, send a contentless "wake" push and let the service worker fetch and decrypt.
- **Diff rendering is wrong:** all old lines as `-`, then all new lines as `+`, truncated at 200/400, boxed at 72ch. Use a real line diff (jsdiff, or diff2html for split/unified views), full width, with syntax highlighting. **[CODE]**
- **No virtualised message list.** Store items per session and render with TanStack Virtual. Lazy-load sessions (depends on §4.1).
- **No ⌘K command palette or keyboard flow**, both promised in DESIGN §11. No search, no message queue/steer UI, no model/mode picker, no attachments.
- **The folder picker is free text.** Back it with device RPC directory listing and recent workspaces.
- **The "Allow this kind for the session" copy** is misleading (§3.6).
- **Orchestrator lanes** are good. Add a compact per-device status strip (working / waiting approval / done / failed) and a final structured report card.

### 4.8 Ops, deployment and install — M / S–M

- **Unsigned binaries; unpinned `npx`** (§3.9).
- **The daemon runs as a user unit with `PATH` captured at install time.** That is pragmatic, but agents installed later via nvm/asdf won't be found. Document `voleryd doctor`, and re-detect agents on `SIGHUP` or periodically (today detection runs only at start).
- **No auto-update channel.** Add one with signature verification. That requires restart-safe sessions (§4.5).
- **The Docker image is x86_64-only for device downloads**, and the build-from-source path needs cmake + clang + wasm-bindgen pinned exactly. For self-hosters, publish prebuilt multi-arch images and binaries from CI. There is **no CI config in the repo** despite DESIGN §5.5/§12.
- **No backup/restore guidance beyond "copy the DB"**, no health/metrics endpoint beyond `/healthz`, and no log of server-side admin actions.
- **Plain `ws://` over Tailscale is documented** as an option. Good for the owner's homelab.

### 4.9 Testing — M / M

- **Strong:** crypto KATs (native and WASM), protocol tamper tests, roster rollback tests, a realistic multi-process e2e test with the mock agent and the fleet MCP.
- **Missing:**
  - Property tests for `DevicePolicy::restrict`, which would have caught §3.1.
  - Daemon restart/reconnect tests.
  - Outbox/at-least-once tests.
  - Server load tests (connections × accounts).
  - Fuzzing of `ClientFrame::decode`/`Envelope::from_cbor` (promised in DESIGN §12).
  - Any UI tests (no Vitest/Playwright, though both are promised).
  - Adapter conformance tests against real `claude-agent-acp`/`codex-acp`/`hermes acp` in CI (record/replay of ACP traffic).
  - Tests of large histories (performance regression for §3.4).
- **Add a "soak" test:** 5 devices × 24 h of simulated `DeviceInfo` + streaming, then measure browser cold-start. It would have shown §3.4 immediately.

---

## 5. Coding workflows: gap analysis and what it would take

### 5.1 What coding users expect (consensus across tools)

| Capability | Who does it (verified) | Volery today |
|---|---|---|
| Workspace = branch + **git worktree** per session/agent | Conductor, Vibe Kanban, Paseo, Happier, Zeron, pohunek `--branch`, Claude RC `--spawn worktree` | None. Free-text `cwd`; parallel sessions in one checkout collide |
| **Diff review panel** (vs base, including untracked), split/unified, **line comments sent back to the agent** | Vibe Kanban, Happier, Open Walnut, Conductor (Cmd+Shift+D), Paseo | Broken pseudo-diff of ACP tool diffs only; no repo-level diff |
| Commit / push / **open PR** with AI description; merge then archive the workspace | Conductor, Vibe Kanban, Happier | None |
| **Checks**: git status, CI, PR comments | Conductor "Checks" tab | None |
| **Terminal** per workspace (PTY, survives detach) | Happier, Paseo, Zeron (1 MB replay buffer), pohunek | None; ACP terminal capability not advertised |
| Setup/run scripts per repo, **dev server with port allocation**, **preview** | Conductor (`CONDUCTOR_PORT`), Vibe Kanban built-in browser, Paseo built-in browser, Zeron PreviewRoom | None |
| File browser/editor | Happier, Paseo, Zeron | None |
| Long-running sessions that survive restarts | pohunek, Open Walnut, Claude RC | No (§3.5) |
| Parallel agents on one machine | All of the above | Allowed (max 4 by default), but no isolation |
| Model/mode switching, slash commands, image paste, message queue/steer | Happier (queue/steer), Claude RC (model/effort from phone) | None |
| Per-session attribution without worktrees | Open Walnut reconstructs diffs from session history | None |
| Push notifications when blocked or done | Claude RC, Happier, AgentPulse | None |

Sources: https://www.conductor.build/docs/ · https://github.com/BloopAI/vibe-kanban · https://github.com/getpaseo/paseo · https://github.com/happier-dev/happier · https://github.com/zeronsh/zeron · https://github.com/zajca/pohunek · https://code.claude.com/docs/en/remote-control · https://github.com/EvanZhang008/open-walnut

**Distance:** large. Today Volery is a chat relay with approvals. Supporting coding needs three foundational changes plus a feature layer.

### 5.2 Foundations (prerequisites)

1. **History model (§4.1).** Diffs and terminal output are big. They must be on-demand or ephemeral, not shoved into a permanent, signed, replay-everything log.
2. **E2EE device RPC + live channels (§4.3).**
   - Request/response for `git.status`, `git.diff`, `fs.list`, `fs.read`, `workspace.create` and similar.
   - Stream channels for PTY output and dev-server logs.
   - All encrypted under a session/channel key wrapped to the device and the requesting client, not logged.
3. **Restart-safe session supervisor (§4.5).**

### 5.3 Feature layer (proposed design)

**Data model.**
- `Repo`: device, path, remote URL, default branch, setup/run/test commands. Stored encrypted under ASK, or read from `.volery.toml` in the repo.
- `Workspace`: repo, branch, worktree path, base commit, status, linked PR. The unit the UI lists.
- A `Session` belongs to a Workspace (or to a plain directory for sysadmin use; keep both).

**Daemon (owned by the daemon, not the agent).**
- `git worktree add` on workspace creation.
- `git diff --stat`/full diff against base, including untracked files (pohunek does this).
- Commit and push.
- `gh pr create` using the device's own `gh` auth, so no forge credentials ever touch Volery.
- Run configured scripts with `VOLERY_PORT` allocation.
- Archive (worktree remove) after merge.

**Review loop.** Line comments in the diff view become a structured prompt to the same session, with file:line anchors (Vibe Kanban, Happier, Open Walnut).

**Terminal.** PTY per workspace, owned by the supervisor, with a replay buffer, streamed over the live channel to xterm.js. The same machinery backs ACP `terminal/*`, so agent commands appear as real terminals.

**Previews.**
- Phase 1: show the port and, if the device is on the user's tailnet, link `http://device:port`. This is what amux and Open Walnut rely on, and it is the cheapest correct option for the owner.
- Phase 2: an E2EE HTTP tunnel through the relay (expensive; Zeron uses a dedicated PreviewRoom).

**Parallel agents.** One worktree each by default, a concurrency limit per device, and a board/kanban view of workspaces (Vibe Kanban).

**Checks.** Poll `gh pr checks`/`gh pr view --json` on the device and surface the results as workspace status.

**Orchestrator.** A coding task can fan out to N workspaces across devices, for example "implement on laptop, run the GPU test suite on the workstation". `fleet_start_session` gains `workspace`/`branch` parameters, and results include `files_changed` and the PR URL.

**Effort.** The foundations are L. The feature layer is L, spread over 2–3 milestones. Do worktrees + diff + terminal first: they are 80% of the perceived value.

---

## 6. Ranked recommendations

| # | Change | Impact | Effort | Coding? |
|---|---|---|---|---|
| 1 | **Stop storing `DeviceInfo` in history; persist client cache + cursor in IndexedDB.** Immediate relief for §3.4 | H | S | |
| 2 | **Fix `DevicePolicy::restrict`** (§3.1) and **narrow "allow for session"** to command/path rules (§3.6) | H | S | ✓ |
| 3 | **Fleet socket auth via capability token**, not argv session id (§3.2); **signed task grants** checked by target devices (§3.3) | H | S–M | |
| 4 | **New history model:** durable compacted records + ephemeral live stream, per-session index, pagination, retention, timestamps; drop strict per-sender hash chains (§4.1) | H | L | ✓ |
| 5 | **Restart-safe sessions:** supervisor, persisted session state/outbox, ACP `session/resume`/`load`, `SessionEnd` for orphans (§3.5, §4.5) | H | M–L | ✓ |
| 6 | **Crypto suite 0x02:** Ed25519 per record, composite PQ for identities/roster/turn checkpoints; **per-client admin keys replacing the shared immutable ARK**; AKK rotation on revocation (§4.2) | H | M | |
| 7 | **E2EE device RPC + live channels** (§4.3); then **Workspace/worktree model, real diff view with line comments, PTY terminal** (§5) | H | L | ✓ |
| 8 | **Encrypted Web Push** for approvals and "done" (§4.7); approvals wait instead of auto-denying | H | M | ✓ |
| 9 | **Built-in BYO-key orchestrator** pulled forward; **per-task orchestrator placement**; plan a **hosted "cloud device"** tier (§4.6) | H | M | |
| 10 | **Work-first IA:** unified inbox/activity, workspace/task-centric navigation, ⌘K, virtualised lists, mode/model picker, attachments (§4.7) | M–H | M | ✓ |
| 11 | **Signed releases, pinned adapters, multi-arch builds, CI** (§3.9, §4.8) | M | S–M | |
| 12 | **Daemon concurrency:** writer task, pipelined sends, bounded channels; **server:** per-account indexing, rate limits, quotas, `spawn_blocking`/pool (§3.7, §3.8, §4.4) | M (self-host) / H (hosted) | M | |
| 13 | **Reuse agent processes** (many ACP sessions per process); advertise ACP terminal/fs; expose slash commands and usage (§4.5) | M | M | ✓ |
| 14 | **Postgres + multi-node presence + billing identity** for hosted (§4.4) | H (business) | L | |
| 15 | **Tests:** policy property tests, restart/reconnect, soak/perf, fuzzing, Playwright, adapter record/replay (§4.9) | M | M | |
| 16 | **Docs truth pass** (§6.1) | L | S | |

### 6.1 Docs vs. code disagreements

| Doc says | Code does |
|---|---|
| DESIGN §5.1/§6.5: passkey sign-up | ADR 0003 superseded it (key-based auth). DESIGN's flow text still says passkey |
| DESIGN §5.4/§5.5: separate `fleet-mcp` and `mock-agent` crates | Both live inside `crates/daemon` |
| DESIGN §6.5: rotate epoch on join/leave, revocation, 24 h | Count-based only (1,000 envelopes) |
| DESIGN §6.5: "requesting a resend from the server store" on gaps | Not implemented; `OutOfOrder` is terminal |
| DESIGN §6.6: passkey PRF / passphrase unlock, auto-lock | Not implemented (non-extractable WebCrypto key only) |
| DESIGN §8.1: resume with last-acked cursor | Clients resume from an in-memory cursor; reload → full resync |
| DESIGN §8.2: envelope `kind` includes roster/ack/presence; `to: [ids] \| "account-clients"` | Kinds are msg/open/rekey/direct/policy; `Recipients{endpoints, clients}`; plus `wraps` (ADR 0003 documents this) |
| DESIGN §8.4: server advertises min/max version | Not implemented |
| DESIGN §9: `deny` patterns, `always` scope, per-device append-only decision log mirrored to the account | Not implemented (`Scope` is once/session; only `auto_allow_kinds`) |
| DESIGN §10.2: `fleet_ask_user`, `fleet_notes_get/set` (ASK-encrypted) | Not implemented; notes in browser localStorage (ADR 0004 acknowledges) |
| DESIGN §11: ⌘K palette, history search, virtualised lists, Web Push | Not implemented |
| DESIGN §5.1: rate limits | None |
| DESIGN §5.3/§12: musl static builds, CI, `docker compose` with two mock daemons, Playwright | No CI config; compose runs server + Caddy only |
| DESIGN §6.5: enrolment token 15 min | `ENROL_TTL = 3600` |
| security.md: devices deleting old keys protects past sessions | Weak (§3.10) |
| README: "Any agent: Claude Code, Codex, Hermes, OpenCode, Goose, Gemini CLI, OpenClaw" | Only the Claude adapter handshake and the mock were exercised (agents.md says so honestly; the README should too) |

---

## 7. Comparable products (researched 2026-12-15)

Most claims below come from each project's README or official docs. "Not verified" marks what I could not confirm from a primary source.

| Product | Architecture | Trust / crypto | Agent integration | Coding features | License / price |
|---|---|---|---|---|---|
| **Happier** (fork lineage of Happy) https://github.com/happier-dev/happier, https://docs.happier.dev/security/encryption | Relay (hosted or self-host) + daemon per machine + web/desktop/mobile apps; outbound connections | E2EE; keys created on device; recovery "secret key"; device approval or QR; server sees routing metadata; **optional plaintext server mode, refusable with "require E2EE"**. Primitives not documented (not verified) | ACP for any agent, CLI wrappers, Claude "unified terminal"; switch agent mid-session; MCP server | Diff review with line notes, stage/commit/push, PRs, worktrees, terminal, file editor, queue/steer, inbox, push deep-links | MIT, free |
| **Happy** https://github.com/slopus/happy, https://happy.engineering/docs/how-it-works | CLI wrapper + relay + native apps; push via Cloudflare Worker | QR pairing with one-time key; per-session key wrapped to account key, stored on server; NaCl primitives (partly verified) | Claude Code/Codex wrapper, local/remote mode switch | Basic | MIT |
| **Paseo** https://github.com/getpaseo/paseo, https://paseo.sh/docs/security | Local daemon (WebSocket API + MCP); Electron/Expo/CLI clients; direct (Tailscale/LAN) or opt-in relay | **Noise NK (X25519/ChaCha20-Poly1305)**; daemon key in QR/URL fragment; relay untrusted but sees metadata | Many CLIs; ACP not mentioned (not verified) | Parallel agents in worktrees, diff review, PRs, terminals, built-in browser, voice | Apache-2.0 |
| **Zeron** https://github.com/zeronsh/zeron | Rust engine daemon + native Rust UI; Cloudflare Durable Objects (ChatRoom/DeviceRoom/RegistryRoom/PreviewRoom); WebRTC terminals | No E2EE documented; WorkOS JWT; same-account devices fully trusted | Native drivers for Claude (stream-json) and Codex (app-server) + ACP harness for the rest | Worktrees, diffs (3 MiB cap), PTY with 1 MB replay, previews | MIT |
| **Omnara** https://github.com/omnara-ai/omnara | Pivoted from a Claude Code CLI wrapper ("unfeasible to maintain") to its own agent platform: REST + Postgres + stateless workers + `omnarad` on machines | No E2EE | Agent SDK-based; any OpenAI/Anthropic-compatible model | Sandboxes; Slack/GitHub integrations | Apache-2.0; cloud pay-as-you-go |
| **Claude Code Remote Control** https://code.claude.com/docs/en/remote-control | Local session, outbound HTTPS to Anthropic; web/mobile as a window; server mode `--spawn same-dir/worktree/session`, `--capacity 32` | **No E2EE**; transcript stored on Anthropic; short-lived scoped credentials; optional Trusted Devices | First-party only | Worktree spawn, forking, model/effort changes, push notifications with presence suppression | Proprietary; included in paid plans |
| **codex-orchestrator** https://github.com/christianreiss/codex-orchestrator | Node/Fastify/MySQL server + Svelte admin; Go wrapper `cxx` per host; Android app | Trusted server; libsodium secretbox at rest; passkey console; host keys hashed and IP-bound | Wraps Codex/Claude/Grok/Kimi CLIs; MCP bus, Git Director, subscription pooling | Boards, merge verdicts | GPL-3.0 |
| **AgentPulse** (jstuart0) https://github.com/jstuart0/agentpulse | Bun/Hono server + per-machine local relay; events via agent hooks | API keys, SSO via forward-auth; no E2EE | Claude Code/Codex hooks (launch+steer); others observe-only | Inbox, FTS search; no worktrees/diffs | MIT |
| **Mission Control** (builderz-labs) https://github.com/builderz-labs/mission-control | Next.js + SQLite; REST/MCP; live messaging via OpenClaw gateway | Cookies/API keys/roles; no E2EE | Varies by runtime | Task board with review gates; no worktrees | MIT |
| **Open Walnut** https://github.com/EvanZhang008/open-walnut | Local web app + per-host daemon deployed over SSH; iOS app via LAN/Tailscale/companion | Paired device tokens; no E2EE described | Claude Code stream-JSON; others | **Per-session diff reconstructed from session history** (no worktrees needed), line comments back to session | MIT |
| **pohunek** https://github.com/zajca/pohunek | Rust daemon per host, **no central server**; NetBird/Tailscale overlay; `sessiond` per session owns the PTY across daemon restarts | Overlay ACLs + owner-only perms; signed runtime packages | PTY-hosted CLIs with TOML state rules | `--branch` worktrees, `session diff` incl. untracked | MIT |
| **amux** (mixpeek) https://github.com/mixpeek/amux | Rust binary + SQLite + tmux; Tailscale-only remote; native Apple apps | Tailscale + token | Several CLIs in tmux panes | Task board with atomic claiming, agent messaging; no worktrees | MIT + Commons Clause; cloud $39–129/mo |
| **Conductor** https://www.conductor.build/docs/ | macOS app; worktree per workspace | Local; no E2EE | Bundles Claude Code/Codex | **Reference UX:** worktrees, diff, Checks tab, Create PR, setup scripts, `CONDUCTOR_PORT` run | Proprietary. Reported joining Meta, cloud shut down Nov 2026 (secondary press: https://unite.ai/conductor-joins-meta-and-will-shut-down-its-coding-agent-cloud; official announcement not verified) |
| **Vibe Kanban** https://github.com/BloopAI/vibe-kanban | Rust backend + local web UI; tunnels for remote | Local; no E2EE | Per-agent executors (Claude stream-json likely; ACP for Gemini/Qwen; not verified from source) | **Archetype:** kanban → worktree, diff with inline comments to agent, PRs, preview browser with devtools | Apache-2.0; company sunset Apr 2026 (https://vibekanban.com/blog/shutdown) |
| **OpenClaw** https://docs.openclaw.ai/concepts/architecture, https://docs.openclaw.ai/gateway/pairing | Gateway per host owns messaging channels; typed WS API; clients and nodes with declared commands; Tailscale/SSH for remote | TLS + pinning; **two-layer pairing** (device admission + capability approval), single-use 10-min bootstrap tokens, key-change re-approval | Speaks ACP (`openclaw acp` bridge) | n/a | MIT (widely reported; not verified from docs) |
| **Hermes Agent** https://github.com/NousResearch/hermes-agent | Python agent; one gateway for many chat platforms; web dashboard; Hermes Desktop (Electron/React preview); remote `hermes serve` | Deny-by-default allowlists, DM pairing codes, `/approve`; no E2EE | **Native ACP** (`hermes acp`) | No worktree/diff features found | MIT |
| **Tailscale / Headscale** https://tailscale.com/blog/how-tailscale-works, https://tailscale.com/kb/1226/tailnet-lock, https://tailscale.com/pricing, https://github.com/juanfont/headscale | Coordination server = public-key drop box; WireGuard mesh data plane; DERP relays blind | Private keys never leave nodes; Tailnet Lock: new nodes must be signed by trusted lock keys | n/a | n/a | Personal $0 (up to 6 users, unlimited devices); Standard $8 and Premium $18 per user/month. Headscale: BSD-3, single tailnet, independent of Tailscale Inc. |
| **Agent Client Protocol** https://agentclientprotocol.com/protocol/overview, https://agentclientprotocol.com/rfds/updates, https://agentclientprotocol.com/rfds/streamable-http-websocket-transport | JSON-RPC 2.0; stdio is the only standard transport | n/a | Native in Gemini CLI, Copilot CLI, Hermes, OpenCode, Kiro, Goose and others; Claude and Codex via `claude-agent-acp` and `codex-acp` adapters | `session/load`, `session/resume` and `session/list` completed; terminal/fs client methods; v2 in Preview (Nov 20, 2026) with idempotency keys and resume replay; **Streamable HTTP/WebSocket remote transport still Draft since Apr 22, 2026** | Open spec |

### Takeaways for Volery

- **Trust model.** Volery's "relay + E2EE + QR/secret pairing + session keys wrapped to an account key" matches Happy/Happier almost exactly. PQ and signed rosters are genuine additions.
  - Paseo shows a lighter alternative: Noise sessions directly between client and daemon.
  - pohunek, amux and Open Walnut show that for a *personal* fleet, an overlay network (Tailscale/Headscale, which the owner already likes) plus a direct daemon API is much simpler.
  - Consider offering **direct mode over the tailnet** as a first-class path (no relay storage, lower latency, previews for free), with the relay for everyone else.
- **Don't wait for remote ACP.** ACP's remote transport is still a draft, so Volery's own relay remains necessary. Keep ACP strictly on the device side.
- **Market churn.** Conductor (acquired, cloud shut), Vibe Kanban (sunset) and Omnara (pivot) show that tool-only startups in this space are fragile. The self-hostable open projects (Happier, Paseo, Zeron, pohunek) are the real competitive set.
- **Hosted pricing.** Volery's planned hosted free tier (3 devices, 30-day history) is stingier than Tailscale's free tier and than the free open relays. The paid value should be always-on capability (cloud device/orchestrator), push and reliability, not device counts.
- **Strategic question for the owner.** Before investing L-sized effort into coding features (§5) that Happier and Paseo already ship under MIT/Apache, decide whether Volery should:
  - (a) differentiate on fleet orchestration + sysadmin + PQ and integrate with or borrow from those projects; or
  - (b) compete head-on.

  I'd choose (a).

---

## 8. Proposed revised roadmap

**R0: Stop the bleeding (1–2 weeks)**
- `DeviceInfo` becomes ephemeral/latest-only; IndexedDB cache + cursor; timestamps in payloads and `Deliver`.
- Fix `DevicePolicy::restrict`; command/path-scoped session approvals; approvals "wait" instead of auto-deny (keep the timeout opt-in).
- Fleet socket capability token; children cancelled on orchestrator end; `max_minutes` enforced.
- Emit `SessionEnd` for orphaned sessions on daemon start; UI marks stale sessions.
- Signed release binaries; pinned adapters; CI with clippy/tests/WASM KATs.

**R1: Foundations (4–6 weeks)**
- History model v2: durable compacted records, ephemeral live stream, session index, pagination, retention.
- Crypto suite 0x02 (Ed25519 per record, composite for identities/roster/checkpoints) and per-client admin keys; AKK rotation on revocation.
- Session supervisor + persisted daemon state + ACP `session/resume`/`load`; agent process reuse.
- E2EE device RPC + live channels.
- Daemon writer task / bounded channels; server per-account indexing, rate limits, quotas.

**R2: Daily-driver UX (3–4 weeks)**
- Encrypted Web Push; unified inbox/activity home; ⌘K; virtualised chat; mode/model/slash commands; attachments; search over the local cache.
- Signed task grants; built-in BYO-key orchestrator; per-task orchestrator placement; structured `fleet_wait`; `fleet_ask_user`; synced encrypted notes.

**R3: Coding workflows (6–8 weeks)**
- Repo/Workspace model with worktrees; real diff view with line comments → agent; PTY terminal (ACP terminal capability); git commit/push/PR via device `gh`; checks; setup/run scripts with port allocation; tailnet preview links; workspace board for parallel agents; orchestrator coding fan-out.

**R4: Hosted (in parallel with R3 once R1 lands)**
- Postgres + blob storage, multi-node presence, billing identity, plans/quotas, backups, status page, metrics.
- Hosted "cloud device" (always-on orchestrator) as the flagship paid feature.

**R5: Apps and teams**
- Tauri desktop/mobile with native push and verified bundles; teams on top of per-client admin keys with roles.

Notes on sequencing:
- **R0 before anything else.** Its items are small and some are security fixes.
- **R1's history model and supervisor gate both coding and hosted.** Don't build coding UI on the current log.
- **Revisit the "compete with Happier/Paseo on coding" question before R3** (§7 takeaways).

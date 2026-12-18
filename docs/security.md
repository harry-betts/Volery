# Security

What Volery protects and where its protection ends. To report a vulnerability, see [SECURITY.md](../SECURITY.md).

## The short version

- **Your server can't read your chats.** Prompts, replies, approvals, device policies, notes and device names are encrypted in your browser or on your machine. Only your browsers and machines hold keys.
- **Your server can't forge messages, approvals or devices.** Everything is signed by the sender.
- **A hacked server** can see metadata and could serve a tampered web app that steals keys. See [what Volery can't protect against](#what-volery-cant-protect-against).
- **Agents ask before running commands or editing files**, unless your device policy says otherwise. Reading and searching are allowed by default, and chats that are part of a task only ask about actions that look dangerous.
- **Anyone with your recovery key can take over your account and read your history.** Store it offline.
- **Encryption and signatures are post-quantum.** Each combines a classical and a post-quantum algorithm.

## What protects what

### Encryption

Every chat has its own key, wrapped separately for each browser and machine allowed to read it. Machines switch to a new key after every agent turn (see [Forward secrecy](#forward-secrecy-on-machines)).

### Signatures and the device list

Your account has a signed list of its browsers and machines, the *roster*.

- Only an admin browser or your recovery key can change it.
- Browsers, machines and the server all check the signature.
- Each version is hash-chained to the previous one, so it can't be rolled back and removals are permanent.
- Every message is signed, and messages from senders not on the list are refused.

### Safety codes

A safety code is a short fingerprint of a browser's or machine's keys. Install and link codes contain a secret that never goes to the server, and the joining machine or browser proves it knows it. Compare the safety codes on both screens before you approve.

### Approvals and device policy

Agents run with the permissions of the user that runs `voleryd`.

**Approvals:**

- Only a person's browser can answer. Machines, the orchestrator and the server can't.
- **Allow for this chat** covers that exact command or file path.
- An unanswered request is denied after a timeout (30 minutes by default).

**Device policy** is signed by an admin browser and decides, per machine:

- which agents may run, and in which folders
- how many chats can run at once
- whether the orchestrator may start chats
- whether requests are asked, allowed or denied, separately for your chats and the orchestrator's
- which kinds of request are always allowed (by default: reading, searching and thinking)

"Deny without asking" overrides any earlier "allow for this chat". The always-allowed kinds are still allowed. Commands that look dangerous (see below) are asked about even when **Run commands** is always allowed.

**Read-only chats, tasks and scheduled checks** start the agent in its own read-only or plan mode, refuse to start if it has none, and deny every request to edit, run, delete or move. A task's read-only flag is part of what your browser signs in the grant. Read-only still depends on the agent asking before it acts, so it isn't a sandbox. A device on an older `voleryd` doesn't enforce it, and the app doesn't offer it there.

For chats started by a task, "ask" means "ask about what looks dangerous" unless you choose **Ask me about everything**. The device decides from the command or path, using a list (`crates/daemon/src/danger.rs`). **It catches mistakes. It isn't a sandbox, and a determined agent can write a command the list doesn't recognise.**

**Local policy:** a `policy.local.json` on the machine can tighten the account policy but never loosen it. If the two disagree completely, nothing is allowed.

**Task grants:** when you start a task, your browser signs which machines it may use and until when. Each machine checks the grant itself.

### Admins and members

- **Admins** can do everything, including manage browsers, machines and policies, delete history, open terminals, and run git and shell actions on machines.
- **Members** can chat, use workspaces and answer agent requests. They can't do the admin-only things above or change how long history is kept.

### Removing a browser or machine

- It is disconnected immediately and can't sign in again. Machines ignore its messages.
- Removing a **browser** also replaces the account keys, so it can't read anything new, including in chats that were already open.
- A removed **machine** ends its chats, deletes its keys and exits. One that was off when it was removed does the same as soon as it starts: it reads the signed device list from the server (which hands that over without signing in), checks it like any other, and leaves if it was removed. A hacked one won't, but the rest of the account ignores it.
- A removed **browser** forgets its keys and saved history as soon as it sees the signed list that removes it.

## What Volery can't protect against

- **A hacked browser or machine.** Malware there sees what that browser or machine sees. Remove it from your account.
- **A tampered web app.** The web app comes from your server, so a malicious operator could serve one that steals keys. A strict Content-Security-Policy and comparing checksums with your own build reduce this. The [desktop and iOS apps](apps.md) have the interface built in and never load code from the server. Their published builds aren't code-signed yet.
- **Metadata.** The server sees which browsers and machines talk, when, roughly how much (messages are padded to fixed sizes), how many browsers, machines and chats you have, which machine each chat is on, and your IP addresses.
- **Push notifications are not post-quantum.** Web Push only supports P-256. Notifications are end-to-end encrypted and contain only a short line, such as the machine's name and the command waiting for approval.
- **Agents do what you allow.** An approved or auto-allowed command runs with the user's permissions. Prompt injection in agent output can't approve anything or exceed a grant, but it can try to talk *you* into approving.
- **Members can act on your machines and read your history.** They can approve agent requests, including commands and edits, on any machine in the account, and they hold the account keys. Only add people you'd trust with both.
- **Any admin can change the device list.** Requiring several admins to agree is planned.
- **Account keys read all history.** Anyone with your recovery key, or the account keys from one of your browsers, can read it.
- **Deleting history relies on the server.** A malicious server could keep the encrypted copy. It still couldn't read it without your keys.
- **A removed browser keeps what it already had**, including the keys to history from before its removal.
- **Agents can read `voleryd`'s keys.** They run as the same user as `voleryd`. Use a [dedicated user](devices.md#run-agents-under-a-separate-user) if that matters.
- **The first install trusts its download source.** The checksums come from the same place as the program: your server, or GitHub. For later updates, see [Releases](#releases).
- **Keys in the browser are only protected by a non-exportable key.** That doesn't stop malware in the browser. Passkey unlock is planned.
- **No independent audit yet.** Get one before relying on Volery for anything high-stakes.

## Good habits

- Keep the recovery key offline, and not on machines Volery controls.
- Compare safety codes every time you add a machine or link a browser.
- Remove lost or unused browsers and machines.
- Run agents as a [dedicated user](devices.md#run-agents-under-a-separate-user).
- Leave device policies on "ask" unless you have a reason to loosen them.
- Only add members you'd let approve commands on your machines.
- Keep your server up to date.

## Technical details

The design is in [DESIGN.md](../DESIGN.md) (§5 trust and cryptography, §13 threat model). Decisions are in [docs/decisions](decisions/), especially [0001](decisions/0001-crypto-libraries.md) (crypto libraries) and [0006](decisions/0006-r1-protocol-v2.md) (protocol v2).

### Algorithms

| Purpose | Algorithm | Library |
|---|---|---|
| Key exchange (wrapping keys) | X-Wing (X25519 + ML-KEM-768), draft-connolly-cfrg-xwing-kem-11 | Our own ~100 lines (`crates/crypto/src/xwing.rs`) over `libcrux-ml-kem` and `x25519-dalek` |
| Signatures | Composite Ed25519 + ML-DSA-65; both halves must verify | `ed25519-dalek` (`verify_strict`), `libcrux-ml-dsa` |
| Encryption | XChaCha20-Poly1305, header as associated data | RustCrypto `chacha20poly1305` |
| Hashing, key derivation | SHA-2, SHA-3, HKDF-SHA-512, HMAC | RustCrypto |
| Transport | TLS with hybrid X25519MLKEM768 key exchange | `rustls` with `aws-lc-rs` on machines; browsers use it when the browser and your HTTPS proxy support it |
| Push notifications | RFC 8291 (P-256 ECDH, AES-128-GCM), VAPID (RFC 8292) | `aws-lc-rs` |

The same Rust code runs on machines, on the server and, as WebAssembly, in the browser. `libcrux`'s ML-KEM is formally verified; ML-DSA's arithmetic is partly verified. The composite signature is modelled on the IETF LAMPS drafts but isn't byte-compatible with them. All of the above is suite id `0x01`; different algorithms would be a new suite.

### Keys

- **Endpoint keys.** Every browser and machine has a composite signing key and an X-Wing key.
- **No shared root key.** Each admin browser signs device-list changes with its own key.
- **Recovery key.** The kit derives two keys offline: a *recovery signer*, listed in the device list, which can sign a new version of it, and a *recovery KEM key*, to which the account's key backup is sealed. Any browser can re-seal the backup after a key change; only the kit can open it.
- **Account keys.** All browsers share an account KEM key (AKK) and an account storage key (ASK). Removing a browser rotates both: the removing browser publishes the new device list and sends the new keys to each remaining browser, wrapped to that browser's own key (never to the old account key). Old AKKs are kept for old history.

### Device list (roster)

- Version 1 is signed by the account's first browser and contains it and the recovery entry. The **account fingerprint** is a digest of that version. Install and link codes carry it, and machines verify the whole chain from it.
- Version N+1 must be signed by an unrevoked admin, or the recovery entry, listed in version N. Revocation is permanent.
- The recovery key can be replaced, but only by the current recovery key: it retires itself and names its successor in one version, and the account keys rotate in the same step. An admin browser can't add or swap a recovery entry.
- Browsers and machines remember the newest version they accepted and refuse any chain that doesn't extend it, including a fork signed by a since-removed admin.
- Policies are accepted only from admin browsers. Task grants may come from any browser.

### Messages (envelopes)

- Every envelope is signed by its sender. The server checks the signature against the device list before storing or forwarding, and so does every recipient.
- The header is signed and authenticated but not encrypted. It holds the protocol version, suite, a unique id, the account, sender, recipients, chat id, key epoch, message kind, slot name and a timestamp.
- The payload is padded to 256 B, 1 KiB, 4 KiB, 16 KiB or 64 KiB (then multiples of 64 KiB) before encryption.
- **Replays:** the server refuses a repeated envelope id. Machines also keep the ids of messages that do something (open a chat, send a prompt, answer an approval, run a command) on disk and refuse them if they come again or are too old, so a server can't replay them.
- **Ordering:** the server orders messages within a chat. A malicious server could withhold or reorder them, but not alter or forge them. Recipients notice gaps by index and fetch what's missing.
- Only a chat's opener and its machine may hand out new chat keys, and a chat has exactly one opening.

### Forward secrecy on machines

- A chat's first key is wrapped to the account key and to the machine. The machine makes a new key after every agent turn (and after 1000 messages in one turn), wraps it only to the account key (and to the orchestrator's host, for orchestrated chats), and forgets keys older than the previous turn.
- So a stolen machine key plus the server's database reveals each chat's first turn on that machine. The machine's saved state adds the current and previous turn of open chats. Other past turns stay protected.
- Browsers keep every key.
- Streaming updates are encrypted with the chat's current key and never stored. Remote commands from a browser to a machine, and the replies, aren't stored either; a reply goes only to the browser that asked.

### Enrolment and linking

- An install command carries the server URL, a one-time token, the account fingerprint, an optional release-key fingerprint and a pairing secret. The secret never reaches the server. The machine sends a MAC over its public keys made with that secret, so a server that swaps in its own keys fails the check.
- Linking a browser works the same way, with a link code.
- Install and link codes expire after 15 minutes. Link offers are rate-limited per IPv4 address or IPv6 /64.

### Releases

- Releases can ship a `SHA256SUMS` signed with an offline post-quantum release key (`volery-release`, Ed25519 + ML-DSA-65).
- If your server publishes its release key (`VOLERY_RELEASE_PUBKEY`), machines pin it from their install code and refuse any update whose checksums that key didn't sign, including when you re-run the installer.
- A machine without a pinned key downloads updates from Volery's GitHub releases over HTTPS and checks the checksums published there, so **it trusts GitHub and whoever can publish Volery releases**. By default it takes newer patch releases in its server's series (0.1.x for a 0.1 server) without anyone updating the server; "When I update my server" turns that off.
- The server only names the version. A machine never installs an older one, and rolls back a version that crashes or can't connect.
- A shell or PowerShell script can't verify ML-DSA, so the first install is only checked against checksums from the download source. You can check a release yourself with `volery-release verify <public key> SHA256SUMS`.
- npm-based agent adapters are pinned to known versions but not verified beyond npm.

### On the machine

- `voleryd` and its helper `sessiond` talk over local connections only their own user can open: a Unix socket with mode `0600` on Linux and macOS, and on Windows a named pipe that refuses remote clients and is open only to its creator and SYSTEM.
- The socket has no further password: anything already running as `voleryd`'s user can use it (and could read `voleryd`'s keys anyway).
- The orchestrator agent reaches its fleet tools with a per-chat secret passed in its environment.
- Device output given to the orchestrator is labelled as untrusted data. Agent Markdown is sanitised before the browser shows it.

### In the browser

- Keys and device notes are encrypted with a non-extractable WebCrypto key, which browsers only offer on secure pages (HTTPS or `localhost`).
- The server sends a strict Content-Security-Policy itself (the same as `deploy/Caddyfile`): scripts only from its own origin, no inline scripts, no third-party origins, no framing.
- Compare `dist/ui.SHA256SUMS` with a build of your own to check the web app you're served.

### Server limits

- A connection that hasn't signed in may send only about 2 MB in all (counted beneath the WebSocket layer, so the server never holds a larger message for a stranger), and each network address may have only a few of them waiting. Connections are rate-limited from before sign-in and capped per browser or machine. Clients that can't keep up are disconnected.
- `VOLERY_QUOTA_MB` sets an optional storage quota per account.
- Behind a reverse proxy on the same machine (or on a private address, with `VOLERY_TRUSTED_PROXY=1`), the server uses the last `X-Forwarded-For` entry and ignores earlier ones, which the client controls. For public servers, also rate-limit new connections per IP at the proxy.

### Tests

`cargo test --workspace` runs known-answer tests for X-Wing (the draft's vectors), ML-DSA-65 (NIST ACVP) and Ed25519 (RFC 8032), tamper tests for envelopes and the device list, a server protocol test, and a whole-system test with real daemons. `scripts/wasm-kat.sh` runs the same vectors inside WebAssembly.

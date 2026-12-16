# Security

This page explains how Volery keeps your agents, chats and machines safe, and where its protection ends. The first sections are for everyone. [Technical details](#technical-details) at the end are for people who want the algorithms and the protocol.

To report a vulnerability, see [SECURITY.md](../SECURITY.md).

## The short version

- **Your server can't read your chats.** Prompts, agent replies, approvals, device policies, notes and device names are encrypted before they leave your browser or machine. The server stores and forwards data it can't read.
- **Your browsers hold the keys.** The server never has them. Each browser and each machine has its own keys.
- **The server can't pretend to be you.** Everything is signed by the browser or machine that sent it. The server can't forge a message, an approval or a new device.
- **If your server is hacked,** the attacker still can't read your chats or add a device. They can see *metadata* (who talks to whom, when, and roughly how much), and they could serve a tampered web app that steals keys from the browser loading it. See [what Volery can't protect against](#what-volery-cant-protect-against).
- **Agents ask before running commands or editing files**, unless your device policy says otherwise. You answer in the browser. (Reading and searching are allowed by default, and chats that are part of a task only ask about actions that look dangerous.)
- **Keep your recovery key safe.** It's the one thing that can restore your account if you lose every browser. Anyone who has it can take over the account and read your history. Store it offline, like a master password.
- **It's built for the long term.** The encryption and signatures are *post-quantum*: they combine a well-tested classical algorithm with a new one designed to resist future quantum computers. An attacker would have to break both.

## What protects what

### Encryption

Every chat has its own key. That key is encrypted ("wrapped") separately for each browser and machine allowed to read the chat. Only they can unwrap it. Machines switch to a fresh key after every agent turn and throw old keys away (see [Forward secrecy](#forward-secrecy-on-machines) for exactly what that buys you).

### Signatures and the device list

Your account has a signed list of its browsers and machines. Internally it's called the *roster*. It decides who is in the account.

- Only an **admin browser** (or your recovery key) can change the list.
- Everyone checks the signature: your browsers, your machines and the server. So the server can't slip in a device of its own.
- Each new version of the list is linked to the one before it (a *hash chain*). Nobody can quietly roll it back to an older version, and a removed browser or machine stays removed.
- Every message carries the sender's signature, checked against this list. Messages from anyone not on it are refused.

### Safety codes

A *safety code* is a short fingerprint of a browser's or machine's keys.

- **Adding a machine:** the install command contains a one-time secret that never goes to the server. The machine proves it knows the secret, and the terminal shows its safety code. Check that it matches the one in your browser before you approve.
- **Linking a new browser:** the link code works the same way. Before you approve, your browser shows the safety code of the browser asking to join. Check it against that browser's screen.

If the codes match, you're talking to the machine or browser you expect, not something in the middle.

### Approvals and device policy

Agents run on your machines with the permissions of the user that runs `voleryd`. Two things limit what they do:

- **Approvals.** When an agent wants to run a command or edit a file, it asks. You see the request in your browser and allow or deny it.
  - Only a person's browser can answer. Machines, the orchestrator (the agent that coordinates other agents) and the server can't.
  - "Allow for this session" covers that exact command or file path, not every command of that kind.
  - An unanswered request is denied after a timeout (30 minutes unless your policy changes it).
- **Device policy.** Each machine has a policy, set by an admin browser and signed. It decides:
  - which agents may run, and in which folders;
  - how many chats can run at once;
  - whether the orchestrator may start chats on this machine;
  - what happens to agent requests: ask a person, allow without asking, or deny without asking (separately for chats you start and chats the orchestrator starts);
  - which kinds of request are always allowed. By default that's reading, searching and thinking.

  For chats started by a task, "ask" means "ask about what looks dangerous" unless you choose **Ask me about everything**. What looks dangerous is decided on the device from the command or path, by a list (`crates/daemon/src/danger.rs`). It is there to catch mistakes; it isn't a sandbox, and a determined agent can write a command no list recognises.

  "Deny without asking" overrides any earlier "allow for this session". The kinds on the always-allowed list are still allowed.
- **Local policy.** The machine's owner can add a local file, `policy.local.json`, that only tightens the account policy, never loosens it. If the two disagree completely, the result is "nothing allowed", never "everything allowed".
- **Orchestrated work.** When you start a task for the orchestrator, your browser signs which machines it may use and until when. Each machine checks that grant itself, so the orchestrator can't widen it.

### Admins and members

Each browser is an **admin** or a **member**.

- **Admins** can do everything: add and remove browsers and machines, change policies and how long history is kept, delete chat history, open terminals, and run git and shell actions on machines.
- **Members** can chat, use workspaces and answer agent requests. They can't change browsers, machines, policies or how long history is kept, delete chat history, open terminals, or run git and shell actions directly.

### Removing a browser or machine

- A removed browser or machine is disconnected right away and can't sign in again. Every machine ignores its messages.
- Removing a **browser** also replaces the account keys. The remaining browsers get the new keys, each encrypted to its own key. The removed browser can't read anything new, including chats that were already open.
- Removing a **machine** stops it: when it sees it was removed, it ends its chats, deletes its keys and exits. (A machine that is hacked or offline won't do this itself, but the rest of the account ignores it either way.)

## What Volery can't protect against

No system protects everything. These are the limits you should know about.

- **A hacked browser or machine.** Volery protects data in transit and on the server. Malware on one of your browsers or machines can see what that browser or machine sees. Remove it from your account as soon as you suspect it.
- **The web app comes from your server.** A malicious server operator could serve a modified web app and steal keys from the browser that loads it. Every end-to-end encrypted web app has this limit. Volery reduces it with a strict security policy (scripts only from your server, no inline scripts, no third-party sites, no framing). Self-hosting, or comparing the published checksums with your own build, helps further. Signed desktop and mobile apps are the full fix; they're planned.
- **Metadata.** The server can see which browsers and machines talk, when, and roughly how much data moves. Message sizes are padded to a few fixed sizes to blur this, but not hide it. It also sees how many browsers and machines you have (not their names), how many chats exist and on which machine, and your IP addresses.
- **Push notifications are not post-quantum.** The Web Push standard only supports classical cryptography (P-256). Notifications are still end-to-end encrypted: the server and the push service (such as Google's or Mozilla's) can't read them. They contain only a short line, such as the machine's name and the command waiting for approval. Everything else stays in the post-quantum channel.
- **Agents do what you allow.** If you approve a command, or your policy allows it without asking, the agent runs it with the user's permissions. Approvals are only as careful as the person answering them. Agent output can contain prompt injection (text that tries to steer the next agent). It can't approve anything or exceed a grant, but it can try to talk *you* into it.
- **Members can approve agent requests.** A member can answer agent requests on any machine in the account, just like an admin. That includes letting an agent run commands and edit files there. So in practice a member can act on your machines with the agent's permissions. Members also hold the account keys, so they can read the whole account's history. Add only people you'd trust with both.
- **Admins are equal.** Any admin browser can change the device list. Requiring several admins to agree is planned for teams.
- **Your history is readable with your account keys.** That's by design, so you can open your chats from any of your browsers. Anyone with your recovery key, or with the account keys from one of your browsers, can read your history.
- **Deleting history relies on the server.** When you delete a chat or set how long history is kept, your server deletes the encrypted data. A malicious server could keep a copy (it still couldn't read it without your keys).
- **A removed browser keeps what it already had.** Replacing the keys protects everything after the removal. History from before it stays readable to whoever holds the old keys.
- **Processes running as the same user are trusted.** On a machine, agents run as the same user as `voleryd`, so they can read its keys and your files. Run `voleryd` as a dedicated user if that matters to you.
- **The first install trusts where it downloads from.** The installer checks `voleryd` against checksums, but it gets them from the same place as the program: your server, or GitHub for platforms your server has no build for. How later updates are checked depends on whether your server publishes a release key (see [Releases](#releases)).
- **The browser's local key protection is basic.** Keys stored in the browser are protected by a key the browser won't export. That stops casual copying, not malware in the browser. Unlocking with a passkey is planned.
- **No independent audit yet.** The cryptography hasn't been audited by a third party. Get an audit before relying on Volery for anything high-stakes.

## Good habits

- **Keep the recovery key offline.** Print it or store it in a password manager. Don't keep it on the machines Volery controls.
- **Compare safety codes** every time you add a machine or link a browser.
- **Remove what you don't use.** Remove lost or old browsers and machines right away. Removing a browser replaces the account keys.
- **Run agents as a dedicated user.** Then an agent can't read your own files or `voleryd`'s keys. [Devices](devices.md#run-agents-under-a-separate-user) shows how.
- **Start strict.** Leave the device policy on "ask" and loosen it per machine only where you're comfortable.
- **Use HTTPS.** Browsers only allow the key storage Volery relies on over HTTPS (or `localhost`). Use a publicly trusted certificate or a Tailscale one, not plain `http://`. Machines only trust the public certificate authorities built into `voleryd`, so a private certificate authority works for browsers but not for machines. See [self-hosting.md](self-hosting.md).
- **Make members admins only when needed,** and add members only if you'd let them approve commands on your machines.
- **Keep Volery up to date.** Update your server and your machines follow it.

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

The same Rust code runs on machines, on the server and, compiled to WebAssembly, in the browser. `libcrux`'s ML-KEM is formally verified; ML-DSA's arithmetic is partly verified. The composite signature is modelled on the IETF LAMPS composite-signature drafts but isn't byte-compatible with them. Suite id `0x01` covers all of the above; a change of algorithms would be a new suite, never an in-place change.

### Keys

- **Endpoint keys.** Every browser and machine has a composite signing key and an X-Wing key. It signs everything it sends with the one signing key.
- **No shared root key.** Each admin browser signs device-list changes with its own key.
- **Recovery key.** The recovery kit derives two keys offline: a *recovery signer*, listed in the device list, which can sign a new version of the list (to add a browser after you lost them all), and a *recovery KEM key*, to which the account's key backup is sealed. Any browser can re-seal the backup after a key change; only the kit can open it, so a removed browser can't read the new keys from it.
- **Account keys.** All browsers share an account KEM key (AKK) and an account storage key (ASK) to read history and account data. Removing a browser rotates both: the removing browser makes new ones, publishes the new device list, and sends the new keys to each remaining browser, wrapped to that browser's own key (never to the old account key). Old AKKs are kept so old history stays readable.

### Device list (roster)

- Version 1 is signed by the account's first browser and contains it and the recovery entry. The **account fingerprint** is a digest of that first signed version. Install and link codes carry it, and machines verify the whole chain from it.
- Version N+1 must be signed by an unrevoked admin, or the recovery entry, listed in version N. Revocation is permanent.
- Browsers and machines remember the newest version they accepted and refuse any chain that doesn't extend it, including a fork signed by an admin who was later removed.
- Policies are accepted only from admin browsers. Task grants may come from any browser.

### Messages (envelopes)

- Every envelope is signed by its sender. The server checks the signature against the device list before storing or forwarding, and so does every recipient.
- The header is signed and authenticated but not encrypted. It holds the protocol version, suite, a unique id, the account, sender, recipients, chat id, key epoch, message kind, slot name and a timestamp.
- The payload is padded to 256 B, 1 KiB, 4 KiB, 16 KiB or 64 KiB (then multiples of 64 KiB) before encryption.
- **Replays:** the server refuses a repeated envelope id, and recipients ignore ids they've already seen.
- **Ordering:** within a chat the server assigns the order. A malicious server could withhold or reorder messages, but not alter or forge them. Recipients notice gaps by index and fetch what's missing.
- Only a chat's opener and its machine may hand out new chat keys, and a chat has exactly one opening.

### Forward secrecy on machines

- A chat's first key is wrapped to the account key and to the machine. The machine makes a new key after every agent turn (and after 1000 messages in one turn). It wraps that new key only to the account key (and to the orchestrator's host, for orchestrated chats), not to itself. Then it forgets keys older than the previous turn.
- So a stolen machine key, together with the server's database, reveals each chat's first turn on that machine. The machine's saved state adds the current and previous turn of chats that are still open. Later turns that have already passed stay protected.
- Browsers keep every key, because you need your history.
- Live updates (an agent's reply as it streams) are encrypted with the chat's current key and forwarded, never stored. Remote commands from a browser to a machine, and the machine's replies, aren't stored either; a reply is sent only to the browser that asked.

### Enrolment and linking

- An install command carries the server URL, a one-time token, the account fingerprint, an optional release-key fingerprint and a pairing secret. The secret never reaches the server. The machine sends a MAC over its public keys made with that secret, so a server that swaps in its own keys fails the check. Install codes and link codes expire after 15 minutes.
- Linking a browser uses a link code with its own secret and MAC in the same way.
- Offers to link a browser are rate-limited per network (per IPv4 address or IPv6 /64).

### Releases

- Releases ship a `SHA256SUMS` signed with an offline post-quantum release key (`volery-release`, Ed25519 + ML-DSA-65).
- If your server publishes its release key (`VOLERY_RELEASE_PUBKEY`), machines pin it from their install code. From then on, `voleryd update` refuses any binary whose checksums that key didn't sign. Re-running the installer on such a machine goes through `voleryd update` too.
- Machines update themselves when their server does (this can be turned off per machine). By default they also take newer patch releases in their server's series (0.1.x for a 0.1 server), so publishing such a release puts code on them without anyone updating a server; "When I update my server" turns that off. The server only names the version, a machine never installs an older one, and a version that crashes or can't connect is rolled back. A machine with a pinned release key takes only a build that key signed. A machine without one downloads from Volery's GitHub releases over HTTPS and checks the checksums published there, so it trusts GitHub and whoever can publish Volery releases.
- A shell or PowerShell script can't verify ML-DSA, so the first install is only checked against checksums from the download source. Check a release yourself with `volery-release verify <public key> SHA256SUMS`.
- npm-based agent adapters are pinned to known versions but not verified beyond npm.

### On the machine

- `voleryd` and its helper `sessiond` talk over local connections only their own user can open. On Linux and macOS that's a Unix socket with mode `0600` in the state folder. On Windows it's a named pipe that refuses remote clients and is open only to its creator and SYSTEM.
- The orchestrator agent reaches its fleet tools with a per-chat secret passed in its environment, not on the command line.
- Device output given to the orchestrator is labelled as untrusted data. Agent Markdown is sanitised before the browser shows it.

### In the browser

- The web app keeps its keys encrypted with a non-extractable WebCrypto key, which browsers only offer on secure pages.
- The server sends a strict Content-Security-Policy itself (the same as `deploy/Caddyfile`), so it holds behind any proxy or none: scripts only from the server's own origin, no inline scripts, no third-party origins, no framing.
- Compare `dist/ui.SHA256SUMS` with a build of your own to check the web app you're served.

### Server limits

- Each connection is rate-limited, starting before sign-in. Clients that can't keep up are disconnected instead of buffered without bound. Connections per browser or machine are capped.
- An optional storage quota per account: `VOLERY_QUOTA_MB`.
- Behind a reverse proxy on the same machine, the server uses the last `X-Forwarded-For` entry (the address the proxy saw) and ignores earlier entries, which the client controls. For public servers, also rate-limit new connections per IP at your reverse proxy.

### Tests

`cargo test --workspace` runs known-answer tests for X-Wing (the draft's vectors), ML-DSA-65 (NIST ACVP) and Ed25519 (RFC 8032), tamper tests for envelopes and the device list, a full server protocol test, and a whole-system test with real daemons. `scripts/wasm-kat.sh` runs the same vectors inside WebAssembly, to show the browser build matches.

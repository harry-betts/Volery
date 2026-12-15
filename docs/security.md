# Security

What Volery protects, how, and what it doesn't (yet). Details in [DESIGN.md §5 and §13](../DESIGN.md) and the ADRs.

## In one paragraph

Every browser and device has its own post-quantum hybrid keys. Your account's root key signs the list of trusted browsers and devices (the roster); everyone, including the server, checks that signature, so the server can't add a device or browser. Messages are encrypted with per-session keys that are wrapped to the recipients with X-Wing (X25519 + ML-KEM-768) and signed with Ed25519 + ML-DSA-65; both signatures must verify. The server routes and stores ciphertext it can't read or forge. Transport TLS also uses hybrid post-quantum key exchange (X25519MLKEM768).

## Guarantees (tested)

- **Server can't read content**: prompts, agent output, approvals, policies and device names are encrypted end to end.
- **Server can't forge**: every envelope is signed by its sender and checked against the signed roster; the server checks too and refuses forgeries.
- **Server can't add members**: new devices are verified with a pairing secret that's in the install command but never sent to the server, and every endpoint pins your account key's fingerprint (devices get it from the install command).
- **No rollback**: roster versions are hash-chained; older or forked versions are refused, and revocation is permanent.
- **Replay and reordering detected**: each sender's messages carry a sequence number and a hash of its previous message.
- **Only a person approves**: devices accept permission answers only from browsers (clients), never from the orchestrator, another device or the server. "Allow for this session" covers that exact command or path only, and a device policy of "deny without asking" overrides it.
- **Orchestration needs your signed grant**: when you start a task, your browser signs which devices the orchestrator host may use and until when. Every target device verifies that grant itself; the host can't widen it. The orchestrator agent reaches the fleet tools with a per-session secret passed in its environment (not on the command line).
- **Local policy only tightens**: two restrictions with nothing in common mean "nothing allowed", never "everything".
- **Removal is immediate**: a removed device or browser is disconnected, can't log in again, and every device ignores its messages.
- **Untrusted agent output**: agent Markdown is sanitised before display; device output given to the orchestrator is labelled as untrusted data.

Tests: `cargo test --workspace` (KATs for X-Wing and ML-DSA-65 from the official vectors, envelope/roster tamper tests, a full server protocol test, and a whole-system test with real daemons), plus `scripts/wasm-kat.sh` for the same vectors inside WebAssembly.

## Known limits

- **The web app is served by the server.** A malicious server operator could serve modified JavaScript and steal keys from that browser. This is the limit of any in-browser end-to-end encryption. Mitigations available now: self-host, keep the strict CSP, and compare `dist/ui.SHA256SUMS` with a build you made. Signed desktop/mobile apps (Tauri, M8) are the full fix.
- **Metadata is visible to the server**: which endpoints talk, when, and roughly how much (sizes are padded to buckets).
- **History is readable with your account keys**, by design (you can open your chats from any of your browsers). A stolen account keyring or recovery key reveals all history.
- **No forward secrecy for devices yet.** Each session's key is also wrapped to the device's long-term key inside envelopes the server keeps. Someone with a stolen device key *and* the server's database could read that device's past sessions. Devices rotate session keys only every 1,000 messages; rotation on revocation and on a timer is not implemented. (An earlier version of this page claimed otherwise; that was wrong.)
- **Every browser holds the same permanent account root key**, and it can't be rotated. Losing control of any one linked browser means the account's trust root is compromised. Per-browser admin keys are part of the redesign (DESIGN.md v0.4).
- **Removing a browser doesn't rotate the account key yet.** It loses access immediately (server and devices refuse it), but if it had copied the keyring, it could still decrypt history it can obtain. Account-key rotation on browser removal is planned.
- **Local key storage in the browser** uses a non-extractable WebCrypto key; it stops casual extraction, not malware in the browser. Passkey-based unlock is planned.
- **`voleryd` binaries aren't signed.** The installer downloads the daemon from your server, so whoever controls the server or the download path controls what gets installed. npm-based agent adapters are pinned to known versions, but not verified beyond npm. Signed releases are planned.
- **Same-user processes on a device are trusted.** Agents run as the device user and can read that user's files, including voleryd's keys. Run voleryd under a dedicated user if agents shouldn't be able to impersonate the device.
- **The crypto libraries haven't been independently audited.** libcrux's ML-KEM is formally verified; X-Wing is our own ~100-line implementation passing the draft's vectors. Get an audit before relying on this for anything high-stakes.
- **Agents act with the device user's permissions.** Device policy and approvals are the guardrails; the local `policy.local.json` can only tighten what the account allows.

## Reporting issues

Open a private security advisory on the repository (once published), or email the maintainer.

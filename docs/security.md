# Security

What Volery protects, how, and what it doesn't (yet). Details in [DESIGN.md §5 and §13](../DESIGN.md) and the ADRs.

## In one paragraph

Every browser and device has its own post-quantum hybrid keys. The list of trusted browsers and devices (the roster) is signed by one of your admin browsers, or by the recovery key in your recovery kit; everyone, including the server, checks that signature, so the server can't add a device or browser. Messages are encrypted with per-session keys that are wrapped to the recipients with X-Wing (X25519 + ML-KEM-768) and signed with Ed25519 + ML-DSA-65; both signatures must verify. The server routes and stores ciphertext it can't read or forge. Transport TLS also uses hybrid post-quantum key exchange (X25519MLKEM768).

## Guarantees (tested)

- **Server can't read content**: prompts, agent output, approvals, policies and device names are encrypted end to end.
- **Server can't forge**: every envelope is signed by its sender and checked against the signed roster; the server checks too and refuses forgeries.
- **Server can't add members**: new devices are verified with a pairing secret that's in the install command but never sent to the server, and every endpoint pins your account key's fingerprint (devices get it from the install command).
- **No rollback**: roster versions are hash-chained; older or forked versions are refused, and revocation is permanent.
- **No replays**: every envelope has a unique id; the server refuses a repeated id and every recipient ignores one it has seen. Within a session the server assigns the order (an index), so a server could withhold or reorder messages, but never alter or forge one.
- **Only a person approves**: devices accept permission answers only from browsers (clients), never from the orchestrator, another device or the server. "Allow for this session" covers that exact command or path only, and a device policy of "deny without asking" overrides it.
- **Orchestration needs your signed grant**: when you start a task, your browser signs which devices the orchestrator host may use and until when. Every target device verifies that grant itself; the host can't widen it. The orchestrator agent reaches the fleet tools with a per-session secret passed in its environment (not on the command line).
- **Local policy only tightens**: two restrictions with nothing in common mean "nothing allowed", never "everything".
- **Removal is immediate**: a removed device or browser is disconnected, can't log in again, and every device ignores its live traffic. Removing a browser also **replaces the account keys**: the remaining browsers get the new keys wrapped to each of their own keys (never to the old account key), so the removed browser can't read anything new. History it wrote before removal stays readable to you.
- **Per-browser admin keys**: there's no shared account root key. Each browser signs roster changes with its own key; the recovery kit derives a separate recovery signer, used when you've lost every browser (it can sign roster changes, so guard the kit like a master password).
- **Session keys rotate every turn on devices**: after each agent turn the device switches to a new session key and forgets keys older than the previous turn, so a stolen device key reveals at most the current and previous turn of a session.
- **Untrusted agent output**: agent Markdown is sanitised before display; device output given to the orchestrator is labelled as untrusted data.

Tests: `cargo test --workspace` (KATs for X-Wing and ML-DSA-65 from the official vectors, envelope/roster tamper tests, a full server protocol test, and a whole-system test with real daemons), plus `scripts/wasm-kat.sh` for the same vectors inside WebAssembly.

## Known limits

- **The web app is served by the server.** A malicious server operator could serve modified JavaScript and steal keys from that browser. This is the limit of any in-browser end-to-end encryption. Mitigations available now: self-host, keep the strict CSP (`deploy/Caddyfile`: scripts only from the server's own origin, no inline scripts, no third-party origins, no framing by other sites; `volery-server` sends the same headers itself, so it holds with `tailscale serve` or no proxy too, see [self-hosting.md](self-hosting.md#3-tls)), and compare `dist/ui.SHA256SUMS` with a build you made. Signed desktop/mobile apps (Tauri, M8) are the full fix.
- **Metadata is visible to the server**: which endpoints talk, when, and roughly how much (sizes are padded to buckets).
- **History is readable with your account keys**, by design (you can open your chats from any of your browsers). A stolen account keyring or recovery key reveals all history.
- **Limited forward secrecy for devices.** Session keys are wrapped to the device's long-term key in envelopes the server keeps. Devices rotate after every turn and forget older keys, but someone with a stolen device key *and* the server's database can unwrap earlier session keys from those stored envelopes. Wrapping only the first key to the device (and later keys over the session) is planned.
- **A removed browser keeps what it already had.** Key replacement protects everything after the removal; history from before it stays readable to anyone holding the old keys, by design (you can read your history from any browser).
- **Admin browsers are equal.** Any admin browser can change the roster; thresholds (k of n admins) are planned for teams. **Member** browsers (for teammates) can chat, approve and use workspaces, but can't change devices, browsers, policies or retention, open terminals, or run git and shell actions on devices. Members still hold the account keys, so they can read the account's history: link only people you'd show it to.
- **Members can approve what agents ask.** A member browser can answer an agent's permission requests on any device, the same as an admin, including running commands and editing files there. So a member can effectively act on your devices with the agent's permissions: add only people you trust that far as members.
- **HTTPS is required in the browser.** The web app protects its local keys with WebCrypto, which browsers only offer on secure pages (HTTPS or `localhost`); on a private network use a Tailscale certificate or a publicly trusted one from the DNS challenge, not plain `http://`. Devices only trust the public certificate authorities built into `voleryd`, so a private certificate authority works for browsers but not for devices ([self-hosting.md](self-hosting.md#3-tls)).
- **Local key storage in the browser** uses a non-extractable WebCrypto key; it stops casual extraction, not malware in the browser. Passkey-based unlock is planned.
- **The first install trusts your server.** Releases ship a `SHA256SUMS` signed with an offline post-quantum release key (`volery-release`, Ed25519 + ML-DSA-65). The installer checks the binary against those checksums, but it fetches them from the same server and a shell script can't verify ML-DSA, so the *first* install is only as trustworthy as your server. After that, the device has pinned the release key from its join code (if the server publishes one with `VOLERY_RELEASE_PUBKEY`), and `voleryd update` refuses any binary whose checksums that key didn't sign. Re-running the installer on such a device goes through `voleryd update` too, so it can't swap in an unsigned binary. You can check a release yourself with `volery-release verify <public key> SHA256SUMS`. npm-based agent adapters are pinned to known versions, but not verified beyond npm.
- **Same-user processes on a device are trusted.** Agents run as the device user and can read that user's files, including voleryd's keys. Run voleryd under a dedicated user if agents shouldn't be able to impersonate the device or read your own files ([self-hosting.md](self-hosting.md#4-first-use) shows how).
- **The crypto libraries haven't been independently audited.** libcrux's ML-KEM is formally verified; X-Wing is our own ~100-line implementation passing the draft's vectors. Get an audit before relying on this for anything high-stakes.
- **Agents act with the device user's permissions.** Device policy and approvals are the guardrails; the local `policy.local.json` can only tighten what the account allows.

## Abuse limits

The server rate-limits each connection (strictly before authentication), disconnects clients that can't keep up instead of buffering without bound, caps connections per endpoint, and can enforce a per-account storage quota (`VOLERY_QUOTA_MB`). Offers to link a new browser are also limited per network (per IPv4 address or IPv6 /64). Behind a reverse proxy on the same machine, the server counts the last `X-Forwarded-For` entry, the address the proxy itself saw (Caddy and nginx set it); earlier entries are the client's own claims and are ignored. For public servers, also rate-limit new connections per IP at your reverse proxy.

## Reporting issues

Open a private security advisory on the repository (once published), or email the maintainer.

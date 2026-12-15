# 0006 — R1 protocol v2: admin keys, records, live stream, slots, RPC

- **Status:** accepted, 2026-12-15 (R1). Implements DESIGN.md v0.4 §5–§6.
- **Breaking:** protocol version 2. v1 data isn't migrated (no real users yet).

## Roster v2 (DESIGN §5.2)

- No shared account root key. `SignedRoster { body, signer, sig }`: `signer` is an
  endpoint id; `sig` is that endpoint's composite signature (purpose `"roster"`).
- Entries gain `admin: bool`. Roles: `client`, `device`, `recovery`.
  - The **recovery** entry's signing key is derived from the recovery kit, so the kit
    can authorise a new browser after every browser is lost. It never signs anything else.
- **Genesis** (version 1): signed by its only admin client; must contain that client
  and the recovery entry.
- **Account fingerprint** = digest of the genesis signed roster. Join codes carry it;
  devices verify the chain from genesis.
- **Successor**: signed by an endpoint that is an unrevoked admin or the recovery
  entry *in the previous version*. Revocation stays permanent; an account id never
  changes.
- Server, devices and browsers all apply these rules.
- Policies must come from an admin client. Task grants may come from any client.

## Keyring v2

`KeyringSecrets { account, akk_seed, ask, old_akk_seeds, backup_key, backup_id }`.
There's no ARK. `backup_key`/`backup_id` are derived from the recovery secret and kept,
so any browser can re-seal the backup after a key rotation.

**AKK/ASK rotation when a browser is removed.** The removing browser:
1. generates a new AKK and ASK, keeping the old AKK in `old_akk_seeds`;
2. re-seals every roster name under the new ASK and publishes the roster (revoked
   entry, new `akk_pk`);
3. sends a `KeyringUpdate` to each remaining client, wrapped to its own KEM key;
4. updates the backup.

New sessions are unreadable to the removed browser. Old history stays readable by the
remaining browsers (they keep the old AKKs).

## Envelopes v2 (DESIGN §6.2)

The header drops `seq`/`prev` (per-sender chains) and adds `slot: Option<String>`.

| Kind | Server | Purpose |
|---|---|---|
| `Open` | stored, session index 0 | starts a session, carries wraps |
| `Record` | stored, server assigns the next session index | durable compacted content |
| `Rekey` | stored with an index, also returned with every page | new epoch key |
| `Live` | forwarded only | ACP deltas, progress |
| `Slot` | stored, latest per `(sender, slot)` | device status, agent list, live-session list, pending approvals, policy |
| `Direct` | stored, addressed | one-off: `KeyringUpdate`, notices |
| `Rpc` / `RpcReply` | forwarded only | browser→device requests, replies to the requester only |

- **Integrity:** every envelope is signed (composite) by its sender.
- **Replays:** the server rejects duplicate envelope ids, and receivers de-duplicate by id.
- **Gaps:** clients detect gaps by session index and fetch the missing records.
  There are no per-sender hash chains to break.

## Device-authoritative compaction

`voleryd` turns the ACP stream into:
- **Live:** raw ACP updates, batched at 250 ms.
- **Records** at boundaries: `AgentMessage` (a finished text segment), `Thought`,
  `ToolCall` (final status, output capped at 16 KB, diffs), `Plan`,
  `PermissionRequest`/`Resolved`, `TurnEnd`, `SessionEnd`.

Browsers show live updates as an overlay since the last record and drop the overlay when
the next record arrives. Ordering holds because one connection delivers in order.

## Server API additions

| Call | Returns / does |
|---|---|
| `ListSessions { limit, before }` | session id, device, created, updated, record count and the `Open` envelope |
| `GetRecords { session, before, limit }` | a page of `(index, envelope)`, plus the session's `Open` and `Rekey` envelopes |
| `GetSlots` | latest slot envelopes |
| `Sync { after }` | stored `Direct` envelopes for this client |
| `SetRetention` / `DeleteSession` | client-only |

Live pushes keep coming as `Deliver { index, env }`.

## RPC (DESIGN §6.2)

`Rpc` payload `RpcRequest { id, method, params }`, wrapped to the device; reply
`RpcReply { id, result | error }`, wrapped to the requesting client only. Neither is stored.

R1 methods:
- `fs.list` (directory picker within policy folders)
- `git.status`
- `git.diff` (against HEAD, including untracked files)
- `agents.list`

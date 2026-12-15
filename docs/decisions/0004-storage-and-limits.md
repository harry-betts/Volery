# 0004 — Storage, and what v1 leaves out

- **Status:** accepted, 2026-12-15 (M1–M5)

## SQLite via rusqlite (Postgres later)

The server stores public keys, signed rosters, ciphertext envelopes and encrypted
backups in SQLite (`rusqlite`, bundled), behind the methods in `crates/server/src/db.rs`.
`sqlx` was considered for SQLite+Postgres in one codebase; rejected for now because
of build weight on the development machine and because self-hosting only needs
SQLite. The hosted service (M6) will add a Postgres implementation of the same
methods.

## Deliberately not in v1

- **Account-key (AKK) rotation when a browser is removed.** Removal cuts access
  immediately (server and devices refuse it); rotation protects history from a
  removed browser that copied the keyring. Needs a keyring-distribution message
  to the remaining browsers.
- **Daemon session persistence across restarts.** A restarted `voleryd` ends its
  running agent processes; messages for those sessions are ignored and the chat
  must be restarted.
- **Device notes sync.** Notes for the orchestrator live in the browser's local
  storage; syncing them encrypted under the account storage key is planned.
- **Passkey unlock, Web Push, client-side search.** Planned (DESIGN.md §6.6, §11).
- **Hosted billing (M6), more adapters (M7), Tauri apps (M8), teams (M9).**

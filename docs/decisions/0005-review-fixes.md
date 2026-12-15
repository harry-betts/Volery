# 0005 — Fixes after the independent design review

- **Status:** accepted, 2026-12-15. Review: `docs/reviews/2026-12-15-independent-design-review.md`.

Bugs fixed before the redesign:

| Finding | Fix |
|---|---|
| Local policy could loosen account policy (disjoint lists became "all") | `DevicePolicy::restrict` returns a match-nothing placeholder for disjoint restrictions; test added |
| "Allow for session" approved a whole tool kind (e.g. every shell command) | Remembers `kind + exact command/path`; device "deny without asking" overrides it; e2e test |
| Target devices trusted the orchestrator host's device list | Browser signs a **task grant** (task, host, devices, expiry); host and every target verify it (`core::grant`); tasks without a grant are refused |
| Fleet MCP caller identified by session id on the command line | Random per-session token in the helper's environment; daemon maps token → session |
| Orchestrator children never cleaned up; time limit checked only at start | Children cancelled when the orchestrator session ends or the time limit passes (checked every second) |
| Device status stored every 60 s forever | Envelopes can be **ephemeral** (delivered to online browsers, never stored); device info is stored only when it changes |
| Sessions showed as running forever after a daemon restart | Daemon persists live session ids and tells browsers which ended (`SessionsEnded`) |
| No message timestamps | Signed `ts` (sender's clock, ms) in every envelope header; shown in chat |
| Diff view printed all old lines as removed and all new as added | Real LCS line diff with context and line numbers |
| Policy-approved tool calls wrote two signed records each | Only denials and real questions are recorded |
| `npx -y` fetched latest adapter versions every session | Pinned versions |
| Enrolment tokens lasted 60 minutes (design: 15) | 15 minutes |
| `docs/security.md` claimed device forward secrecy | Corrected; limits listed |

Not fixed here (redesign scope): history model, session survival across restarts,
per-browser admin keys / account-key rotation, signed releases, server hardening,
daemon pipelining and bounded queues, request/response channel, coding workspaces.

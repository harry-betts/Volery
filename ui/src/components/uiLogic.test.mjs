// node --test ui/src/components/uiLogic.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { POLICY_GRACE_MS, listNames, newAgents, newerThan, policyStatus, samePolicy, versionStatus, withdrawnReason } from "./uiLogic.ts";

const policy = (over = {}) => ({
  default_permission: "ask",
  orchestrated_permission: "ask",
  auto_allow_kinds: ["read", "search"],
  allowed_cwds: [],
  allowed_agents: [],
  max_sessions: 4,
  approval_timeout_secs: 600,
  orchestrator_may_start: true,
  ...over,
});

test("withdrawn approvals are told apart from denials", () => {
  assert.equal(withdrawnReason("no longer needed: the turn ended"), "the turn ended");
  assert.equal(withdrawnReason("no longer needed: cancelled"), "cancelled");
  assert.equal(withdrawnReason("no longer needed"), "");
  assert.equal(withdrawnReason("denied by device policy"), null);
  assert.equal(withdrawnReason("timed out"), null);
  assert.equal(withdrawnReason(undefined), null);
  assert.equal(withdrawnReason(null), null);
});

test("policies compare without caring about list order", () => {
  assert.ok(samePolicy(policy({ auto_allow_kinds: ["search", "read"] }), policy()));
  assert.ok(!samePolicy(policy({ default_permission: "allow" }), policy()));
});

test("a saved policy's status", () => {
  const before = policy();
  const wanted = policy({ default_permission: "allow" });
  const at = 1_000_000;
  const sent = (reports) => ({ policy: wanted, before, at, reports });
  assert.equal(policyStatus(null, before, at), null);
  assert.equal(policyStatus(sent(0), undefined, at), null);
  // Applied exactly.
  assert.equal(policyStatus(sent(1), policy({ default_permission: "allow" }), at + 10), "applied");
  // Applied, but a local file changed something else.
  assert.equal(policyStatus(sent(1), policy({ default_permission: "allow", max_sessions: 2 }), at + 10), "stricter");
  assert.equal(policyStatus(sent(1), policy({ max_sessions: 2 }), at + 10), "stricter");
  // Still the old policy: waiting, until the device has reported again and the grace is over.
  assert.equal(policyStatus(sent(0), before, at + 60_000), "waiting");
  assert.equal(policyStatus(sent(1), before, at + POLICY_GRACE_MS - 1), "waiting");
  // A local file overrides exactly what changed: it doesn't wait forever.
  assert.equal(policyStatus(sent(1), before, at + POLICY_GRACE_MS), "stricter");
  // Nothing was known before saving.
  assert.equal(policyStatus({ policy: wanted, before: null, at, reports: 0 }, before, at + 60_000), "waiting");
  assert.equal(policyStatus({ policy: wanted, before: null, at, reports: 1 }, before, at + POLICY_GRACE_MS), "stricter");
});

test("newly found agents", () => {
  const after = [
    { id: "claude", name: "Claude Code" },
    { id: "gemini", name: "Gemini CLI" },
    { id: "codex", name: "Codex" },
  ];
  assert.deepEqual(newAgents(["claude"], after), ["Gemini CLI", "Codex"]);
  assert.deepEqual(newAgents(["claude", "gemini", "codex"], after), []);
  assert.equal(listNames([]), "");
  assert.equal(listNames(["A"]), "A");
  assert.equal(listNames(["A", "B"]), "A and B");
  assert.equal(listNames(["A", "B", "C"]), "A, B and C");
});

test("versions compare by number, with or without a v", () => {
  assert.equal(newerThan("0.1.10", "0.1.9"), true);
  assert.equal(newerThan("v0.2.0", "0.1.13"), true);
  assert.equal(newerThan("0.1.13", "0.1.13"), false);
  assert.equal(newerThan("0.1.12", "0.1.13"), false);
});

test("the app knows whether it's the newest version", () => {
  assert.deepEqual(versionStatus("0.1.13", ["v0.1.13"], false, false), { kind: "latest" });
  assert.deepEqual(versionStatus("0.1.13", ["v0.1.14", null, "0.1.13"], false, false), { kind: "newer", version: "0.1.14" });
  // The newest of several sources wins, even while still checking.
  assert.deepEqual(versionStatus("0.1.13", ["0.1.14", "0.2.0"], true, false), { kind: "newer", version: "0.2.0" });
  assert.deepEqual(versionStatus("0.1.13", [null], true, false), { kind: "checking" });
  assert.deepEqual(versionStatus("0.1.13", [], false, true), { kind: "unknown" });
  // An older server isn't an update.
  assert.deepEqual(versionStatus("0.1.13", ["0.1.12"], false, false), { kind: "latest" });
});

// Small pure decisions behind the UI, kept apart so they can be tested with
// `node --test ui/src/components/uiLogic.test.mjs` (no browser, no React).

import type { DevicePolicy } from "../generated/DevicePolicy";

/** A question the agent withdrew (its turn ended, or it was stopped): why, or
 * null when it was really answered. The device closes those as denied. */
export function withdrawnReason(reason: string | null | undefined): string | null {
  const m = /^no longer needed(?::\s*([\s\S]*))?$/.exec(reason ?? "");
  return m ? (m[1] ?? "").trim() : null;
}

/** Order-insensitive comparison of two policies. */
export function samePolicy(a: DevicePolicy, b: DevicePolicy) {
  const norm = (p: DevicePolicy) =>
    JSON.stringify({ ...p, allowed_agents: [...p.allowed_agents].sort(), allowed_cwds: [...p.allowed_cwds].sort(), auto_allow_kinds: [...p.auto_allow_kinds].sort() });
  return norm(a) === norm(b);
}

/** A saved policy: what was sent, what the device reported then, when, and how
 * many reports have come from the device since. */
export type SentPolicy = { policy: DevicePolicy; before: DevicePolicy | null; at: number; reports: number };

/** How long after saving a report that still shows the old policy is taken as
 * the device's answer (and not one it sent before it got the new policy). */
export const POLICY_GRACE_MS = 4000;

/**
 * What became of a saved policy, from what the device reports now:
 * "applied" (it reports exactly that), "stricter" (it applied it, but settings in
 * a file there override some of it, possibly all of what changed), "waiting".
 * The device reports again right after it applies a policy, so a newer report
 * that still shows the old one, after a short grace, means the file kept it.
 */
export function policyStatus(sent: SentPolicy | null, current: DevicePolicy | null | undefined, now: number): "applied" | "stricter" | "waiting" | null {
  if (!sent || !current) return null;
  if (samePolicy(sent.policy, current)) return "applied";
  if (sent.before && !samePolicy(sent.before, current)) return "stricter";
  return sent.reports > 0 && now - sent.at >= POLICY_GRACE_MS ? "stricter" : "waiting";
}

/** What "Check again" found on a device: names of agents that weren't there before. */
export function newAgents(before: string[], after: { id: string; name: string }[]): string[] {
  const had = new Set(before);
  return after.filter((a) => !had.has(a.id)).map((a) => a.name);
}

/** "A", "A and B", "A, B and C". */
export function listNames(names: string[]): string {
  return names.length <= 1 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** Whether release `a` is newer than release `b` ("0.1.10" is newer than "0.1.9"; a leading "v" is fine). */
export function newerThan(a: string, b: string): boolean {
  const [x, y] = [a, b].map((v) =>
    v
      .replace(/^v/, "")
      .split(".")
      .map((n) => parseInt(n, 10) || 0),
  );
  for (let i = 0; i < 3; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  return false;
}

/**
 * Is this app the newest Volery? `known` are versions heard of anywhere (the
 * latest release, the app's own updater, the server); any of them newer wins.
 */
export function versionStatus(
  current: string,
  known: (string | null | undefined)[],
  checking: boolean,
  failed: boolean,
): { kind: "checking" } | { kind: "newer"; version: string } | { kind: "latest" } | { kind: "unknown" } {
  const newest = known
    .filter((v): v is string => !!v)
    .map((v) => v.replace(/^v/, ""))
    .reduce<string | null>((best, v) => (newerThan(v, best ?? current) ? v : best), null);
  if (newest) return { kind: "newer", version: newest };
  if (checking) return { kind: "checking" };
  return failed ? { kind: "unknown" } : { kind: "latest" };
}

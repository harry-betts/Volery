// A device's health in plain words: what's wrong, how bad, and what to ask an
// agent about it. Used by the Devices page and the inbox's "Needs attention".
// "info" problems are only facts on the device card; the rest are worth a line
// of their own there and a row in the inbox.

import { newChatPath } from "./ios";
import type { State } from "./store";

type Infos = State["info"];

export type Problem = {
  /** Stable per device and kind (for React keys). */
  id: string;
  device: string;
  severity: "danger" | "warn" | "info";
  /** Short, e.g. "Disk 94% full (12 GB free)". */
  text: string;
  /** What to ask the device's agent (read-only, so it only looks). */
  prompt: string;
  /** A scheduled check's chat, to see what it found. */
  session?: string;
};

export function bytes(n: number) {
  const gb = n / 1024 ** 3;
  return gb >= 10 ? `${Math.round(gb)} GB` : gb >= 1 ? `${gb.toFixed(1)} GB` : `${Math.round(n / 1024 ** 2)} MB`;
}

export function uptime(secs: number) {
  const d = Math.floor(secs / 86_400);
  if (d >= 1) return `${d} day${d === 1 ? "" : "s"}`;
  const h = Math.floor(secs / 3600);
  return h >= 1 ? `${h} hour${h === 1 ? "" : "s"}` : "under an hour";
}

/** Problems on one device, worst first. Offline devices report nothing new. */
export function problemsFor(infos: Infos, online: Set<string>, device: string): Problem[] {
  const info = infos[device];
  if (!info) return [];
  if (!online.has(device)) {
    // A short absence is a reboot or a closed laptop. `online` is empty until presence is known.
    const hours = (Date.now() - info.at) / 3_600_000;
    if (!online.size || hours < 1) return [];
    return [{ id: `${device}:offline`, device, severity: hours < 24 * 14 ? "warn" : "info", text: `Offline for ${uptime(hours * 3600)}`, prompt: "" }];
  }
  const out: Problem[] = [];
  const h = info.health;
  for (const d of h?.disks ?? []) {
    const used = d.total_bytes ? Math.floor((1 - d.free_bytes / d.total_bytes) * 100) : 0;
    if (used < 90) continue;
    out.push({
      id: `${device}:disk:${d.mount}`,
      device,
      severity: used >= 95 ? "danger" : "info",
      text: `${d.mount} is ${used}% full (${bytes(d.free_bytes)} free)`,
      prompt: `The disk at ${d.mount} is ${used}% full. Find what's using the most space and tell me what would be safe to clean up. Don't delete anything yet.`,
    });
  }
  const disk = info.load?.disk;
  if (disk !== undefined && disk >= 90) {
    out.push({
      id: `${device}:disk`,
      device,
      severity: disk >= 95 ? "danger" : "info",
      text: `Disk ${disk}% full${h?.disk_free_bytes !== undefined ? ` (${bytes(h.disk_free_bytes)} free)` : ""}`,
      prompt: `The disk is ${disk}% full. Find what's using the most space and tell me what would be safe to clean up. Don't delete anything yet.`,
    });
  }
  if (h?.failed_services.length) {
    const names = h.failed_services.slice(0, 3).join(", ") + (h.failed_services.length > 3 ? ` and ${h.failed_services.length - 3} more` : "");
    out.push({
      id: `${device}:services`,
      device,
      severity: "danger",
      text: `${h.failed_services.length} failed service${h.failed_services.length === 1 ? "" : "s"}: ${names}`,
      prompt: `These systemd services have failed: ${h.failed_services.join(", ")}. Find out why from their logs and suggest a fix. Don't change anything yet.`,
    });
  }
  const mem = info.load?.mem;
  if (mem !== undefined && mem >= 90) {
    out.push({
      id: `${device}:memory`,
      device,
      severity: "info",
      text: `Memory ${mem}% used`,
      prompt: `Memory is ${mem}% used. Tell me what's using it and whether anything looks wrong. Don't stop anything yet.`,
    });
  }
  const signedOut = info.agents.filter((a) => a.signed_in === false && a.id !== "volery-orchestrator");
  if (signedOut.length && signedOut.length === info.agents.filter((a) => a.id !== "volery-orchestrator").length) {
    out.push({ id: `${device}:agents`, device, severity: "warn", text: "No agent is signed in", prompt: "" });
  }
  for (const c of h?.checks ?? []) {
    out.push({ id: `${device}:check:${c.name}`, device, severity: "warn", text: `${c.name}: ${c.summary}`, prompt: "", session: c.session || undefined });
  }
  if (h?.updates) {
    out.push({
      id: `${device}:updates`,
      device,
      severity: "info",
      text: `${h.updates} update${h.updates === 1 ? "" : "s"} waiting`,
      prompt: `There ${h.updates === 1 ? "is 1 system update" : `are ${h.updates} system updates`} waiting. List them and tell me whether any need a reboot. Don't install anything yet.`,
    });
  }
  return out;
}

/** Problems worth interrupting for (the inbox): not just updates waiting. */
export function attention(infos: Infos, online: Set<string>, devices: string[]): Problem[] {
  return devices.flatMap((d) => problemsFor(infos, online, d)).filter((p) => p.severity !== "info");
}

/** Where clicking a problem goes: what a check found, a read-only chat that
 *  asks about it, or the device's settings (e.g. to sign an agent in). */
export function problemLink(p: Problem): { to: string; state?: { text: string; readOnly: true } } {
  if (p.session) return { to: `/device/${p.device}/s/${p.session}` };
  if (p.prompt) return { to: newChatPath(p.device), state: { text: p.prompt, readOnly: true } };
  return { to: `/device/${p.device}/settings` };
}

/** A problem's hint, for a tooltip. */
export function problemHint(p: Problem) {
  return p.session ? "See what the check found" : p.prompt ? "Ask an agent about this (it can only look)" : "Open device settings";
}

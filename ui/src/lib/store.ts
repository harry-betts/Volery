// UI state: everything the app shows, built from verified core events.
// A tiny external store (useSyncExternalStore) with rAF-batched notifications
// so history sync doesn't re-render per message.

import { useRef, useSyncExternalStore } from "react";
import { type ConnectionState, type CoreEvent, type EnrolPending, type Me, type RosterView, onCoreEvent } from "../core";
import type { AgentInfo } from "../generated/AgentInfo";
import type { DevicePolicy } from "../generated/DevicePolicy";
import type { Load } from "../generated/Load";
import type { Payload } from "../generated/Payload";
import type { TaskOrigin } from "../generated/TaskOrigin";
import type { TaskSpec } from "../generated/TaskSpec";

export interface DeviceInfo {
  hostname: string;
  os: string;
  agents: AgentInfo[];
  version: string;
  load: Load | null;
  policy: DevicePolicy;
  at: number;
}

export type Item =
  | { kind: "user"; id: string; text: string; author: string; mine: boolean; at: number }
  | { kind: "agent"; id: string; text: string; done: boolean; at: number }
  | { kind: "thought"; id: string; text: string }
  | {
      kind: "tool";
      id: string;
      toolCallId: string;
      title: string;
      toolKind: string;
      status: string;
      input: unknown;
      output: string;
      diffs: { path: string; oldText: string | null; newText: string }[];
    }
  | { kind: "plan"; id: string; entries: { content: string; status: string }[] }
  | {
      kind: "permission";
      id: string;
      requestId: string;
      tool: string;
      summary: string;
      risk: "low" | "medium" | "high";
      orchestrated: boolean;
      state: "pending" | "allowed" | "denied";
      reason?: string;
    }
  | { kind: "note"; id: string; text: string; tone: "muted" | "error" };

export interface SessionState {
  id: string;
  device: string;
  agent: string;
  title: string;
  cwd: string;
  order: number;
  status: "working" | "idle" | "ended";
  items: Item[];
  task: TaskSpec | null;
  origin: TaskOrigin | null;
  openedBy: "me" | "client" | "orchestrator";
  lastActivity: number;
}

export interface State {
  phase: "loading" | "setup" | "member";
  setup: { serverName?: string; signup?: string; hasAccounts?: boolean; error?: string };
  me: Me | null;
  connection: ConnectionState;
  connectionError?: string;
  roster: RosterView | null;
  online: Set<string>;
  info: Record<string, DeviceInfo>;
  sessions: Record<string, SessionState>;
  enrolPending: EnrolPending[];
  toasts: { id: number; text: string; tone: "info" | "error" }[];
  removed: boolean;
  /** Notes per device, kept in this browser only (v1). */
  notes: Record<string, string>;
}

let state: State = {
  phase: "loading",
  setup: {},
  me: null,
  connection: "connecting",
  roster: null,
  online: new Set(),
  info: {},
  sessions: {},
  enrolPending: [],
  toasts: [],
  removed: false,
  notes: JSON.parse(localStorage.getItem("volery-notes") ?? "{}"),
};

const subs = new Set<() => void>();
let scheduled = false;
function notify() {
  if (scheduled) return;
  scheduled = true;
  requestAnimationFrame(() => {
    scheduled = false;
    for (const s of subs) s();
  });
}

export function setState(patch: Partial<State> | ((s: State) => Partial<State>)) {
  state = { ...state, ...(typeof patch === "function" ? patch(state) : patch) };
  notify();
}

export function getState() {
  return state;
}

function shallowEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b) return false;
  if (a instanceof Set && b instanceof Set) return a.size === b.size && [...a].every((x) => b.has(x));
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((x, i) => Object.is(x, b[i]));
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => Object.is((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k]));
}

function subscribe(cb: () => void) {
  subs.add(cb);
  return () => subs.delete(cb);
}

/** Selects from the store. Results are shallow-compared, so selectors may
 * build new arrays/objects without causing extra renders. */
export function useStore<T>(sel: (s: State) => T): T {
  const cache = useRef<{ has: boolean; v: T }>({ has: false, v: undefined as T });
  return useSyncExternalStore(subscribe, () => {
    const v = sel(state);
    if (!cache.current.has || !shallowEqual(v, cache.current.v)) cache.current = { has: true, v };
    return cache.current.v;
  });
}

let toastId = 1;
export function toast(text: string, tone: "info" | "error" = "info") {
  const id = toastId++;
  setState((s) => ({ toasts: [...s.toasts, { id, text, tone }] }));
  setTimeout(() => setState((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), tone === "error" ? 8000 : 4000);
}

export function setNote(device: string, text: string) {
  setState((s) => {
    const notes = { ...s.notes, [device]: text };
    localStorage.setItem("volery-notes", JSON.stringify(notes));
    return { notes };
  });
}

// ------------------------------------------------------------ derived --

export function endpointName(s: State, id: string | null | undefined): string {
  if (!id) return "Unknown";
  return s.roster?.endpoints.find((e) => e.id === id)?.name ?? "Unknown device";
}

export function liveDevices(s: State) {
  return (s.roster?.endpoints ?? []).filter((e) => e.role === "device" && !e.revoked);
}

export function pendingApprovals(s: State) {
  const out: { session: SessionState; item: Extract<Item, { kind: "permission" }> }[] = [];
  for (const sess of Object.values(s.sessions)) {
    if (sess.status === "ended") continue;
    for (const it of sess.items) if (it.kind === "permission" && it.state === "pending") out.push({ session: sess, item: it });
  }
  return out;
}

// ------------------------------------------------------------ reducer --

let order = 0;
let itemSeq = 0;
const nid = () => `i${itemSeq++}`;

function textOf(content: unknown): string {
  const c = content as { type?: string; text?: string } | undefined;
  return c?.type === "text" && typeof c.text === "string" ? c.text : "";
}

function toolOutput(content: unknown): { text: string; diffs: Extract<Item, { kind: "tool" }>["diffs"] } {
  let text = "";
  const diffs: Extract<Item, { kind: "tool" }>["diffs"] = [];
  for (const c of (Array.isArray(content) ? content : []) as Record<string, unknown>[]) {
    if (c.type === "content") text += (text ? "\n" : "") + textOf(c.content);
    else if (c.type === "diff") diffs.push({ path: String(c.path ?? ""), oldText: (c.oldText as string) ?? null, newText: String(c.newText ?? "") });
    else if (c.type === "terminal") text += (text ? "\n" : "") + "[terminal output]";
  }
  return { text, diffs };
}

function applyUpdate(items: Item[], u: Record<string, unknown>, at: number) {
  const last = items[items.length - 1];
  switch (u.sessionUpdate) {
    case "agent_message_chunk": {
      const t = textOf(u.content);
      if (last?.kind === "agent" && !last.done) items[items.length - 1] = { ...last, text: last.text + t };
      else items.push({ kind: "agent", id: nid(), text: t, done: false, at });
      break;
    }
    case "agent_thought_chunk": {
      const t = textOf(u.content);
      if (last?.kind === "thought") items[items.length - 1] = { ...last, text: last.text + t };
      else items.push({ kind: "thought", id: nid(), text: t });
      break;
    }
    case "tool_call": {
      closeAgent(items);
      const { text, diffs } = toolOutput(u.content);
      items.push({
        kind: "tool",
        id: nid(),
        toolCallId: String(u.toolCallId),
        title: String(u.title ?? "Tool"),
        toolKind: String(u.kind ?? "other"),
        status: String(u.status ?? "pending"),
        input: u.rawInput,
        output: text,
        diffs,
      });
      break;
    }
    case "tool_call_update": {
      for (let i = items.length - 1; i >= 0; i--) {
        const it = items[i];
        if (it.kind === "tool" && it.toolCallId === u.toolCallId) {
          const { text, diffs } = toolOutput(u.content);
          items[i] = {
            ...it,
            status: (u.status as string) ?? it.status,
            title: (u.title as string) ?? it.title,
            output: text || it.output,
            diffs: diffs.length ? diffs : it.diffs,
            input: u.rawInput ?? it.input,
          };
          break;
        }
      }
      break;
    }
    case "plan":
      items.push({ kind: "plan", id: nid(), entries: ((u.entries as { content: string; status: string }[]) ?? []).map((e) => ({ content: e.content, status: e.status })) });
      break;
    default:
      break;
  }
}

function closeAgent(items: Item[]) {
  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    if (it.kind === "agent" && !it.done) items[i] = { ...it, done: true };
  }
}

function onEnvelope(ev: CoreEvent) {
  const p = ev.payload as Payload;
  if (ev.kind === "direct") {
    if (p.type === "device_info" && ev.fromRole === "device") {
      setState((s) => {
        const prev = s.info[ev.from];
        // History replays older infos; keep the newest. Stored infos carry no load figures.
        if (prev && prev.at > ev.ts) return {};
        return { info: { ...s.info, [ev.from]: { hostname: p.hostname, os: p.os, agents: p.agents, version: p.version, load: p.load ?? prev?.load ?? null, policy: p.policy, at: ev.ts } } };
      });
    }
    if (p.type === "sessions_ended" && ev.fromRole === "device") {
      setState((s) => {
        const sessions = { ...s.sessions };
        for (const id of p.sessions) {
          const x = sessions[id];
          if (x && x.status !== "ended") {
            sessions[id] = {
              ...x,
              status: "ended",
              items: [
                ...x.items.map((it) => (it.kind === "permission" && it.state === "pending" ? { ...it, state: "denied" as const, reason: "the device restarted" } : it)),
                { kind: "note" as const, id: nid(), text: `Session ended: ${p.reason}.`, tone: "muted" as const },
              ],
            };
          }
        }
        return { sessions };
      });
    }
    return;
  }
  const sid = ev.session!;
  setState((s) => {
    const prev = s.sessions[sid];
    if (!prev && !ev.isOpen) return {};
    const at = ev.ts || Date.now();
    const sess: SessionState = prev
      ? { ...prev, items: [...prev.items], lastActivity: Math.max(prev.lastActivity, at) }
      : {
          id: sid,
          device: ev.device ?? "",
          agent: "",
          title: "",
          cwd: "",
          order: order++,
          status: "working",
          items: [],
          task: null,
          origin: null,
          openedBy: ev.mine ? "me" : ev.fromRole === "device" ? "orchestrator" : "client",
          lastActivity: at,
        };
    const author = ev.mine ? "You" : ev.fromRole === "device" ? "Orchestrator" : endpointName(s, ev.from);
    const items = sess.items;
    switch (p.type) {
      case "session_open":
        sess.agent = p.agent;
        sess.cwd = p.cwd;
        sess.title = p.title || p.prompt.split("\n")[0].slice(0, 80);
        sess.task = p.task;
        sess.origin = p.origin;
        items.push({ kind: "user", id: nid(), text: p.prompt, author, mine: ev.mine, at });
        break;
      case "prompt":
        closeAgent(items);
        items.push({ kind: "user", id: nid(), text: p.text, author, mine: ev.mine, at });
        sess.status = "working";
        break;
      case "agent_update":
        // Agents also send housekeeping updates between turns, so this doesn't
        // change status: only prompts start a turn and turn_end finishes it.
        for (const u of p.updates) applyUpdate(items, u as Record<string, unknown>, at);
        break;
      case "permission_request":
        closeAgent(items);
        items.push({
          kind: "permission",
          id: nid(),
          requestId: p.request_id,
          tool: p.tool,
          summary: p.summary,
          risk: p.risk,
          orchestrated: p.orchestrated,
          state: "pending",
        });
        break;
      case "permission_resolved":
      case "permission_response": {
        for (let i = items.length - 1; i >= 0; i--) {
          const it = items[i];
          if (it.kind === "permission" && it.requestId === p.request_id) {
            const allowed = p.decision === "allow";
            items[i] = { ...it, state: allowed ? "allowed" : "denied", reason: p.type === "permission_resolved" ? p.reason : it.reason };
            break;
          }
        }
        break;
      }
      case "turn_end":
        closeAgent(items);
        if (p.stop_reason === "cancelled") items.push({ kind: "note", id: nid(), text: "Stopped.", tone: "muted" });
        else if (p.stop_reason !== "end_turn") items.push({ kind: "note", id: nid(), text: `Turn ended: ${p.stop_reason.replace(/_/g, " ")}`, tone: "muted" });
        if (sess.status !== "ended") sess.status = "idle";
        break;
      case "cancel":
        if (!ev.mine) items.push({ kind: "note", id: nid(), text: `${author} asked the agent to stop.`, tone: "muted" });
        break;
      case "session_close":
        items.push({ kind: "note", id: nid(), text: `${author} closed this chat.`, tone: "muted" });
        break;
      case "session_end":
        closeAgent(items);
        sess.status = "ended";
        items.push({ kind: "note", id: nid(), text: p.summary && p.summary !== "closed" ? `Session ended: ${p.summary}` : "Session ended.", tone: "muted" });
        break;
      case "error":
        items.push({ kind: "note", id: nid(), text: p.message, tone: "error" });
        break;
      default:
        break;
    }
    return { sessions: { ...s.sessions, [sid]: sess } };
  });
}

onCoreEvent((e) => {
  switch (e.type) {
    case "connection":
      setState({ connection: e.state, connectionError: e.error });
      break;
    case "roster":
      setState({ roster: e.roster });
      break;
    case "presence":
      setState((s) => {
        const online = new Set(s.online);
        if (e.online) online.add(e.endpoint);
        else online.delete(e.endpoint);
        return { online };
      });
      break;
    case "presence-all":
      setState({ online: new Set(e.online) });
      break;
    case "envelope":
      onEnvelope(e.ev);
      break;
    case "enrol-pending":
      setState((s) => ({ enrolPending: [...s.enrolPending.filter((p) => p.token !== e.token), e] }));
      break;
    case "linked":
      setState({ phase: "member", me: { accountId: e.accountId, endpointId: e.endpointId, safetyCode: e.safetyCode } });
      break;
    case "removed":
      setState({ removed: true });
      break;
    case "warning":
      toast(e.message, "error");
      break;
  }
});

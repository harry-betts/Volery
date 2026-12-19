// UI state: everything the app shows, built from verified core events.
// A tiny external store (useSyncExternalStore) with rAF-batched notifications
// so loading history doesn't re-render per message.
//
// Sessions are built from durable **records** (ordered by their server index)
// plus a **live** overlay of streaming updates for the turn in progress, which
// is dropped piece by piece as the matching records arrive (ADR 0006).
// Device status, running sessions and pending approvals come from **slots**.

import { useRef, useSyncExternalStore } from "react";
import { type ConnectionState, type CoreEvent, type EnrolPending, type Me, type RosterView, core, onCoreEvent } from "../core";
import type { AgentInfo } from "../generated/AgentInfo";
import type { DevicePolicy } from "../generated/DevicePolicy";
import type { Load } from "../generated/Load";
import type { Health } from "../generated/Health";
import type { Payload } from "../generated/Payload";
import type { PendingApproval } from "../generated/PendingApproval";
import type { TaskOrigin } from "../generated/TaskOrigin";
import type { TaskSpec } from "../generated/TaskSpec";
import type { Controls } from "../components/Chat";
import "./notifications";

export interface DeviceInfo {
  hostname: string;
  os: string;
  agents: AgentInfo[];
  version: string;
  load: Load | null;
  policy: DevicePolicy;
  /** Uptime, free disk, failed services, updates waiting (voleryd 0.1.17+). */
  health?: Health;
  /** What this device's voleryd can do that older ones can't, e.g. "read_only". */
  capabilities?: string[];
  at: number;
}

type Diff = { path: string; oldText: string | null; newText: string };

export type Item =
  | {
      kind: "user";
      id: string;
      text: string;
      author: string;
      mine: boolean;
      at: number;
      images?: { mime_type: string; data: string }[];
      /** Own message on its way to the server ("pending") or that didn't get there
       * ("failed", with `error`): `retrySend` or `discardFailed` it by `localId`. */
      send?: "pending" | "failed";
      error?: string;
      localId?: string;
    }
  // `parent`: the tool call of the subagent (Claude's Task/Agent tool) that did it.
  | { kind: "agent"; id: string; text: string; done: boolean; at: number; parent?: string }
  | { kind: "thought"; id: string; text: string; at?: number; parent?: string }
  | {
      kind: "tool";
      id: string;
      at?: number;
      toolCallId: string;
      title: string;
      toolKind: string;
      status: string;
      input: unknown;
      output: string;
      diffs: Diff[];
      parent?: string;
      toolName?: string;
    }
  | { kind: "plan"; id: string; at?: number; entries: { content: string; status: string }[] }
  | {
      kind: "permission";
      id: string;
      at?: number;
      requestId: string;
      tool: string;
      summary: string;
      risk: "low" | "medium" | "high";
      orchestrated: boolean;
      state: "pending" | "allowed" | "denied";
      reason?: string;
      /** The ACP tool kind ("execute", "edit", …) and any proposed file changes. */
      toolKind?: string;
      diffs?: Diff[];
      /** The tool's arguments, when the summary doesn't already show what it does. */
      input?: string;
      /** From a device's approval report only: the chat's own copy, with diffs and arguments, isn't loaded. */
      partial?: boolean;
    }
  | { kind: "note"; id: string; text: string; tone: "muted" | "error" };

/** An item with its position in the session (record index; own unsent messages get fractions). */
type Placed = { idx: number; item: Item };

export interface SessionState {
  id: string;
  device: string;
  agent: string;
  /** What it's called: the name someone gave it, else `autoTitle`. */
  title: string;
  /** The title it was opened with (or its first line). */
  autoTitle: string;
  cwd: string;
  status: "working" | "idle" | "ended";
  /** Records, in order. */
  items: Item[];
  /** Streaming overlay for the turn in progress. */
  live: Item[];
  placed: Placed[];
  task: TaskSpec | null;
  origin: TaskOrigin | null;
  /** The agent may look but not change anything. */
  readOnly?: boolean;
  /** Started by the device for this scheduled check (its name). */
  schedule?: string;
  openedBy: "me" | "client" | "orchestrator";
  /** When it was opened (sender's clock, ms). */
  created: number;
  lastActivity: number;
  /** Records stored on the server. */
  count: number;
  /** Lowest record index loaded, or null before the first page. */
  oldest: number | null;
  /** A page of history was fetched (or we opened it here and saw it all). */
  loaded: boolean;
  /** Status from the session's own records (the device's live list overrides it). */
  recordStatus: "working" | "idle" | "ended";
  /** The agent's modes, options (model…) and slash commands. */
  controls: Controls | null;
  controlsIdx: number;
  /** Resolutions seen before their request (paging can split them). */
  resolutions: Record<string, { allowed: boolean; reason?: string }>;
}

export interface State {
  phase: "loading" | "setup" | "member";
  setup: { serverName?: string; signup?: string; hasAccounts?: boolean; error?: string; notice?: string };
  me: Me | null;
  connection: ConnectionState;
  connectionError?: string;
  roster: RosterView | null;
  online: Set<string>;
  info: Record<string, DeviceInfo>;
  /** Per device: its running sessions and their state ("working" | "idle" | "waiting"). */
  deviceLive: Record<string, Record<string, string>>;
  /** Per device: permission questions waiting for a person. */
  approvals: Record<string, PendingApproval[]>;
  sessions: Record<string, SessionState>;
  moreSessions: boolean;
  enrolPending: EnrolPending[];
  toasts: { id: number; text: string; tone: "info" | "error" }[];
  removed: boolean;
  /** Notes per device, synced between your browsers (encrypted). */
  notes: Record<string, string>;
  /** When each note was last edited (Unix ms), for merging. */
  noteAt: Record<string, number>;
  /** Per session: how many of its records this browser has shown (for unread). */
  seen: Record<string, number>;
}

const SEEN_KEY = "volery-seen-records";
/** `seen` value for chats read before seen-counts existed: read up to whatever they have. */
const SEEN_LEGACY = -1;

function loadSeen(): Record<string, number> {
  try {
    const seen = JSON.parse(localStorage.getItem(SEEN_KEY) ?? "{}") as Record<string, number>;
    // Older versions kept the time each chat was read; count those as read.
    const legacy = JSON.parse(localStorage.getItem("volery-seen") ?? "{}") as Record<string, number>;
    for (const id of Object.keys(legacy)) seen[id] ??= SEEN_LEGACY;
    localStorage.removeItem("volery-seen");
    return seen;
  } catch {
    return {};
  }
}

/** Saves the seen map, keeping the 500 most recently updated entries. */
function saveSeen(seen: Record<string, number>): Record<string, number> {
  const ids = Object.keys(seen);
  const kept = ids.length > 500 ? Object.fromEntries(ids.slice(ids.length - 500).map((id) => [id, seen[id]])) : seen;
  localStorage.setItem(SEEN_KEY, JSON.stringify(kept));
  shareSeen(kept);
  return kept;
}

// What you've read and cleared is shared with your other browsers and apps as notes
// (`seen:<chat>` / `cleared:<chat>` = how many records), so reading on your phone reads
// it on your desktop. Counts only grow: the larger one wins.
const SEEN_NOTE = "seen:";
const CLEARED_NOTE = "cleared:";
const sharedSeen = new Map<string, number>();
function shareSeen(seen: Record<string, number>) {
  const changed = Object.entries(seen).filter(([id, n]) => n > 0 && (sharedSeen.get(id) ?? 0) < n);
  if (!changed.length) return;
  for (const [id, n] of changed) sharedSeen.set(id, n);
  // After the state update that's saving them.
  queueMicrotask(() => {
    for (const [id, n] of changed) setNote(SEEN_NOTE + id, String(n));
  });
}
/** `seen` with whatever your other browsers have read. */
function mergeSeen(seen: Record<string, number>, notes: Record<string, string>): Record<string, number> {
  let out = seen;
  for (const [k, v] of Object.entries(notes)) {
    if (!k.startsWith(SEEN_NOTE)) continue;
    const id = k.slice(SEEN_NOTE.length);
    const n = Number(v);
    if (!(n > 0) || out[id] === SEEN_LEGACY) continue;
    sharedSeen.set(id, Math.max(sharedSeen.get(id) ?? 0, n));
    if ((out[id] ?? 0) < n) out = withSeen(out, id, n);
  }
  return out === seen ? seen : saveSeen(out);
}
const isCount = (k: string) => k.startsWith(SEEN_NOTE) || k.startsWith(CLEARED_NOTE);

/** `seen` with `id` set to `n` (moved to the end, so trimming drops the stalest). */
function withSeen(seen: Record<string, number>, id: string, n: number): Record<string, number> {
  const next = { ...seen };
  delete next[id];
  next[id] = n;
  return next;
}

let state: State = {
  phase: "loading",
  setup: {},
  me: null,
  connection: "connecting",
  roster: null,
  online: new Set(),
  info: {},
  deviceLive: {},
  approvals: {},
  sessions: {},
  moreSessions: false,
  enrolPending: [],
  toasts: [],
  removed: false,
  notes: {},
  noteAt: {},
  seen: loadSeen(),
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

/** Structural equality a few levels deep: selectors may build fresh arrays
 * and objects (of stable store values) without causing re-renders. */
function shallowEqual(a: unknown, b: unknown, depth = 3): boolean {
  if (Object.is(a, b)) return true;
  if (depth === 0 || typeof a !== "object" || typeof b !== "object" || !a || !b) return false;
  if (a instanceof Set && b instanceof Set) return a.size === b.size && [...a].every((x) => b.has(x));
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((x, i) => shallowEqual(x, b[i], depth - 1));
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => shallowEqual((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k], depth - 1));
}

export function subscribe(cb: () => void) {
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

/** Drops a session from view (after deleting it on the server). */
export function forgetSession(id: string) {
  setState((s) => {
    const sessions = { ...s.sessions };
    delete sessions[id];
    return { sessions };
  });
}

/** A tool call's arguments as text, unless it's a command or file the summary already shows. */
function unshownInput(args: unknown, summary: string): string | undefined {
  const raw = (args as { rawInput?: unknown } | null)?.rawInput;
  if (!raw || typeof raw !== "object" || !Object.keys(raw).length) return undefined;
  const r = raw as Record<string, unknown>;
  const shown = [r.command, r.cmd, r.path, r.file_path, r.abs_path].map((v) => (Array.isArray(v) ? v.join(" ") : v)).filter((v): v is string => typeof v === "string" && !!v);
  if (shown.some((v) => summary.includes(v))) return undefined;
  return JSON.stringify(raw, null, 2);
}

/** Notes are kept encrypted with the browser's keys (not in plain localStorage). */
// A chat someone renamed is a note keyed `chat:<id>` (so it syncs and is kept encrypted like the
// device notes, and older browsers pass it along untouched). An empty one means "named by Volery".
const CHAT_NAME = "chat:";
const givenName = (notes: Record<string, string>, session: string) => notes[CHAT_NAME + session]?.trim() ?? "";

/** The sessions with their names from `notes`. */
function withGivenNames(sessions: Record<string, SessionState>, notes: Record<string, string>): Record<string, SessionState> {
  let out = sessions;
  for (const x of Object.values(sessions)) {
    const title = givenName(notes, x.id) || x.autoTitle;
    if (title && title !== x.title) out = { ...out, [x.id]: { ...x, title } };
  }
  return out;
}

/** Renames a chat in all your browsers. An empty (or the original) name goes back to the automatic one. */
export function renameChat(session: string, name: string) {
  const clean = name.replace(/\s+/g, " ").trim().slice(0, 120);
  const x = state.sessions[session];
  setNote(CHAT_NAME + session, x && clean === x.autoTitle ? "" : clean);
}

function saveNotes(notes: Record<string, string>, noteAt: Record<string, number>) {
  void core.writeNotes(JSON.stringify({ notes, noteAt })).catch(() => {});
}

/** Loads the saved notes (and moves ones an older version left in localStorage). */
async function loadSavedNotes() {
  const legacy = {
    notes: JSON.parse(localStorage.getItem("volery-notes") ?? "{}") as Record<string, string>,
    noteAt: JSON.parse(localStorage.getItem("volery-notes-at") ?? "{}") as Record<string, number>,
  };
  let saved = { notes: {} as Record<string, string>, noteAt: {} as Record<string, number> };
  try {
    const { json } = await core.readNotes();
    if (json) saved = JSON.parse(json);
  } catch {
    return;
  }
  setState((s) => {
    const notes = { ...legacy.notes, ...saved.notes };
    const noteAt = { ...legacy.noteAt, ...saved.noteAt };
    // What was typed since startup wins.
    for (const [d, text] of Object.entries(s.notes)) if ((s.noteAt[d] ?? 0) >= (noteAt[d] ?? 0)) ((notes[d] = text), (noteAt[d] = s.noteAt[d] ?? 0));
    saveNotes(notes, noteAt);
    return { notes, noteAt, sessions: withGivenNames(s.sessions, notes), seen: mergeSeen(s.seen, notes) };
  });
  localStorage.removeItem("volery-notes");
  localStorage.removeItem("volery-notes-at");
}
void loadSavedNotes();

let notesTimer: ReturnType<typeof setTimeout> | null = null;
/** Shares this browser's notes with your other browsers (debounced). */
function publishNotes() {
  if (notesTimer) clearTimeout(notesTimer);
  notesTimer = setTimeout(() => {
    const s = getState();
    const all = Object.entries(s.notes).map(([device, text]) => ({ device, text, at: s.noteAt[device] ?? 0 }));
    // Read and cleared marks of the newest 1000 chats are enough.
    const marks = all.filter((n) => isCount(n.device)).sort((a, b) => b.at - a.at);
    const drop = new Set(marks.slice(1000).map((n) => n.device));
    const notes = all.filter((n) => !drop.has(n.device));
    void core.publishNotes(notes).catch(() => {});
  }, 1200);
}

export function setNote(device: string, text: string) {
  setState((s) => {
    const notes = { ...s.notes, [device]: text };
    const noteAt = { ...s.noteAt, [device]: Date.now() };
    saveNotes(notes, noteAt);
    return { notes, noteAt, sessions: withGivenNames(s.sessions, notes) };
  });
  publishNotes();
}

/** Marks a session as read up to its latest record. (The second argument is
 * ignored: reading is tracked by record count, which doesn't depend on clocks.) */
export function markSeen(id: string, _at?: number) {
  setState((s) => {
    const x = s.sessions[id];
    if (!x || (s.seen[id] ?? 0) >= x.count) return {};
    return { seen: saveSeen(withSeen(s.seen, id, x.count)) };
  });
}

/** Messages waiting for the server's answer (or failed), by `localId`. */
const outbox = new Map<string, { session: string; payload: Payload; prevStatus: SessionState["recordStatus"]; warned?: boolean }>();

/** Sends a failed message again. Never rejects: a new failure shows on the message. */
export async function retrySend(session: string, localId: string): Promise<void> {
  const o = outbox.get(localId);
  if (!o) return;
  // No answer isn't the same as not delivered.
  const item = state.sessions[session]?.items.find((i) => i.kind === "user" && i.localId === localId) as { error?: string } | undefined;
  // Asked in the app: window.confirm doesn't wait for an answer in the desktop app.
  if (!o.warned && /timed out|didn.t answer|connection lost/i.test(item?.error ?? "")) {
    o.warned = true;
    toast("This message may have arrived already. Press Retry again to send it anyway.", "error");
    return;
  }
  discardFailed(session, localId);
  await core.sendInSession(o.session, o.payload).catch(() => {});
}

/** Removes a failed message from the chat. */
export function discardFailed(session: string, localId: string) {
  outbox.delete(localId);
  setState((s) => {
    const x = s.sessions[session];
    if (!x) return {};
    const placed = x.placed.filter((p) => !(p.item.kind === "user" && p.item.localId === localId));
    return { sessions: { ...s.sessions, [session]: { ...x, placed, items: placed.map((p) => p.item) } } };
  });
}

export function timeAgo(ms: number) {
  const s = Math.round((Date.now() - ms) / 1000);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  const d = Math.round(s / 86400);
  return d === 1 ? "yesterday" : `${d} days ago`;
}

// ------------------------------------------------------------ derived --

/** Terminals are sessions too, but not chats. */
export function isChat(x: SessionState) {
  return x.agent !== "terminal";
}

/** Taken out of the inbox (until it has something new). */
export function isCleared(s: State, x: SessionState) {
  return x.count > 0 && (Number(s.notes[CLEARED_NOTE + x.id]) || 0) >= x.count;
}

/** Clears chats from the inbox, in all your browsers, and marks them read. They come back when they have something new. */
export function clearFromInbox(ids: string[]) {
  for (const id of ids) {
    const x = state.sessions[id];
    if (!x) continue;
    markSeen(id);
    setNote(CLEARED_NOTE + id, String(x.count));
  }
}

/** Has records this browser hasn't shown. Not for terminals or the orchestrator's own chats. */
export function isUnread(s: State, x: SessionState) {
  const seen = s.seen[x.id] ?? 0;
  return seen !== SEEN_LEGACY && x.count > seen && isChat(x) && x.openedBy !== "orchestrator";
}

/** Last thing the agent said, for previews. */
export function lastAgentText(x: SessionState): string {
  for (let i = x.items.length - 1; i >= 0; i--) {
    const it = x.items[i];
    if (it.kind === "agent") return it.text;
  }
  return "";
}

export function endpointName(s: State, id: string | null | undefined): string {
  if (!id) return "Unknown";
  return s.roster?.endpoints.find((e) => e.id === id)?.name ?? "Unknown device";
}

export function liveDevices(s: State) {
  return (s.roster?.endpoints ?? []).filter((e) => e.role === "device" && !e.revoked);
}

export type Approval = { session: Pick<SessionState, "id" | "device" | "title">; item: Extract<Item, { kind: "permission" }> };

/** Everything waiting for a decision, from the devices' approval slots (so it
 * works without loading each session's history). */
export function pendingApprovals(s: State): Approval[] {
  const out: Approval[] = [];
  for (const [device, list] of Object.entries(s.approvals)) {
    // A removed device's last report: nothing there can be answered any more.
    if (s.roster && !s.roster.endpoints.some((e) => e.id === device && !e.revoked)) continue;
    for (const a of list) {
      const sess = s.sessions[a.session];
      // Prefer the session's own item: it updates the moment we answer.
      const own = sess?.items.find((i): i is Extract<Item, { kind: "permission" }> => i.kind === "permission" && i.requestId === a.request_id);
      if (own && own.state !== "pending") continue;
      out.push({
        session: { id: a.session, device, title: sess?.title ?? "" },
        item: own ?? {
          kind: "permission",
          partial: true,
          id: `${a.session}:${a.request_id}`,
          requestId: a.request_id,
          tool: a.tool,
          summary: a.summary,
          risk: a.risk,
          orchestrated: a.orchestrated,
          state: "pending",
        },
      });
    }
  }
  return out;
}

// ------------------------------------------------------------ reducer --

let itemSeq = 0;
const nid = () => `i${itemSeq++}`;

function textOf(content: unknown): string {
  const c = content as { type?: string; text?: string } | undefined;
  return c?.type === "text" && typeof c.text === "string" ? c.text : "";
}

function toolOutput(content: unknown): { text: string; diffs: Diff[] } {
  let text = "";
  const diffs: Diff[] = [];
  for (const c of (Array.isArray(content) ? content : []) as Record<string, unknown>[]) {
    if (c.type === "content") text += (text ? "\n" : "") + textOf(c.content);
    else if (c.type === "diff") diffs.push({ path: String(c.path ?? ""), oldText: (c.oldText as string) ?? null, newText: String(c.newText ?? "") });
    else if (c.type === "terminal") text += (text ? "\n" : "") + "[terminal output]";
  }
  return { text, diffs };
}

/** Claude's ACP adapter marks what a subagent does with its Task tool call's id. */
function claudeMeta(u: Record<string, unknown>): { parent?: string; toolName?: string } {
  const m = (u._meta as { claudeCode?: { parentToolUseId?: unknown; toolName?: unknown } } | undefined)?.claudeCode;
  return {
    parent: typeof m?.parentToolUseId === "string" && m.parentToolUseId ? m.parentToolUseId : undefined,
    toolName: typeof m?.toolName === "string" ? m.toolName : undefined,
  };
}

/** The last item from the same speaker (the agent, or one subagent): several subagents stream at once. */
function lastOf(items: Item[], parent: string | undefined): number {
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if ((it as { parent?: string }).parent === parent && it.kind !== "plan") return i;
  }
  return -1;
}

/** Applies one streaming ACP update to the live overlay. */
function applyLive(items: Item[], u: Record<string, unknown>, at: number) {
  const { parent, toolName } = claudeMeta(u);
  const li = lastOf(items, parent);
  const last = li >= 0 ? items[li] : undefined;
  switch (u.sessionUpdate) {
    case "agent_message_chunk": {
      const t = textOf(u.content);
      if (last?.kind === "agent") items[li] = { ...last, text: last.text + t };
      else items.push({ kind: "agent", id: nid(), text: t, done: false, at, parent });
      break;
    }
    case "agent_thought_chunk": {
      const t = textOf(u.content);
      if (last?.kind === "thought") items[li] = { ...last, text: last.text + t };
      else items.push({ kind: "thought", id: nid(), text: t, parent });
      break;
    }
    case "tool_call": {
      const { text, diffs } = toolOutput(u.content);
      items.push({
        parent,
        toolName,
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
    case "plan": {
      const entries = ((u.entries as { content: string; status: string }[]) ?? []).map((e) => ({ content: e.content, status: e.status }));
      const i = items.findIndex((x) => x.kind === "plan");
      if (i >= 0) items[i] = { kind: "plan", id: items[i].id, entries };
      else items.push({ kind: "plan", id: nid(), entries });
      break;
    }
    default:
      break;
  }
}

/** Places `item` at record position `idx`, keeping the list ordered. */
function place(sess: SessionState, idx: number, item: Item) {
  const p = sess.placed;
  let i = p.length;
  while (i > 0 && p[i - 1].idx > idx) i--;
  p.splice(i, 0, { idx, item });
}

function findPermission(sess: SessionState, requestId: string): number {
  for (let i = sess.placed.length - 1; i >= 0; i--) {
    const it = sess.placed[i].item;
    if (it.kind === "permission" && it.requestId === requestId) return i;
  }
  return -1;
}

const LIVE_STATUS: Record<string, SessionState["status"]> = { working: "working", waiting: "working", idle: "idle" };

/** The device's own list of running sessions is the truth about what's alive. */
function withStatus(s: State, sess: SessionState): SessionState {
  let status = sess.recordStatus;
  const live = s.deviceLive[sess.device];
  if (status !== "ended" && live) {
    const st = live[sess.id];
    if (st) status = LIVE_STATUS[st] ?? "working";
    // Not running on the device (and not just opened): it's over.
    else if (Date.now() - sess.lastActivity > 30_000) status = "ended";
  }
  // An offline device runs nothing, whatever its last list said (it may have
  // lost power mid-turn). Terminals are never an agent at work.
  if (status === "working" && (!s.online.has(sess.device) || sess.agent === "terminal")) status = "idle";
  return status === sess.status ? sess : { ...sess, status };
}

/** Re-derives statuses (presence changed, or time passed); null if none changed. */
function restatus(s: State, device?: string): Record<string, SessionState> | null {
  let sessions: Record<string, SessionState> | null = null;
  for (const x of Object.values(s.sessions)) {
    if (device !== undefined && x.device !== device) continue;
    const y = withStatus(s, x);
    if (y !== x) (sessions ??= { ...s.sessions })[x.id] = y;
  }
  return sessions;
}

// "Just opened" sessions missing from their device's list end after 30 s:
// look again now and then, since no event may arrive to prompt it.
setInterval(() => {
  const sessions = restatus(state);
  if (sessions) setState({ sessions });
}, 10_000);

function newSession(id: string, ev: CoreEvent): SessionState {
  return {
    id,
    device: ev.device ?? "",
    agent: "",
    title: "",
    autoTitle: "",
    cwd: "",
    status: "idle",
    items: [],
    live: [],
    placed: [],
    task: null,
    origin: null,
    openedBy: ev.mine ? "me" : ev.fromRole === "device" ? "orchestrator" : "client",
    created: ev.ts || Date.now(),
    lastActivity: ev.ts || Date.now(),
    count: 0,
    oldest: null,
    loaded: !!ev.local && ev.isOpen,
    // Only a chat we just opened here is known to be starting; one from the
    // index is whatever its device's list says.
    recordStatus: ev.local && ev.isOpen ? "working" : "idle",
    controls: null,
    controlsIdx: -1,
    resolutions: {},
  };
}

function onSlot(ev: CoreEvent) {
  const p = ev.payload as Payload;
  if (p.type === "device_notes" && ev.fromRole === "client") {
    // Another browser's notes: keep the newest edit of each.
    setState((s) => {
      let changed = false;
      const notes = { ...s.notes };
      const noteAt = { ...s.noteAt };
      for (const n of p.notes) {
        if (isCount(n.device)) {
          // Read and cleared counts only grow.
          if (Number(n.text) > (Number(notes[n.device]) || 0)) {
            notes[n.device] = n.text;
            noteAt[n.device] = Math.max(n.at, noteAt[n.device] ?? 0);
            changed = true;
          }
        } else if (n.at > (noteAt[n.device] ?? 0)) {
          notes[n.device] = n.text;
          noteAt[n.device] = n.at;
          changed = true;
        }
      }
      if (!changed) return {};
      saveNotes(notes, noteAt);
      return { notes, noteAt, sessions: withGivenNames(s.sessions, notes), seen: mergeSeen(s.seen, notes) };
    });
    return;
  }
  if (ev.fromRole !== "device") return;
  const dev = ev.from;
  if (p.type === "device_info") {
    setState((s) => ({
      info: {
        ...s.info,
        [dev]: { hostname: p.hostname, os: p.os, agents: p.agents, version: p.version, load: p.load, policy: p.policy, health: p.health, capabilities: p.capabilities, at: ev.ts },
      },
    }));
  } else if (p.type === "live_sessions") {
    setState((s) => {
      const deviceLive = { ...s.deviceLive, [dev]: Object.fromEntries(p.sessions.map((x) => [x.id, x.state])) };
      const next = { ...s, deviceLive };
      const sessions = { ...s.sessions };
      for (const x of Object.values(sessions)) if (x.device === dev) sessions[x.id] = withStatus(next, x);
      return { deviceLive, sessions };
    });
  } else if (p.type === "pending_approvals") {
    setState((s) => ({ approvals: { ...s.approvals, [dev]: p.approvals } }));
  }
}

function onSessionEnvelope(ev: CoreEvent) {
  const p = ev.payload as Payload;
  const sid = ev.session!;
  setState((s) => {
    const prev = s.sessions[sid];
    if (!prev && !ev.isOpen) return {};
    const at = ev.ts || Date.now();
    const sess: SessionState = prev ? { ...prev, placed: [...prev.placed], live: [...prev.live], resolutions: { ...prev.resolutions } } : newSession(sid, ev);
    sess.lastActivity = Math.max(sess.lastActivity, at);
    if (!sess.device && ev.device) sess.device = ev.device;

    if (ev.kind === "live") {
      if (p.type === "agent_update") for (const u of p.updates) applyLive(sess.live, u as Record<string, unknown>, at);
      if (sess.recordStatus !== "ended") sess.recordStatus = "working";
      sess.items = sess.placed.map((x) => x.item);
      return { sessions: { ...s.sessions, [sid]: withStatus(s, sess) } };
    }

    const maxIdx = sess.placed.length ? sess.placed[sess.placed.length - 1].idx : -1;
    // Our own messages aren't echoed back: place them right after what we have.
    const idx = ev.index ?? (ev.isOpen ? 0 : Math.floor(maxIdx) + 0.5);
    const isNew = idx > maxIdx;
    let seen = s.seen;
    if (ev.index !== null) {
      const before = sess.count;
      sess.count = Math.max(sess.count, ev.index + 1);
      sess.oldest = sess.oldest === null ? ev.index : Math.min(sess.oldest, ev.index);
      if (sess.count > before) {
        // A new record is activity even if its sender's clock is behind ours.
        if (sess.lastActivity === (prev?.lastActivity ?? -1)) sess.lastActivity += 1;
        // Our own records never make a chat unread.
        if (ev.mine && (seen[sid] ?? 0) >= before) seen = saveSeen(withSeen(seen, sid, sess.count));
      }
    }
    const own = ev.pending ? { send: "pending" as const, localId: ev.envelopeId } : {};
    if (ev.pending) outbox.set(ev.envelopeId, { session: sid, payload: p, prevStatus: prev?.recordStatus ?? "idle" });
    const author = ev.mine ? "You" : ev.fromRole === "device" ? "Orchestrator" : endpointName(s, ev.from);
    const dropLive = (pred: (i: Item) => boolean) => {
      if (isNew) sess.live = sess.live.filter((i) => !pred(i));
    };
    switch (p.type) {
      case "session_open":
        sess.agent = p.agent;
        sess.cwd = p.cwd;
        sess.autoTitle = p.title || p.prompt.split("\n")[0].slice(0, 80);
        sess.title = givenName(s.notes, sid) || sess.autoTitle;
        sess.task = p.task;
        sess.origin = p.origin;
        sess.readOnly = !!p.read_only;
        sess.schedule = p.schedule ?? undefined;
        place(sess, idx, { kind: "user", id: nid(), text: p.prompt, author, mine: ev.mine, at, ...own });
        break;
      case "prompt":
        place(sess, idx, { kind: "user", id: nid(), text: p.text, author, mine: ev.mine, at, images: p.images?.length ? p.images : undefined, ...own });
        if (isNew) sess.recordStatus = "working";
        break;
      case "session_controls":
        if (idx >= sess.controlsIdx) {
          sess.controlsIdx = idx;
          sess.controls = {
            modes: (p.modes as Controls["modes"]) ?? null,
            configOptions: (p.config_options as Controls["configOptions"]) ?? null,
            commands: (p.commands as Controls["commands"]) ?? null,
          };
        }
        break;
      case "agent_message":
        place(sess, idx, { kind: "agent", id: nid(), text: p.text, done: true, at, parent: p.parent });
        dropLive((i) => i.kind === "agent" && i.parent === p.parent);
        break;
      case "thought":
        place(sess, idx, { kind: "thought", id: nid(), text: p.text, at, parent: p.parent });
        dropLive((i) => i.kind === "thought" && i.parent === p.parent);
        break;
      case "tool_call":
        place(sess, idx, {
          parent: p.parent,
          at,
          kind: "tool",
          id: nid(),
          toolCallId: p.tool_call_id,
          title: p.title,
          toolKind: p.kind,
          status: p.status,
          input: p.input,
          output: p.output,
          diffs: p.diffs.map((d) => ({ path: d.path, oldText: d.old_text, newText: d.new_text })),
        });
        dropLive((i) => i.kind === "tool" && i.toolCallId === p.tool_call_id);
        break;
      case "plan":
        place(sess, idx, { kind: "plan", id: nid(), at, entries: p.entries });
        dropLive((i) => i.kind === "plan");
        break;
      case "permission_request": {
        const early = sess.resolutions[p.request_id];
        place(sess, idx, {
          kind: "permission",
          id: nid(),
          at,
          requestId: p.request_id,
          tool: p.tool,
          summary: p.summary,
          risk: p.risk,
          orchestrated: p.orchestrated,
          state: early ? (early.allowed ? "allowed" : "denied") : "pending",
          reason: early?.reason,
          toolKind: typeof (p.args as { kind?: unknown } | null)?.kind === "string" ? (p.args as { kind: string }).kind : undefined,
          diffs: toolOutput((p.args as { content?: unknown } | null)?.content).diffs,
          input: unshownInput(p.args, p.summary),
        });
        dropLive((i) => i.kind === "agent");
        break;
      }
      case "permission_resolved":
      case "permission_response": {
        const allowed = p.decision === "allow";
        const reason = p.type === "permission_resolved" ? p.reason : undefined;
        const i = findPermission(sess, p.request_id);
        // The device's word is final: a browser's answer that came too late changes nothing.
        const tooLate =
          p.type === "permission_response" && (i >= 0 ? (sess.placed[i].item as Extract<Item, { kind: "permission" }>).state !== "pending" : !!sess.resolutions[p.request_id]);
        if (tooLate) break;
        if (i >= 0) {
          const it = sess.placed[i].item as Extract<Item, { kind: "permission" }>;
          sess.placed[i] = { idx: sess.placed[i].idx, item: { ...it, state: allowed ? "allowed" : "denied", reason: reason ?? it.reason } };
        } else sess.resolutions[p.request_id] = { allowed, reason };
        break;
      }
      case "turn_end":
        if (p.stop_reason === "cancelled") place(sess, idx, { kind: "note", id: nid(), text: "Stopped.", tone: "muted" });
        else if (p.stop_reason !== "end_turn") place(sess, idx, { kind: "note", id: nid(), text: `Turn ended: ${p.stop_reason.replace(/_/g, " ")}`, tone: "muted" });
        if (isNew) {
          sess.live = [];
          if (sess.recordStatus !== "ended") sess.recordStatus = "idle";
        }
        break;
      case "cancel":
        if (!ev.mine) place(sess, idx, { kind: "note", id: nid(), text: `${author} asked the agent to stop.`, tone: "muted" });
        break;
      case "session_close":
        place(sess, idx, { kind: "note", id: nid(), text: `${author} closed this chat.`, tone: "muted" });
        break;
      case "session_end":
        place(sess, idx, { kind: "note", id: nid(), text: p.summary && p.summary !== "closed" ? `Session ended: ${p.summary}` : "Session ended.", tone: "muted" });
        sess.recordStatus = "ended";
        sess.live = [];
        break;
      case "error":
        place(sess, idx, { kind: "note", id: nid(), text: p.message, tone: "error" });
        break;
      default:
        break;
    }
    sess.items = sess.placed.map((x) => x.item);
    return { sessions: { ...s.sessions, [sid]: withStatus(s, sess) }, seen };
  });
}

/** Our own message reached the server: it's an ordinary record at `index` now. */
function onSent(session: string, localId: string, index: number) {
  outbox.delete(localId);
  setState((s) => {
    const x = s.sessions[session];
    if (!x) return {};
    const sess: SessionState = { ...x, placed: [...x.placed] };
    const i = sess.placed.findIndex((p) => p.item.kind === "user" && p.item.localId === localId);
    if (i >= 0) {
      const { item } = sess.placed[i];
      sess.placed.splice(i, 1);
      place(sess, index, { ...item, send: undefined, error: undefined, localId: undefined } as Item);
    }
    const before = sess.count;
    sess.count = Math.max(sess.count, index + 1);
    sess.oldest = sess.oldest === null ? index : Math.min(sess.oldest, index);
    sess.items = sess.placed.map((p) => p.item);
    let seen = s.seen;
    if (sess.count > before && (seen[session] ?? 0) >= before) seen = saveSeen(withSeen(seen, session, sess.count));
    return { sessions: { ...s.sessions, [session]: withStatus(s, sess) }, seen };
  });
}

/** Our own message didn't reach the server. */
function onSendFailed(session: string, localId: string, open: boolean, error: string) {
  const o = outbox.get(localId);
  setState((s) => {
    const x = s.sessions[session];
    if (!x) return {};
    if (open) {
      // The chat itself was never created.
      outbox.delete(localId);
      const sessions = { ...s.sessions };
      delete sessions[session];
      return { sessions };
    }
    const placed = x.placed.map((p) => (p.item.kind === "user" && p.item.localId === localId ? { idx: p.idx, item: { ...p.item, send: "failed" as const, error } } : p));
    // The agent never got it, so it isn't working on it.
    const recordStatus = x.recordStatus === "working" && o && o.prevStatus !== "working" ? o.prevStatus : x.recordStatus;
    return { sessions: { ...s.sessions, [session]: withStatus(s, { ...x, placed, items: placed.map((p) => p.item), recordStatus }) } };
  });
}

function onEnvelope(ev: CoreEvent) {
  if (ev.kind === "slot") onSlot(ev);
  else if (ev.kind === "session" || ev.kind === "live") onSessionEnvelope(ev);
}

onCoreEvent((e) => {
  switch (e.type) {
    case "connection":
      setState({ connection: e.state, connectionError: e.error });
      break;
    case "roster":
      setState((s) => ({ roster: e.roster, removed: s.removed || e.roster.endpoints.some((x) => x.isMe && x.revoked) }));
      break;
    case "presence":
      setState((s) => {
        const online = new Set(s.online);
        if (e.online) online.add(e.endpoint);
        else online.delete(e.endpoint);
        const sessions = restatus({ ...s, online }, e.endpoint);
        return sessions ? { online, sessions } : { online };
      });
      break;
    case "presence-all":
      setState((s) => {
        const online = new Set(e.online);
        const sessions = restatus({ ...s, online });
        return sessions ? { online, sessions } : { online };
      });
      break;
    case "envelope":
      onEnvelope(e.ev);
      break;
    case "sessions":
      setState((s) => {
        const sessions = { ...s.sessions };
        let seen = s.seen;
        for (const m of e.metas) {
          const x = sessions[m.session];
          if (x) sessions[m.session] = withStatus(s, { ...x, count: Math.max(x.count, m.count), lastActivity: Math.max(x.lastActivity, m.updated) });
          // Read before seen-counts existed: read up to what it has now.
          if (seen[m.session] === SEEN_LEGACY) seen = withSeen(seen, m.session, m.count);
        }
        if (seen !== s.seen) seen = saveSeen(seen);
        return { sessions, moreSessions: e.more, seen };
      });
      break;
    case "history":
      setState((s) => {
        const x = s.sessions[e.session];
        if (!x) return {};
        const count = Math.max(x.count, e.count);
        const seen = s.seen[e.session] === SEEN_LEGACY ? saveSeen(withSeen(s.seen, e.session, count)) : s.seen;
        return {
          sessions: { ...s.sessions, [e.session]: withStatus(s, { ...x, loaded: true, count, oldest: x.oldest === null ? e.oldest : Math.min(x.oldest, e.oldest) }) },
          seen,
        };
      });
      break;
    case "sent":
      onSent(e.session, e.envelopeId, e.index);
      break;
    case "send-failed":
      onSendFailed(e.session, e.envelopeId, e.open, e.error);
      break;
    case "link-expired":
      // The setup screen shows it next to the code.
      if (getState().phase !== "setup") toast("The link code expired. Get a new one.", "error");
      break;
    case "fatal":
      if (getState().phase === "loading") setState({ phase: "setup", setup: { error: e.message } });
      else {
        setState({ connection: "offline", connectionError: e.message });
        toast(e.message, "error");
      }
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

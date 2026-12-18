/// <reference lib="webworker" />
// The client runtime. Owns the WebSocket, local key storage and the Rust core
// (WebAssembly). The UI thread only ever sees decrypted, verified events.
//
//   UI ──rpc──▶ worker ──frames──▶ server
//   UI ◀─events── worker ◀─frames── server

import init, { Client, LinkRequest, decodeServerFrame, frameFetchBackup, recoverClient } from "./pkg/volery_core_wasm.js";
import type { Payload } from "../generated/Payload";
import type { TaskSpec } from "../generated/TaskSpec";
import type { CoreEvent, RosterView, RpcMethods, SessionMeta, WorkerEvent } from "./types";
import { STORAGE_UNREADABLE } from "./types";

const ready = init();
let client: Client | null = null;
let link: LinkRequest | null = null;
let serverUrl = "";
/** Release signing key the server advertises; join codes pin it for devices. */
let releaseKey: string | null = null;
/** The server's VAPID key: undefined until the first connect has asked. */
let pushKey: string | null | undefined = undefined;
/** The server's version, as of the last connection. */
let serverVersion: string | null = null;
type PushSub = { endpoint: string; p256dh: string; auth: string };

/** Registers this browser's push endpoint and (re)sends its subscription to
 * every current device; done on connect, so devices added later get it too. */
async function publishPush(sub: PushSub | null, previous?: string) {
  if (sub) await request((id) => Client.frameRegisterPush(id, sub.endpoint, true));
  if (previous && previous !== sub?.endpoint) await request((id) => Client.frameRegisterPush(id, previous, false)).catch(() => {});
  await send(client!.sealPushSlot(sub?.endpoint ?? "", sub?.p256dh ?? "", sub?.auth ?? ""));
}

// ---------------------------------------------------------------- storage --
// Secrets live in IndexedDB, sealed with a non-extractable AES-GCM key that is
// itself stored in IndexedDB (structured-cloned CryptoKey). It stops casual
// extraction of the raw key material; it does not stop a compromised browser.

let dbPromise: Promise<IDBDatabase> | null = null;

/** One connection for the worker's lifetime (closed if a newer tab upgrades the schema). */
function idb(): Promise<IDBDatabase> {
  dbPromise ??= new Promise<IDBDatabase>((res, rej) => {
    const r = indexedDB.open("volery", 2);
    r.onupgradeneeded = () => {
      if (!r.result.objectStoreNames.contains("kv")) r.result.createObjectStore("kv");
      // Encrypted, signed envelopes of recently viewed chats (never plaintext).
      if (!r.result.objectStoreNames.contains("history")) r.result.createObjectStore("history");
    };
    r.onsuccess = () => {
      const db = r.result;
      db.onversionchange = () => {
        db.close();
        dbPromise = null;
      };
      db.onclose = () => {
        dbPromise = null;
      };
      res(db);
    };
    // Marked so the app can say what happened (often: data saved by a newer browser engine).
    r.onerror = () => rej(new Error(`${STORAGE_UNREADABLE} ${r.error?.message ?? "unknown error"}`));
    r.onblocked = () => rej(new Error("Volery is updating its storage. Close other Volery tabs, then reload this one."));
  }).catch((e) => {
    dbPromise = null;
    throw e;
  });
  return dbPromise;
}

/** Runs one transaction; resolves when it commits. */
async function tx<T>(stores: string | string[], mode: IDBTransactionMode, body: (t: IDBTransaction) => IDBRequest<T> | void): Promise<T | undefined> {
  const db = await idb();
  return new Promise((res, rej) => {
    const t = db.transaction(stores, mode);
    const r = body(t);
    t.oncomplete = () => res(r ? r.result : undefined);
    t.onerror = () => rej(t.error);
    t.onabort = () => rej(t.error ?? new Error("Saving to this browser's storage failed. Reload the page and try again."));
  });
}

async function kvGet<T>(key: string): Promise<T | undefined> {
  return (await tx("kv", "readonly", (t) => t.objectStore("kv").get(key))) as T | undefined;
}
async function kvSet(key: string, value: unknown): Promise<void> {
  await tx("kv", "readwrite", (t) => void t.objectStore("kv").put(value, key));
}
async function kvDel(key: string): Promise<void> {
  await tx("kv", "readwrite", (t) => void t.objectStore("kv").delete(key));
}

type CachedPage = { keys: Uint8Array[]; records: { index: number; env: Uint8Array }[]; at: number };
const CACHE_SESSIONS = 50;
/** kv entry: when each cached chat was last viewed (so eviction needn't read every page). */
const CACHE_AT = "history-at";

async function cacheGet(session: string): Promise<CachedPage | undefined> {
  return (await tx("history", "readonly", (t) => t.objectStore("history").get(session)).catch(() => undefined)) as CachedPage | undefined;
}

async function cachePut(session: string, page: CachedPage): Promise<void> {
  await tx(["history", "kv"], "readwrite", (t) => {
    const store = t.objectStore("history");
    const kv = t.objectStore("kv");
    store.put(page, session);
    // Keep only the most recently viewed chats.
    const r = kv.get(CACHE_AT);
    // Pages cached by older versions, before the timestamp map: oldest of all.
    const existing = store.getAllKeys();
    // Requests complete in order, so both results are in when the second one is.
    existing.onsuccess = () => {
      const at: Record<string, number> = (r.result as Record<string, number> | undefined) ?? {};
      for (const k of existing.result ?? []) at[String(k)] ??= 0;
      at[session] = page.at;
      const ids = Object.keys(at).sort((a, b) => at[a] - at[b]);
      for (const id of ids.slice(0, Math.max(0, ids.length - CACHE_SESSIONS))) {
        store.delete(id);
        delete at[id];
      }
      kv.put(at, CACHE_AT);
    };
  }).catch(() => {});
}

async function cacheDel(session?: string): Promise<void> {
  await tx(["history", "kv"], "readwrite", (t) => {
    if (session) t.objectStore("history").delete(session);
    else {
      t.objectStore("history").clear();
      t.objectStore("kv").delete(CACHE_AT);
    }
  }).catch(() => {});
}

async function wrapKey(): Promise<CryptoKey> {
  let k = await kvGet<CryptoKey>("wrapKey");
  if (!k) {
    k = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
    await kvSet("wrapKey", k);
  }
  return k;
}
async function saveClient() {
  if (!client) return;
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ct = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, await wrapKey(), client.export() as BufferSource);
  await kvSet("client", { iv, ct, server: serverUrl, v: 1 });
}
/** Text kept in this browser's storage, encrypted like the keys (device notes). */
async function secretSet(name: string, text: string) {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ct = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, await wrapKey(), new TextEncoder().encode(text));
  await kvSet(`secret-${name}`, { iv, ct });
}
async function secretGet(name: string): Promise<string | undefined> {
  const s = await kvGet<{ iv: Uint8Array; ct: ArrayBuffer }>(`secret-${name}`);
  if (!s) return undefined;
  try {
    return new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv: s.iv as BufferSource }, await wrapKey(), s.ct));
  } catch {
    return undefined;
  }
}
async function loadClient(): Promise<boolean> {
  const s = await kvGet<{ iv: Uint8Array; ct: ArrayBuffer; server: string }>("client");
  if (!s) return false;
  const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: s.iv as BufferSource }, await wrapKey(), s.ct);
  client = Client.load(new Uint8Array(plain));
  serverUrl = s.server;
  return true;
}

// ---------------------------------------------------------------- events --

function emit(e: WorkerEvent) {
  self.postMessage({ event: e });
}

// ---------------------------------------------------------------- network --

type Ok = Record<string, unknown> & { t: string };
type Reply = { t: "reply"; rid: number; ok?: Ok; error?: { code: string; message: string } };

class ServerError extends Error {
  constructor(
    public code: string,
    message: string,
  ) {
    super(message);
  }
}

/** The current socket. Member requests wait until `authed` (see `memberSocket`). */
let ws: WebSocket | null = null;
let authed = false;
let rid = 1;
const pending = new Map<number, { sock: WebSocket; done: (r: Reply) => void }>();
let lastCursor = 0;
/** Cursor for the next (older) page of the session index, and whether there is one. */
let sessionsBefore: number | null = null;
let sessionsMore = false;
/** Sessions whose keys and latest records we've loaded. */
const loaded = new Set<string>();
const loading = new Map<string, Promise<void>>();
/** Sessions the UI has looked at (most recent last): reloaded after every
 * reconnect, since records missed while offline aren't replayed. */
const wanted = new Set<string>();
const WANTED_MAX = 30;
/** RPC requests waiting for the device's reply. */
const rpcWaiting = new Map<string, { resolve: (v: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>();
/** Endpoints connected to the server, once known (device RPCs fail fast when offline). */
let presence: Set<string> | null = null;
const PAGE = 200;
const REQUEST_TIMEOUT = 30_000;
/** A request may wait this long in all while earlier replies are still arriving. */
const REQUEST_TIMEOUT_MAX = 5 * 60_000;
/** Opening the socket (a dead route can otherwise hang for minutes). */
const OPEN_TIMEOUT = 12_000;
/** A connect attempt still opening after this long is replaced by `wake`. */
const OPEN_STALE = 5_000;
/** History reloads after a reconnect run this many at a time. */
const RELOAD_PARALLEL = 3;
const HEARTBEAT_EVERY = 25_000;
const HEARTBEAT_TIMEOUT = 10_000;
/** How long a member request waits for the connection to come (back). */
const READY_TIMEOUT = 10_000;
let backoff = 1000;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let heartbeatTimer: ReturnType<typeof setInterval> | null = null;
/** When the current socket last received anything. */
let lastHeard = 0;
let wantConnection = false;
/** Bumped by every connect attempt: an attempt that's been superseded stops. */
let generation = 0;
let connecting = false;
/** When the current connect attempt started (0: none). */
let attemptAt = 0;
/** The socket is still being opened (no reply can be late yet). */
let opening = false;
const readyWaiters = new Set<{ ok: (s: WebSocket) => void; fail: (e: Error) => void }>();
const STALE = new Error("superseded by a newer connection");
const NOT_CONNECTED = "Not connected to the server. Check your connection and try again.";

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

function wsUrl(server: string) {
  const u = new URL(server);
  u.protocol = u.protocol === "https:" ? "wss:" : "ws:";
  u.pathname = "/v1/ws";
  return u.toString();
}

/** Opens a socket; the caller makes it the current one with `adopt`. */
function openSocket(): Promise<WebSocket> {
  return new Promise((resolve, reject) => {
    const s = new WebSocket(wsUrl(serverUrl));
    s.binaryType = "arraybuffer";
    const timer = setTimeout(() => {
      s.onopen = s.onerror = s.onclose = s.onmessage = null;
      try {
        s.close();
      } catch {
        // never opened
      }
      reject(new Error(`Can't reach the server at ${serverUrl} (no answer)`));
    }, OPEN_TIMEOUT);
    s.onopen = () => {
      clearTimeout(timer);
      resolve(s);
    };
    s.onerror = () => {
      clearTimeout(timer);
      reject(new Error(`Can't reach the server at ${serverUrl}`));
    };
    s.onclose = () => {
      clearTimeout(timer);
      reject(new Error(`Can't reach the server at ${serverUrl}`));
      lost(s, "connection lost", ws === s);
    };
    s.onmessage = (m) => {
      lastHeard = Date.now();
      onFrame(new Uint8Array(m.data as ArrayBuffer));
    };
  });
}

function adopt(s: WebSocket) {
  if (ws && ws !== s) abandon(ws, "replaced by a new connection", false);
  ws = s;
  authed = false;
  lastHeard = Date.now();
}

/** Closes `s` without its close handler (so it doesn't trigger a reconnect by itself). */
function abandon(s: WebSocket, message: string, reconnect: boolean) {
  s.onopen = null;
  s.onclose = null;
  s.onmessage = null;
  s.onerror = null;
  try {
    s.close();
  } catch {
    // already closed
  }
  lost(s, message, reconnect);
}

/** Fails everything that was waiting on `s`. */
function lost(s: WebSocket, message: string, reconnect: boolean) {
  const current = ws === s;
  for (const [id, w] of pending) {
    if (w.sock !== s) continue;
    pending.delete(id);
    w.done({ t: "reply", rid: id, error: { code: "closed", message: `${NOT_CONNECTED} (${message})` } });
  }
  if (!current) return;
  ws = null;
  authed = false;
  stopHeartbeat();
  // Nobody is known to be online until the next connect asks again.
  if (presence) {
    presence = null;
    emit({ type: "presence-all", online: [] });
  }
  // Device replies sent while we're away are lost (they aren't stored).
  for (const [id, w] of rpcWaiting) {
    rpcWaiting.delete(id);
    clearTimeout(w.timer);
    w.reject(new Error("The connection to the server was lost. If you started a command, it may still be running on the device."));
  }
  if (reconnect && wantConnection) {
    emit({ type: "connection", state: "offline" });
    scheduleReconnect();
  }
}

/** Sends one request on `s` and waits for its reply. A server that doesn't
 * answer in time is treated as gone (e.g. a half-open socket after sleep). */
function requestOn(s: WebSocket, build: (rid: number) => Uint8Array, timeoutMs = REQUEST_TIMEOUT): Promise<Ok> {
  if (s.readyState !== WebSocket.OPEN) return Promise.reject(new ServerError("closed", NOT_CONNECTED));
  const id = rid++;
  const bytes = build(id);
  const sentAt = Date.now();
  return new Promise((resolve, reject) => {
    // The server answers a connection's requests in order: while earlier
    // (large) replies are still arriving, this one is queued, not lost.
    const check = () => {
      if (!pending.has(id)) return;
      const quiet = Date.now() - (ws === s ? lastHeard : sentAt);
      if (quiet < timeoutMs && Date.now() - sentAt < REQUEST_TIMEOUT_MAX) {
        timer = setTimeout(check, timeoutMs - quiet);
        return;
      }
      pending.delete(id);
      reject(new ServerError("timeout", "The server didn't answer in time. Reconnecting…"));
      abandon(s, "the server stopped answering", ws === s);
    };
    let timer = setTimeout(check, timeoutMs);
    pending.set(id, {
      sock: s,
      done: (r) => {
        clearTimeout(timer);
        if (r.ok) resolve(r.ok);
        else reject(new ServerError(r.error!.code, r.error!.message));
      },
    });
    s.send(bytes as BufferSource);
  });
}

/** The authenticated connection, waiting briefly for it if it's being (re)made. */
function memberSocket(): Promise<WebSocket> {
  if (ws && authed && ws.readyState === WebSocket.OPEN) return Promise.resolve(ws);
  if (!client || !wantConnection) return Promise.reject(new Error(NOT_CONNECTED));
  return new Promise((ok, fail) => {
    const w = {
      ok: (s: WebSocket) => {
        clearTimeout(timer);
        readyWaiters.delete(w);
        ok(s);
      },
      fail: (e: Error) => {
        clearTimeout(timer);
        readyWaiters.delete(w);
        fail(e);
      },
    };
    const timer = setTimeout(() => w.fail(new Error(NOT_CONNECTED)), READY_TIMEOUT);
    readyWaiters.add(w);
    // Someone is waiting: try before the scheduled attempt, but at most once
    // per backoff period (keystrokes during an outage mustn't hammer the server).
    reconnectEarly();
  });
}

/** A request as a member of the account (after authentication). */
async function request(build: (rid: number) => Uint8Array): Promise<Ok> {
  return requestOn(await memberSocket(), build);
}

/** A request before we're a member (sign-up, recovery, linking): any open socket. */
async function anonRequest(build: (rid: number) => Uint8Array): Promise<Ok> {
  let s = ws;
  if (!s || s.readyState !== WebSocket.OPEN) {
    const opened = await openSocket();
    // Two callers may race to open one: keep the first.
    if (ws && ws.readyState === WebSocket.OPEN) abandon(opened, "not needed", false);
    else adopt(opened);
    s = ws!;
  }
  return requestOn(s, build);
}

function onFrame(bytes: Uint8Array) {
  let f: Reply | { t: "push"; push: { t: string } & Record<string, unknown> };
  try {
    f = decodeServerFrame(bytes);
  } catch (e) {
    console.warn("undecodable frame", e);
    return;
  }
  if (f.t === "reply") {
    const p = pending.get(f.rid);
    pending.delete(f.rid);
    p?.done(f);
    return;
  }
  const push = f.push;
  switch (push.t) {
    case "deliver":
      deliver(push.cursor as number, (push.index as number | null) ?? null, push.env as Uint8Array);
      break;
    case "roster":
      try {
        emit({ type: "roster", roster: client!.applyRoster(push.roster as Uint8Array) });
        // The newest roster seen is kept, so a reload can't be served an older one.
        void saveClient();
      } catch {
        void refreshRoster().catch(() => {});
      }
      break;
    case "presence":
      if (push.online) presence?.add(push.endpoint as string);
      else presence?.delete(push.endpoint as string);
      emit({ type: "presence", endpoint: push.endpoint as string, online: push.online as boolean });
      break;
    case "enrol_pending":
      emit({
        type: "enrol-pending",
        token: push.token as string,
        endpoint: push.endpoint as string,
        sigPk: push.sigPk as Uint8Array,
        kemPk: push.kemPk as Uint8Array,
        mac: push.mac as Uint8Array,
        infoCt: push.infoCt as Uint8Array,
      });
      break;
  }
}

/** Pushes that arrived before the roster was loaded (after a page load the
 * server forwards traffic as soon as we're authenticated): replayed once it is. */
let held: [number, number | null, Uint8Array][] = [];

function deliver(cursor: number, index: number | null, env: Uint8Array) {
  if (!client) return;
  if (!client.hasRoster()) {
    // Nothing can be verified yet; keep it (bounded) for `releaseHeld`.
    if (held.length < 1000) held.push([cursor, index, env]);
    return;
  }
  let ev: CoreEvent | null;
  try {
    ev = client.receive(env, index ?? undefined) as CoreEvent | null;
  } catch (e) {
    console.warn("message rejected:", e);
    emit({ type: "warning", message: "A message that didn't pass verification was ignored." });
    return;
  } finally {
    // Only once it was processed, so a later Sync doesn't skip what came before it.
    if (index === null) lastCursor = Math.max(lastCursor, cursor);
  }
  if (!ev) return;
  switch (ev.kind) {
    case "unknown_session":
      // Activity in a session we haven't loaded (e.g. started by the orchestrator).
      void loadHistory(ev.session!).catch(() => {});
      return;
    case "rpc_reply": {
      if (ev.payload.type !== "rpc_reply") return;
      const w = rpcWaiting.get(ev.payload.id);
      if (!w) return;
      rpcWaiting.delete(ev.payload.id);
      clearTimeout(w.timer);
      if (ev.payload.error) w.reject(new Error(ev.payload.error));
      else w.resolve(ev.payload.result);
      return;
    }
    case "keyring":
      // Another browser rotated the account keys; we've been given the new ones.
      void saveClient();
      emit({ type: "roster", roster: client.rosterView() });
      return;
  }
  emit({ type: "envelope", ev });
}

/** Remembers that the UI is looking at `session` (reloaded on reconnect). */
function want(session: string) {
  wanted.delete(session);
  wanted.add(session);
  if (wanted.size > WANTED_MAX) wanted.delete(wanted.values().next().value!);
}

/** Fetches a page of a session's records (latest first page, or before `before`). */
async function loadHistory(session: string, before?: number): Promise<void> {
  const key = `${session}:${before ?? "latest"}`;
  const running = loading.get(key);
  if (running) return running;
  const p = (async () => {
    // Show the cached page at once (verified and decrypted like anything from
    // the server); the fresh page below fills in whatever is new.
    if (before === undefined && !loaded.has(session)) {
      const c = await cacheGet(session);
      if (c) {
        client!.learnKeys(session, c.keys);
        for (const k of c.keys) deliver(0, null, k);
        for (const rec of c.records) deliver(0, rec.index, rec.env);
      }
    }
    const r = await request((id) => Client.frameGetRecords(id, session, before ?? undefined, PAGE));
    client!.learnKeys(session, r.keys as Uint8Array[]);
    // The opening message (title, agent) even when it's not on this page.
    for (const k of r.keys as Uint8Array[]) deliver(0, null, k);
    const records = r.records as { index: number; env: Uint8Array }[];
    for (const rec of records) deliver(0, rec.index, rec.env);
    loaded.add(session);
    if (before === undefined) void cachePut(session, { keys: r.keys as Uint8Array[], records, at: Date.now() });
    emit({ type: "history", session, oldest: records.length ? records[0].index : 0, count: r.count as number });
  })().finally(() => loading.delete(key));
  loading.set(key, p);
  return p;
}

/** Makes sure we hold a session's keys before sealing into it. */
async function ensureSession(session: string) {
  want(session);
  if (!loaded.has(session)) await loadHistory(session);
}

const SESSIONS_PAGE = 50;

/** A row of the session index, with its opening envelope. */
type SessionRow = SessionMeta & { open: Uint8Array };

/** A page of the session index. `more`: the server says whether older ones
 * exist (newer servers; undefined from older ones). */
async function sessionsPage(before: number | null, limit: number): Promise<SessionRow[] & { more?: boolean }> {
  const r = await request((id) => Client.frameListSessions(id, before ?? undefined, limit));
  const rows: SessionRow[] & { more?: boolean } = (r.sessions as SessionRow[]) ?? [];
  if (typeof r.more === "boolean") rows.more = r.more;
  return rows;
}

/** Where the page after `metas` (asked for with `before`) starts. `before` is
 * exclusive: ask again from the last time shown (duplicates are harmless) so
 * sessions that share it aren't skipped, unless a whole page shares it: then
 * move past it. */
function nextBefore(before: number | null, metas: SessionRow[]): number {
  const last = metas[metas.length - 1].updated;
  return before === last + 1 ? last : last + 1;
}

/** Loads the newest page of the session index (`before` null) or the next older one. */
async function loadSessions(before: number | null) {
  let metas = await sessionsPage(before, SESSIONS_PAGE);
  // After a reconnect, keep the paging position of the older pages already shown.
  const paging = before !== null || sessionsBefore === null;
  if (paging) {
    sessionsMore = false;
    if (metas.length) sessionsBefore = nextBefore(before, metas);
    if (typeof metas.more === "boolean") sessionsMore = metas.more && metas.length > 0;
    else if (metas.length === SESSIONS_PAGE) sessionsMore = true;
    else if (metas.length) {
      // The server also ends a page early when the openings add up to a lot of
      // bytes: look one row further to know whether older chats exist (past
      // the rows that share the last time, which the next page asks for again).
      const last = metas[metas.length - 1].updated;
      const probe = await sessionsPage(sessionsBefore, metas.filter((m) => m.updated === last).length + 1);
      const fresh = probe.filter((p) => !metas.some((m) => m.session === p.session));
      if (fresh.length) {
        metas = metas.concat(fresh);
        sessionsBefore = nextBefore(sessionsBefore, probe);
        sessionsMore = true;
      }
    }
  }
  // Decrypt each session's opening message (title, agent, task). No index: it
  // says nothing about which records are loaded (that's for history pages).
  for (const m of metas) deliver(0, null, m.open);
  emit({ type: "sessions", metas: metas.map(({ open: _, ...m }) => m), more: sessionsMore });
}

/** Verifies and adopts a roster chain. The core explains most rejections
 * itself (in sentences); a raw protocol error ("invalid: …", "crypto: …") is put in plain words,
 * with the details in the console. */
function adoptChain(c: Client, chain: Uint8Array[]) {
  try {
    return c.applyChain(chain);
  } catch (e) {
    console.warn("roster chain rejected:", e);
    if (!/^(Error: )?[a-z]/.test(String(e))) throw e;
    throw new Error("The server sent a device list that failed verification. Reload the page to try again.");
  }
}

/** Whether the account's signed device list (fetched without signing in) shows this browser removed. */
async function removalConfirmed(): Promise<boolean> {
  try {
    const c = client;
    if (!c) return false;
    const r = await anonRequest((id) => c.frameGetRosterFor(id));
    const roster = adoptChain(c, r.chain as Uint8Array[]) as RosterView;
    emit({ type: "roster", roster });
    await saveClient();
    return roster.endpoints.some((x) => x.isMe && x.revoked);
  } catch {
    return false;
  }
}

/** Fetches and adopts the server's roster chain. `settle` (on a new
 * connection, holding the roster lock): a removal whose publish was cut off
 * and that the server doesn't have never happened. */
async function refreshRoster(settle = false) {
  const r = await request((id) => Client.frameSimple(id, "get_roster"));
  emit({ type: "roster", roster: adoptChain(client!, r.chain as Uint8Array[]) });
  if (settle) client!.dropUnpublishedRemoval();
  releaseHeld();
  // Keeps the newest roster seen (rollback protection), and keys settled from an interrupted removal.
  await saveClient();
  if (client!.handoffPending()) void handoff().catch(() => {});
}

function releaseHeld() {
  const h = held;
  held = [];
  for (const [cursor, index, env] of h) deliver(cursor, index, env);
}

let handingOff: Promise<void> | null = null;

/** After the account keys rotated (a browser was removed) or a recovery
 * upgraded the backup: hands the keyring to the other browsers (wrapped to
 * each one's own key) and re-seals the recovery backup. Until both went
 * through, the core keeps the flag (saved), and every connect tries again. */
function handoff(): Promise<void> {
  return (handingOff ??= (async () => {
    try {
      // Runs until the keyring it delivered is still the current one: keys that
      // rotate again meanwhile get their own round. (Not while this browser
      // isn't an admin: the core says nothing is pending then.)
      while (client?.handoffPending()) {
        const seq = client.handoffSeq();
        await send(client.sealKeyringSlot());
        await request((id) => client!.frameUpdateBackup(id));
        if (client.handoffDone(seq)) await saveClient();
      }
    } finally {
      handingOff = null;
    }
  })());
}

/** Roster changes share one pending slot in the core: run them one at a time,
 * each from proposing through publishing to committing. */
let rosterQueue: Promise<unknown> = Promise.resolve();
function rosterChange<T>(f: () => Promise<T>): Promise<T> {
  const run = rosterQueue.then(f, f);
  rosterQueue = run.catch(() => {});
  return run;
}

/** Publishes the roster the core just proposed (`build` makes the frame), then
 * commits it. Whether the server took it is unknown when the connection
 * dropped or timed out after sending: the proposal is kept then, and the next
 * roster from the server decides (it may carry rotated keys that exist only
 * here). Anything refused before sending, or by the server, is dropped. */
async function publishRoster(build: (rid: number) => Uint8Array) {
  try {
    await request(build);
  } catch (e) {
    const unknown = e instanceof ServerError && (e.code === "closed" || e.code === "timeout" || e.code === "internal");
    if (!unknown) {
      client!.discardRoster();
      await saveClient();
    }
    throw e;
  }
  emit({ type: "roster", roster: client!.commitRoster() });
  await saveClient();
}

function setPresence(online: string[]) {
  const next = new Set(online);
  if (presence && presence.size === next.size && online.every((e) => presence!.has(e))) return;
  presence = next;
  emit({ type: "presence-all", online });
}

async function connect() {
  if (!client) return;
  wantConnection = true;
  const my = ++generation;
  const stale = () => my !== generation;
  if (reconnectTimer) clearTimeout(reconnectTimer);
  reconnectTimer = null;
  connecting = true;
  attemptAt = Date.now();
  emit({ type: "connection", state: "connecting" });
  let s: WebSocket | null = null;
  let step: "open" | "auth" | "sync" = "open";
  /** Awaits one step; a newer connect attempt makes this one stop. */
  const at = async <T>(p: Promise<T>): Promise<T> => {
    const v = await p;
    if (stale()) throw STALE;
    return v;
  };
  try {
    if (ws) abandon(ws, "reconnecting", false);
    opening = true;
    const opened = await openSocket().finally(() => {
      if (!stale()) opening = false;
    });
    if (stale()) {
      abandon(opened, "superseded", false);
      throw STALE;
    }
    s = opened;
    const on = s;
    adopt(on);
    step = "auth";
    const ch = await at(requestOn(on, (id) => client!.frameHello(id)));
    await at(requestOn(on, (id) => client!.frameAuth(id, ch.nonce as Uint8Array, ch.serverId as Uint8Array)));
    step = "sync";
    authed = true;
    backoff = 1000;
    for (const w of [...readyWaiters]) w.ok(on);
    const info = await at(requestOn(on, (id) => Client.frameSimple(id, "info")));
    releaseKey = (info.releaseKey as string | null) ?? null;
    setPushKey((info.pushKey as string | null) ?? null);
    serverVersion = (info.version as string | null) ?? null;
    // A clock that's far off makes devices refuse this browser's requests as too old (or ignore new ones).
    const serverTime = info.time as number | null | undefined;
    if (serverTime) {
      const off = serverTime - Date.now();
      if (Math.abs(off) > 10 * 60_000) {
        const mins = Math.round(Math.abs(off) / 60_000);
        emit({
          type: "warning",
          message: `This device's clock is about ${mins >= 120 ? `${Math.round(mins / 60)} hours` : `${mins} minutes`} ${off > 0 ? "behind" : "ahead of"} the server's, so your devices may ignore what you send. Turn on automatic time in this device's settings.`,
        });
      }
    }
    await at(rosterChange(() => refreshRoster(true)));
    const p = await at(requestOn(on, (id) => Client.frameSimple(id, "presence")));
    setPresence(p.online as string[]);
    emit({ type: "connection", state: "syncing" });
    // Device state (status, running sessions, approvals) and our keyring, if rotated.
    const slots = await at(requestOn(on, (id) => Client.frameSimple(id, "get_slots")));
    for (const env of slots.slots as Uint8Array[]) deliver(0, null, env);
    await at(loadSessions(null));
    await at(requestOn(on, (id) => Client.frameSync(id, lastCursor)));
    connecting = false;
    emit({ type: "connection", state: "online" });
    startHeartbeat(on);
    void syncPush().catch(() => {});
    // Reload the chats we've been looking at: what happened while we were away.
    // A few at a time, most recent first (replies come back in order, so a burst
    // would queue everything else behind it). One that fails stays wanted and
    // is tried again on the next connect.
    void reloadWanted(on);
  } catch (e) {
    if (e === STALE || stale()) {
      // A newer attempt owns the connection now; just make sure this one's socket is gone.
      if (s && s !== ws) abandon(s, "superseded", false);
      return;
    }
    connecting = false;
    if (s) abandon(s, "connect failed", false);
    const message = e instanceof Error ? e.message : String(e);
    for (const w of [...readyWaiters]) w.fail(new Error(NOT_CONNECTED));
    emit({ type: "connection", state: "offline", error: message });
    // Only the server refusing our own identity means we were removed.
    if (step === "auth" && e instanceof ServerError && e.code === "unauthorized" && /revoked/.test(e.message)) {
      // The server's word isn't enough to wipe keys: the account's signed list has to show it too.
      if (await removalConfirmed()) {
        emit({ type: "removed" });
        wantConnection = false;
        return;
      }
      emit({ type: "connection", state: "offline", error: "The server says this browser was removed, but the account's signed device list doesn't show it. Trying again." });
    }
    scheduleReconnect();
  }
}

async function reloadWanted(on: WebSocket) {
  const queue = [...wanted].reverse();
  const worker = async () => {
    for (let sid = queue.shift(); sid !== undefined && ws === on; sid = queue.shift()) await loadHistory(sid).catch(() => {});
  };
  await Promise.all(Array.from({ length: RELOAD_PARALLEL }, worker));
}

function scheduleReconnect() {
  if (!wantConnection || reconnectTimer || connecting) return;
  // Jitter, so many tabs don't all come back at the same instant.
  const delay = backoff * (0.75 + Math.random() * 0.5);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    void connect();
  }, delay);
  backoff = Math.min(backoff * 2, 30_000);
}

/** Reconnects at once (the network is back, or the page is visible again). */
function reconnectNow() {
  if (!client || !wantConnection || connecting) return;
  backoff = 1000;
  void connect();
}

/** Someone is waiting for the connection: try ahead of the scheduled attempt,
 * at most once per backoff period, and keep the backoff (only a successful
 * connect resets it). */
function reconnectEarly() {
  if (!client || !wantConnection || connecting) return;
  // `backoff` already doubled for the next attempt: half of it is the last wait.
  if (Date.now() - attemptAt < backoff / 2) return;
  void connect();
}

function startHeartbeat(s: WebSocket) {
  stopHeartbeat();
  heartbeatTimer = setInterval(() => void beat(s), HEARTBEAT_EVERY);
}

function stopHeartbeat() {
  if (heartbeatTimer) clearInterval(heartbeatTimer);
  heartbeatTimer = null;
}

/** A cheap request to prove the connection still works; a timeout drops it (and reconnects). */
async function beat(s: WebSocket) {
  if (ws !== s || !authed) return;
  // Replies are still coming in for other requests: the connection is alive,
  // and a heartbeat would only queue behind them.
  if (Date.now() - lastHeard < HEARTBEAT_TIMEOUT && [...pending.values()].some((w) => w.sock === s)) return;
  try {
    const p = await requestOn(s, (id) => Client.frameSimple(id, "presence"), HEARTBEAT_TIMEOUT);
    if (ws === s) setPresence(p.online as string[]);
  } catch {
    // requestOn already dropped the socket if it timed out.
  }
}

/** The page is visible again or the network is back: check now rather than at the next backoff. */
function wake() {
  if (!client || !wantConnection) return;
  if (ws && authed) {
    if (Date.now() - lastHeard > 5000) void beat(ws);
  } else if (connecting && opening && Date.now() - attemptAt > OPEN_STALE) {
    // Still opening over a route that may be gone (e.g. after waking on
    // another network): a fresh attempt supersedes it.
    backoff = 1000;
    void connect();
  } else reconnectNow();
}

self.addEventListener("online", wake);

// ---------------------------------------------------------------- push --

const pushKeyWaiters: ((k: string | null) => void)[] = [];
function setPushKey(k: string | null) {
  pushKey = k;
  for (const w of pushKeyWaiters.splice(0)) w(k);
}

/** Brings the devices in line with this browser's push subscription (kv
 * "push"), and unregisters a replaced or turned-off one (kv "push-old").
 * Both are stored before publishing, so a failure is retried on connect. */
async function syncPush() {
  const sub = await kvGet<PushSub>("push");
  const old = await kvGet<string>("push-old");
  if (!sub && !old) return;
  await publishPush(sub ?? null, old);
  if (old) await kvDel("push-old");
}

// ---------------------------------------------------------------- rpc --

/** Sends an envelope; returns its session index (session envelopes) or log cursor. */
async function send(env: Uint8Array): Promise<number> {
  const r = await request((id) => Client.frameSend(id, env));
  return Number(r.cursor ?? 0);
}

/** Removes a browser: the account keys rotate (ADR 0006), so it keeps nothing
 * that reads new history. The rotated keys are saved *before* the new roster
 * goes out: if the tab closes or the connection drops midway, the next
 * connect learns from the server's roster whether the removal happened and
 * keeps or drops them. Then the handoff delivers them to the other browsers. */
async function removeBrowser(endpoint: string) {
  client!.prepareRemoveBrowser(endpoint);
  await saveClient();
  await publishRoster((id) => client!.framePendingRoster(id));
  // If this fails it's retried on every connect until it goes through.
  await handoff().catch(() => {});
}

/** Offers fetched by `linkInspect`, by link code, until approved. */
const linkOffers = new Map<string, Record<string, unknown>>();

const methods: RpcMethods = {
  async start(server) {
    await ready;
    serverUrl = server;
    let notice: string | undefined;
    try {
      if (await loadClient()) {
        void connect();
        return { phase: "member", accountId: client!.accountId(), endpointId: client!.endpointId(), safetyCode: client!.safetyCode() };
      }
    } catch {
      // Keys from an older, incompatible version of Volery: keep them aside
      // (never silently destroyed) and start this browser fresh.
      const old = await kvGet("client");
      if (old) await kvSet(`client-unreadable-${Date.now()}`, old);
      await kvDel("client");
      client = null;
      notice = "This browser's keys are from an older version of Volery. Use your recovery key, or link this browser from another one.";
    }
    try {
      const info = await anonRequest((id) => Client.frameSimple(id, "info"));
      return { phase: "setup", serverName: info.name as string, signup: info.signup as string, hasAccounts: info.hasAccounts as boolean, notice };
    } catch (e) {
      return { phase: "setup", error: e instanceof Error ? e.message : String(e) };
    }
  },

  async createAccount(name, signupToken) {
    await ready;
    const c = Client.create(name);
    await anonRequest((id) => c.frameCreateAccount(id, signupToken ?? null));
    c.accountCreated();
    const kit = c.takeRecoveryKit()!;
    client = c;
    await saveClient();
    // connect() replaces the pre-membership socket with an authenticated one.
    void connect();
    return { recoveryKit: kit, accountId: c.accountId(), endpointId: c.endpointId(), safetyCode: c.safetyCode() };
  },

  async recover(kit, name) {
    await ready;
    const b = await anonRequest((id) => frameFetchBackup(id, kit));
    const c = recoverClient(kit, b.backup as Uint8Array);
    const r = await anonRequest((id) => c.frameGetRosterFor(id));
    adoptChain(c, r.chain as Uint8Array[]);
    await anonRequest((id) => c.frameAddSelf(id, name));
    c.commitRoster();
    client = c;
    await saveClient();
    void connect();
    return { accountId: c.accountId(), endpointId: c.endpointId(), safetyCode: c.safetyCode() };
  },

  async linkStart() {
    await ready;
    const l = new LinkRequest();
    link = l;
    await anonRequest((id) => l.frameOffer(id));
    // Poll until an existing browser approves. Network trouble is retried; only
    // the server saying the code is gone (or 15 minutes passing) ends it.
    void (async () => {
      const until = Date.now() + 15 * 60_000;
      let wait = 2000;
      while (link === l && Date.now() < until) {
        await sleep(wait);
        if (link !== l) return;
        try {
          const r = await anonRequest((id) => l.framePoll(id));
          wait = 2000;
          if (r.wrappedKeyring && link === l) {
            client = l.finish(r.wrappedKeyring as Uint8Array);
            link = null;
            await saveClient();
            void connect();
            emit({ type: "linked", accountId: client.accountId(), endpointId: client.endpointId(), safetyCode: client.safetyCode() });
            return;
          }
        } catch (e) {
          if (e instanceof ServerError && e.code === "not_found") break;
          wait = Math.min(wait * 2, 15_000);
        }
      }
      if (link === l) {
        link = null;
        emit({ type: "link-expired" });
      }
    })();
    return { code: l.code(), safetyCode: l.safetyCode() };
  },

  async linkCancel() {
    link = null;
    return { ok: true };
  },

  async linkInspect(code) {
    const offer = await request((id) => Client.frameLinkGet(id, code));
    const safetyCode = Client.linkOfferSafetyCode(code, offer.endpoint as string, offer.sigPk as Uint8Array, offer.kemPk as Uint8Array, offer.mac as Uint8Array);
    linkOffers.set(code, offer);
    return { safetyCode };
  },

  async linkApprove(code, name, admin) {
    // The offer whose safety code was shown (`linkInspect`), so the browser approved is the one checked.
    const offer = linkOffers.get(code) ?? (await request((id) => Client.frameLinkGet(id, code)));
    linkOffers.delete(code);
    await rosterChange(() =>
      publishRoster((id) =>
        client!.frameApproveLink(id, code, offer.endpoint as string, offer.sigPk as Uint8Array, offer.kemPk as Uint8Array, offer.mac as Uint8Array, name, admin),
      ),
    );
    // The new browser is in the roster now; it still needs the account keys.
    let error: unknown;
    for (let attempt = 0; attempt < 3; attempt++) {
      try {
        await request((id) => client!.frameLinkComplete(id, code, offer.kemPk as Uint8Array));
        return { ok: true };
      } catch (e) {
        error = e;
        // The server refused it (not a network problem): trying again won't help.
        if (e instanceof ServerError && e.code !== "closed" && e.code !== "timeout") break;
        await sleep(1500);
      }
    }
    const why = error instanceof Error ? error.message : String(error);
    throw new Error(`The new browser was added but didn't get its keys (${why}). Remove it under Settings, then link it again.`);
  },

  async createEnrolToken() {
    const r = await request((id) => Client.frameSimple(id, "create_enrol_token"));
    const code = client!.makeJoinCode(serverUrl, r.token as string, releaseKey ?? undefined);
    return { token: r.token as string, code, expiresAt: r.expiresAt as number };
  },

  async verifyEnrolment(p) {
    return client!.verifyEnrolment(p.token, p.endpoint, p.sigPk, p.kemPk, p.mac, p.infoCt);
  },

  async approveDevice(p, name) {
    await rosterChange(() => publishRoster((id) => client!.frameApproveDevice(id, p.token, p.endpoint, p.sigPk, p.kemPk, p.mac, p.infoCt, name)));
    // The new device should know where to send notifications.
    const sub = await kvGet<PushSub>("push");
    if (sub) void publishPush(sub).catch(() => {});
    return { ok: true };
  },

  async rosterEdit(op, endpoint, name) {
    await rosterChange(async () => {
      const view = client!.rosterView() as { endpoints: { id: string; role: string }[] };
      const isBrowser = op === "revoke" && view.endpoints.some((e) => e.id === endpoint && e.role === "client");
      if (isBrowser) return removeBrowser(endpoint);
      await publishRoster((id) =>
        op === "rename"
          ? client!.frameRename(id, endpoint, name ?? "")
          : op === "revoke"
            ? client!.frameRevoke(id, endpoint)
            : op === "admin"
              ? client!.frameSetAdmin(id, endpoint, name === "on")
              : client!.frameSetOrchestrator(id, endpoint, name === "on"),
      );
    });
    return { ok: true };
  },

  async upgradeRecovery(kit) {
    await rosterChange(() => publishRoster((id) => client!.frameUpgradeRecovery(id, kit)));
    // Re-seals the backup to the recovery key and gives the other browsers a
    // keyring without the old backup key; retried on every connect if it fails.
    await handoff().catch(() => {});
    return { ok: true };
  },

  async readNotes() {
    await ready;
    return { json: (await secretGet("notes")) ?? "" };
  },

  async writeNotes(json) {
    await ready;
    await secretSet("notes", json);
    return { ok: true };
  },

  async prepareNewRecoveryKey(oldKit) {
    return { kit: client!.prepareReplaceRecovery(oldKit) };
  },

  async publishNewRecoveryKey() {
    // Like removing a browser: the rotated keys are saved first, then the roster goes out,
    // then the handoff gives the other browsers the keys and the server the new backup.
    await saveClient();
    await rosterChange(() => publishRoster((id) => client!.framePendingRoster(id)));
    await handoff().catch(() => {});
    return { ok: true };
  },

  async cancelNewRecoveryKey() {
    client?.discardRoster();
    return { ok: true };
  },

  async checkRecoveryKit(kit) {
    client!.checkRecoveryKit(kit);
    return { ok: true };
  },

  async moreSessions() {
    await loadSessions(sessionsBefore);
    return { ok: true };
  },

  async loadHistory(session, before) {
    if (before === undefined) want(session);
    await loadHistory(session, before);
    return { ok: true };
  },

  async publishNotes(notes) {
    await send(client!.sealNotesSlot(notes));
    return { ok: true };
  },

  async serverVersion() {
    return serverVersion;
  },

  async serverReleaseKey() {
    return releaseKey;
  },

  async pushKey() {
    // Known once the first connect has asked the server.
    if (pushKey !== undefined) return pushKey;
    return new Promise<string | null>((res) => pushKeyWaiters.push(res));
  },

  async pushSubscribed(sub) {
    const prev = await kvGet<PushSub>("push");
    // Stored first: if publishing fails now, the next connect does it.
    if (prev && prev.endpoint !== sub?.endpoint) await kvSet("push-old", prev.endpoint);
    if (sub) await kvSet("push", sub);
    else await kvDel("push");
    await syncPush();
    return { ok: true };
  },

  async pushCheck(sub) {
    const stored = await kvGet<PushSub>("push");
    const same = !!sub && !!stored && stored.endpoint === sub.endpoint && stored.p256dh === sub.p256dh && stored.auth === sub.auth;
    if (sub && !same) await methods.pushSubscribed(sub);
    else if (!sub && stored) await methods.pushSubscribed(null);
    return { ok: true };
  },

  async wake() {
    wake();
    return { ok: true };
  },

  async getSettings() {
    const r = await request((id) => Client.frameSimple(id, "get_settings"));
    return { retentionDays: r.retentionDays as number };
  },

  async setRetention(days) {
    await request((id) => Client.frameSetRetention(id, days));
    return { ok: true };
  },

  async deleteSession(session) {
    await request((id) => Client.frameDeleteSession(id, session));
    wanted.delete(session);
    loaded.delete(session);
    await cacheDel(session);
    return { ok: true };
  },

  async rpc(device, method, params, timeoutMs) {
    if (presence && !presence.has(device)) throw new Error("The device is offline.");
    const s = await memberSocket();
    const reqId = crypto.randomUUID();
    // Asks for an answer only this browser can read (older devices ignore it).
    const sent = params == null || (typeof params === "object" && !Array.isArray(params)) ? { ...(params as object | null), _private: true } : params;
    const env = client!.sealRpc(device, reqId, method, sent);
    const result = new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        rpcWaiting.delete(reqId);
        reject(new Error("The device didn't answer (is it online?)"));
      }, timeoutMs ?? 20_000);
      rpcWaiting.set(reqId, { resolve, reject, timer });
    });
    try {
      await requestOn(s, (id) => Client.frameSend(id, env));
    } catch (e) {
      const w = rpcWaiting.get(reqId);
      if (w) clearTimeout(w.timer);
      rpcWaiting.delete(reqId);
      result.catch(() => {});
      throw e;
    }
    return result;
  },

  async openSession(p) {
    const r = client!.openSession(p.device, p.agent, p.cwd, p.title ?? null, p.prompt, p.task ?? null, p.workspace ?? null, p.start ?? null, p.readOnly ?? undefined) as {
      session: string;
      envelope: Uint8Array;
      task: TaskSpec | null;
    };
    // Shown at once, marked pending until the server has it.
    const envelopeId = emitOwn(
      r.session,
      p.device,
      true,
      {
        type: "session_open",
        agent: p.agent,
        cwd: p.cwd,
        title: p.title ?? null,
        prompt: p.prompt,
        origin: null,
        task: r.task,
        ...(p.workspace ? { workspace: { id: p.workspace.id, branch: p.workspace.branch, base: p.workspace.base ?? null } } : {}),
        ...(p.readOnly ? { read_only: true } : {}),
      },
      { pending: true },
    );
    loaded.add(r.session);
    want(r.session);
    try {
      const index = await send(r.envelope);
      emit({ type: "sent", session: r.session, envelopeId, index });
    } catch (e) {
      // The chat doesn't exist on the server: take it away again.
      loaded.delete(r.session);
      wanted.delete(r.session);
      emit({ type: "send-failed", session: r.session, envelopeId, open: true, error: e instanceof Error ? e.message : String(e) });
      throw e;
    }
    return { session: r.session };
  },

  async sendInSession(session, payload) {
    await ensureSession(session);
    if (payload.type === "terminal_input") {
      // Keystrokes aren't history: relayed to the device, not stored.
      await send(client!.sealLiveInSession(session, payload));
      return { ok: true };
    }
    const env = client!.sealInSession(session, payload);
    if (payload.type === "terminal_resize") {
      await send(env);
    } else if (payload.type === "prompt") {
      // Shown at once, marked pending; a failure leaves it marked failed, to retry.
      const envelopeId = emitOwn(session, null, false, payload, { pending: true });
      try {
        const index = await send(env);
        emit({ type: "sent", session, envelopeId, index });
      } catch (e) {
        emit({ type: "send-failed", session, envelopeId, open: false, error: e instanceof Error ? e.message : String(e) });
        throw e;
      }
    } else {
      // Decisions and controls show once the server has them, so an approval
      // that didn't get through stays open to answer again.
      const index = await send(env);
      emitOwn(session, null, false, payload, { index });
    }
    return { ok: true };
  },

  async sendPolicy(device, policy) {
    await send(client!.sealPolicy(device, policy));
    return { ok: true };
  },

  async resetStorage() {
    // For storage that can't be opened at all: delete it, so this browser can start over.
    dbPromise = null;
    await new Promise<void>((res, rej) => {
      const r = indexedDB.deleteDatabase("volery");
      r.onsuccess = () => res();
      r.onerror = () => rej(r.error);
      r.onblocked = () => rej(new Error("Close Volery everywhere else on this computer, then try again."));
    });
    return { ok: true };
  },

  async forgetBrowser() {
    // Best effort: tell the devices to stop sending notifications here.
    const sub = await kvGet<PushSub>("push").catch(() => undefined);
    if (sub && ws && authed) await Promise.race([publishPush(null, sub.endpoint).catch(() => {}), sleep(3000)]);
    dropKeys();
    // Other tabs hold the keys in memory too, and would save them again.
    tabs?.postMessage("signed-out");
    // Everything this browser kept: keys (and set-aside old ones), push, history cache.
    await tx("kv", "readwrite", (t) => void t.objectStore("kv").clear());
    await cacheDel();
    return { ok: true };
  },
};

function dropKeys() {
  wantConnection = false;
  generation++;
  if (reconnectTimer) clearTimeout(reconnectTimer);
  reconnectTimer = null;
  connecting = false;
  if (ws) abandon(ws, "this browser was reset", false);
  link = null;
  client?.free();
  client = null;
  loaded.clear();
  wanted.clear();
  held = [];
}

const tabs = typeof BroadcastChannel === "undefined" ? null : new BroadcastChannel("volery-tabs");
if (tabs)
  tabs.onmessage = (e: MessageEvent) => {
    if (e.data !== "signed-out") return;
    dropKeys();
    emit({ type: "signed-out" });
  };

// Our own envelopes don't come back to this connection, so show them locally.
// (After a reload they arrive through history and are verified like any other.)
// Returns the id the "sent"/"send-failed" events refer to.
function emitOwn(session: string, device: string | null, isOpen: boolean, payload: Payload, o: { pending?: boolean; index?: number }): string {
  const envelopeId = crypto.randomUUID();
  emit({
    type: "envelope",
    ev: {
      kind: "session",
      session,
      index: o.index ?? null,
      slot: null,
      envelopeId,
      from: client!.endpointId(),
      fromRole: "client",
      device,
      isOpen,
      mine: true,
      local: true,
      pending: o.pending,
      ts: Date.now(),
      payload,
    },
  });
  return envelopeId;
}

// `start` runs once per worker: React strict mode calls it twice in development,
// and a second call must not open a second connection.
const startOnce = methods.start;
let started: ReturnType<RpcMethods["start"]> | null = null;
methods.start = (server) => (started ??= startOnce(server));

self.onmessage = async (e: MessageEvent<{ id: number; method: keyof RpcMethods; args: unknown[] }>) => {
  const { id, method, args } = e.data;
  try {
    const fn = methods[method] as (...a: unknown[]) => Promise<unknown>;
    const value = await fn(...args);
    self.postMessage({ id, ok: true, value });
  } catch (err) {
    self.postMessage({ id, ok: false, error: err instanceof Error ? err.message : String(err) });
  }
};

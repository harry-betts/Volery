/// <reference lib="webworker" />
// The client runtime. Owns the WebSocket, local key storage and the Rust core
// (WebAssembly). The UI thread only ever sees decrypted, verified events.
//
//   UI ──rpc──▶ worker ──frames──▶ server
//   UI ◀─events── worker ◀─frames── server

import init, { Client, LinkRequest, decodeServerFrame, frameFetchBackup, recoverClient, selfTest } from "./pkg/volery_core_wasm.js";
import type { Payload } from "../generated/Payload";
import type { TaskSpec } from "../generated/TaskSpec";
import type { CoreEvent, RpcMethods, SessionMeta, WorkerEvent } from "./types";

const ready = init();
let client: Client | null = null;
let link: LinkRequest | null = null;
let serverUrl = "";
/** Release signing key the server advertises; join codes pin it for devices. */
let releaseKey: string | null = null;
let pushKey: string | null = null;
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

function idb(): Promise<IDBDatabase> {
  return new Promise((res, rej) => {
    const r = indexedDB.open("volery", 2);
    r.onupgradeneeded = () => {
      if (!r.result.objectStoreNames.contains("kv")) r.result.createObjectStore("kv");
      // Encrypted, signed envelopes of recently viewed chats (never plaintext).
      if (!r.result.objectStoreNames.contains("history")) r.result.createObjectStore("history");
    };
    r.onsuccess = () => res(r.result);
    r.onerror = () => rej(r.error);
  });
}
async function kvGet<T>(key: string): Promise<T | undefined> {
  const db = await idb();
  return new Promise((res, rej) => {
    const r = db.transaction("kv").objectStore("kv").get(key);
    r.onsuccess = () => res(r.result as T | undefined);
    r.onerror = () => rej(r.error);
  });
}
async function kvSet(key: string, value: unknown): Promise<void> {
  const db = await idb();
  return new Promise((res, rej) => {
    const t = db.transaction("kv", "readwrite");
    t.objectStore("kv").put(value, key);
    t.oncomplete = () => res();
    t.onerror = () => rej(t.error);
  });
}
type CachedPage = { keys: Uint8Array[]; records: { index: number; env: Uint8Array }[]; at: number };
const CACHE_SESSIONS = 50;

async function cacheGet(session: string): Promise<CachedPage | undefined> {
  const db = await idb();
  return new Promise((res) => {
    const r = db.transaction("history").objectStore("history").get(session);
    r.onsuccess = () => res(r.result as CachedPage | undefined);
    r.onerror = () => res(undefined);
  });
}

async function cachePut(session: string, page: CachedPage): Promise<void> {
  const db = await idb();
  await new Promise<void>((res) => {
    const t = db.transaction("history", "readwrite");
    const store = t.objectStore("history");
    store.put(page, session);
    // Keep only the most recently viewed chats.
    const all = store.getAll();
    const keys = store.getAllKeys();
    t.oncomplete = () => res();
    t.onerror = () => res();
    keys.onsuccess = () => {
      const pages = (all.result as CachedPage[]).map((p, i) => ({ at: p.at, key: keys.result[i] }));
      if (pages.length <= CACHE_SESSIONS) return;
      pages.sort((a, b) => a.at - b.at);
      for (const p of pages.slice(0, pages.length - CACHE_SESSIONS)) store.delete(p.key);
    };
  });
}

async function cacheDel(session?: string): Promise<void> {
  const db = await idb();
  await new Promise<void>((res) => {
    const t = db.transaction("history", "readwrite");
    if (session) t.objectStore("history").delete(session);
    else t.objectStore("history").clear();
    t.oncomplete = () => res();
    t.onerror = () => res();
  });
}

async function kvDel(key: string): Promise<void> {
  const db = await idb();
  return new Promise((res) => {
    const t = db.transaction("kv", "readwrite");
    t.objectStore("kv").delete(key);
    t.oncomplete = () => res();
  });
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

type Reply = { t: "reply"; rid: number; ok?: Record<string, unknown> & { t: string }; error?: { code: string; message: string } };

let ws: WebSocket | null = null;
let rid = 1;
const pending = new Map<number, (r: Reply) => void>();
let lastCursor = 0;
let authed = false;
/** Oldest `updated` time in the loaded session index (for paging further back). */
let sessionsBefore: number | null = null;
/** Sessions whose keys and latest records we've loaded. */
const loaded = new Set<string>();
const loading = new Map<string, Promise<void>>();
/** RPC requests waiting for the device's reply. */
const rpcWaiting = new Map<string, { resolve: (v: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>();
const PAGE = 200;
let backoff = 1000;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
let wantConnection = false;

function wsUrl(server: string) {
  const u = new URL(server);
  u.protocol = u.protocol === "https:" ? "wss:" : "ws:";
  u.pathname = "/v1/ws";
  return u.toString();
}

function openSocket(): Promise<void> {
  return new Promise((resolve, reject) => {
    const s = new WebSocket(wsUrl(serverUrl));
    s.binaryType = "arraybuffer";
    s.onopen = () => {
      ws = s;
      resolve();
    };
    s.onerror = () => reject(new Error(`Can't reach the server at ${serverUrl}`));
    s.onclose = () => {
      if (ws === s) {
        ws = null;
        authed = false;
        for (const [, p] of pending) p({ t: "reply", rid: 0, error: { code: "closed", message: "connection lost" } });
        pending.clear();
        emit({ type: "connection", state: "offline" });
        scheduleReconnect();
      }
    };
    s.onmessage = (m) => onFrame(new Uint8Array(m.data as ArrayBuffer));
  });
}

function request(build: (rid: number) => Uint8Array): Promise<NonNullable<Reply["ok"]>> {
  if (!ws || ws.readyState !== WebSocket.OPEN) return Promise.reject(new Error("Not connected to the server"));
  const id = rid++;
  const bytes = build(id);
  return new Promise((resolve, reject) => {
    pending.set(id, (r) => (r.ok ? resolve(r.ok) : reject(new ServerError(r.error!.code, r.error!.message))));
    ws!.send(bytes as BufferSource);
  });
}

class ServerError extends Error {
  constructor(
    public code: string,
    message: string,
  ) {
    super(message);
  }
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
    p?.(f);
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
        void refreshRoster();
      }
      break;
    case "presence":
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

function deliver(cursor: number, index: number | null, env: Uint8Array) {
  if (!client) return;
  if (index === null) lastCursor = Math.max(lastCursor, cursor);
  let ev: CoreEvent | null;
  try {
    ev = client.receive(env, index ?? undefined) as CoreEvent | null;
  } catch (e) {
    emit({ type: "warning", message: `Rejected a message that failed verification: ${String(e)}` });
    return;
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

/** Fetches a page of a session's records (latest first page, or before `before`). */
async function loadHistory(session: string, before?: number): Promise<void> {
  const key = `${session}:${before ?? "latest"}`;
  const running = loading.get(key);
  if (running) return running;
  const p = (async () => {
    // Show the cached page at once (verified and decrypted like anything from
    // the server); the fresh page below fills in whatever is new.
    if (before === undefined && !loaded.has(session)) {
      const c = await cacheGet(session).catch(() => undefined);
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
    if (before === undefined) void cachePut(session, { keys: r.keys as Uint8Array[], records, at: Date.now() }).catch(() => {});
    emit({ type: "history", session, oldest: records.length ? records[0].index : 0, count: r.count as number });
  })().finally(() => loading.delete(key));
  loading.set(key, p);
  return p;
}

/** Makes sure we hold a session's keys before sealing into it. */
async function ensureSession(session: string) {
  if (!loaded.has(session)) await loadHistory(session);
}

async function loadSessions(before: number | null) {
  const r = await request((id) => Client.frameListSessions(id, before ?? undefined, 50));
  const metas = (r.sessions as (SessionMeta & { open: Uint8Array })[]) ?? [];
  // Decrypt each session's opening message (title, agent, task).
  for (const m of metas) deliver(0, 0, m.open);
  if (metas.length) sessionsBefore = metas[metas.length - 1].updated;
  emit({ type: "sessions", metas: metas.map(({ open: _, ...m }) => m), more: metas.length === 50 });
}

async function refreshRoster() {
  const r = await request((id) => Client.frameSimple(id, "get_roster"));
  emit({ type: "roster", roster: client!.applyChain(r.chain as Uint8Array[]) });
  // Keeps the newest roster seen (rollback protection), and keys settled from an interrupted removal.
  await saveClient();
  if (client!.handoffPending()) void handoff().catch(() => {});
}

let handingOff: Promise<void> | null = null;

/** After the account keys rotated (a browser was removed) or a recovery
 * upgraded the backup: hands the keyring to the other browsers (wrapped to
 * each one's own key) and re-seals the recovery backup. Until both went
 * through, the core keeps the flag (saved), and every connect tries again. */
function handoff(): Promise<void> {
  return (handingOff ??= (async () => {
    try {
      await send(client!.sealKeyringSlot());
      await request((id) => client!.frameUpdateBackup(id));
      client!.handoffDone();
      await saveClient();
    } finally {
      handingOff = null;
    }
  })());
}

async function connect() {
  if (!client) return;
  wantConnection = true;
  emit({ type: "connection", state: "connecting" });
  try {
    await openSocket();
    const ch = await request((id) => client!.frameHello(id));
    await request((id) => client!.frameAuth(id, ch.nonce as Uint8Array, ch.serverId as Uint8Array));
    authed = true;
    backoff = 1000;
    const info = await request((id) => Client.frameSimple(id, "info"));
    releaseKey = (info.releaseKey as string | null) ?? null;
    pushKey = (info.pushKey as string | null) ?? null;
    await refreshRoster();
    const p = await request((id) => Client.frameSimple(id, "presence"));
    emit({ type: "presence-all", online: p.online as string[] });
    emit({ type: "connection", state: "syncing" });
    // Device state (status, running sessions, approvals) and our keyring, if rotated.
    const slots = await request((id) => Client.frameSimple(id, "get_slots"));
    for (const env of slots.slots as Uint8Array[]) deliver(0, null, env);
    await loadSessions(null);
    // Reload sessions we were looking at before a reconnect.
    for (const sid of [...loaded]) {
      loaded.delete(sid);
      void loadHistory(sid).catch(() => {});
    }
    await request((id) => Client.frameSync(id, lastCursor));
    emit({ type: "connection", state: "online" });
    const sub = await kvGet<PushSub>("push");
    if (sub) void publishPush(sub).catch(() => {});
  } catch (e) {
    emit({ type: "connection", state: "offline", error: e instanceof Error ? e.message : String(e) });
    ws?.close();
    if (e instanceof ServerError && e.code === "unauthorized") {
      // This browser was removed from the account.
      emit({ type: "removed" });
      wantConnection = false;
      return;
    }
    scheduleReconnect();
  }
}

function scheduleReconnect() {
  if (!wantConnection || reconnectTimer) return;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    void connect();
  }, backoff);
  backoff = Math.min(backoff * 2, 30_000);
}

async function withSocket<T>(f: () => Promise<T>): Promise<T> {
  // For flows before we're a member (sign-up, recovery, linking).
  if (!ws || ws.readyState !== WebSocket.OPEN) await openSocket();
  return f();
}

// ---------------------------------------------------------------- rpc --

async function send(env: Uint8Array) {
  await request((id) => Client.frameSend(id, env));
}

/** Removes a browser: the account keys rotate (ADR 0006), so it keeps nothing
 * that reads new history. The rotated keys are saved *before* the new roster
 * goes out: if the tab closes or the connection drops midway, the next
 * connect learns from the server's roster whether the removal happened and
 * keeps or drops them. Then the handoff delivers them to the other browsers. */
async function removeBrowser(endpoint: string) {
  client!.prepareRemoveBrowser(endpoint);
  await saveClient();
  try {
    await request((id) => client!.framePendingRoster(id));
  } catch (e) {
    // Lost connection after sending: the server may have taken it; keep the keys
    // until the roster says. Anything else means nothing changed.
    if (!(e instanceof ServerError && e.code === "closed")) {
      client!.discardRoster();
      await saveClient();
    }
    throw e;
  }
  emit({ type: "roster", roster: client!.commitRoster() });
  await saveClient();
  // If this fails it's retried on every connect until it goes through.
  await handoff().catch(() => {});
}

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
      notice =
        "This browser had keys from an older version of Volery that this version can't read. They were set aside. Recover with your recovery key, or link this browser from another one.";
    }
    try {
      const info = await withSocket(() => request((id) => Client.frameSimple(id, "info")));
      return { phase: "setup", serverName: info.name as string, signup: info.signup as string, hasAccounts: info.hasAccounts as boolean, notice };
    } catch (e) {
      return { phase: "setup", error: e instanceof Error ? e.message : String(e) };
    }
  },

  async createAccount(name, signupToken) {
    await ready;
    const c = Client.create(name);
    await withSocket(() => request((id) => c.frameCreateAccount(id, signupToken ?? null)));
    c.accountCreated();
    const kit = c.takeRecoveryKit()!;
    client = c;
    await saveClient();
    ws?.close();
    void connect();
    return { recoveryKit: kit, accountId: c.accountId(), endpointId: c.endpointId(), safetyCode: c.safetyCode() };
  },

  async recover(kit, name) {
    await ready;
    const b = await withSocket(() => request((id) => frameFetchBackup(id, kit)));
    const c = recoverClient(kit, b.backup as Uint8Array);
    const r = await request((id) => c.frameGetRosterFor(id));
    c.applyChain(r.chain as Uint8Array[]);
    await request((id) => c.frameAddSelf(id, name));
    c.commitRoster();
    client = c;
    await saveClient();
    ws?.close();
    void connect();
    return { accountId: c.accountId(), endpointId: c.endpointId(), safetyCode: c.safetyCode() };
  },

  async linkStart() {
    await ready;
    link = new LinkRequest();
    const l = link;
    await withSocket(() => request((id) => l.frameOffer(id)));
    // Poll until an existing browser approves.
    void (async () => {
      for (let i = 0; i < 450 && link === l; i++) {
        await new Promise((r) => setTimeout(r, 2000));
        try {
          const r = await withSocket(() => request((id) => l.framePoll(id)));
          if (r.wrappedKeyring) {
            client = l.finish(r.wrappedKeyring as Uint8Array);
            link = null;
            await saveClient();
            ws?.close();
            void connect();
            emit({ type: "linked", accountId: client.accountId(), endpointId: client.endpointId(), safetyCode: client.safetyCode() });
            return;
          }
        } catch (e) {
          emit({ type: "warning", message: e instanceof Error ? e.message : String(e) });
          return;
        }
      }
    })();
    return { code: l.code(), safetyCode: l.safetyCode() };
  },

  async linkApprove(code, name, admin) {
    const offer = await request((id) => Client.frameLinkGet(id, code));
    await request((id) => client!.frameApproveLink(id, code, offer.endpoint as string, offer.sigPk as Uint8Array, offer.kemPk as Uint8Array, offer.mac as Uint8Array, name, admin));
    emit({ type: "roster", roster: client!.commitRoster() });
    await request((id) => client!.frameLinkComplete(id, code, offer.kemPk as Uint8Array));
    return { ok: true };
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
    try {
      await request((id) => client!.frameApproveDevice(id, p.token, p.endpoint, p.sigPk, p.kemPk, p.mac, p.infoCt, name));
    } catch (e) {
      client!.discardRoster();
      throw e;
    }
    emit({ type: "roster", roster: client!.commitRoster() });
    // The new device should know where to send notifications.
    const sub = await kvGet<PushSub>("push");
    if (sub) void publishPush(sub).catch(() => {});
    return { ok: true };
  },

  async rosterEdit(op, endpoint, name) {
    const view = client!.rosterView() as { endpoints: { id: string; role: string }[] };
    const isBrowser = op === "revoke" && view.endpoints.some((e) => e.id === endpoint && e.role === "client");
    if (isBrowser) {
      await removeBrowser(endpoint);
      return { ok: true };
    }
    try {
      await request((id) =>
        op === "rename"
          ? client!.frameRename(id, endpoint, name ?? "")
          : op === "revoke"
            ? client!.frameRevoke(id, endpoint)
            : op === "admin"
              ? client!.frameSetAdmin(id, endpoint, name === "on")
              : client!.frameSetOrchestrator(id, endpoint, name === "on"),
      );
    } catch (e) {
      client!.discardRoster();
      throw e;
    }
    emit({ type: "roster", roster: client!.commitRoster() });
    return { ok: true };
  },

  async moreSessions() {
    await loadSessions(sessionsBefore);
    return { ok: true };
  },

  async loadHistory(session, before) {
    await loadHistory(session, before);
    return { ok: true };
  },

  async publishNotes(notes) {
    await send(client!.sealNotesSlot(notes));
    return { ok: true };
  },

  async pushKey() {
    return pushKey;
  },

  async pushSubscribed(sub) {
    const prev = await kvGet<PushSub>("push");
    await publishPush(sub, prev?.endpoint);
    if (sub) await kvSet("push", sub);
    else await kvDel("push");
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
    await cacheDel(session).catch(() => {});
    return { ok: true };
  },

  async rpc(device, method, params, timeoutMs) {
    const reqId = crypto.randomUUID();
    const env = client!.sealRpc(device, reqId, method, params ?? null);
    const result = new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        rpcWaiting.delete(reqId);
        reject(new Error("The device didn't answer (is it online?)"));
      }, timeoutMs ?? 20_000);
      rpcWaiting.set(reqId, { resolve, reject, timer });
    });
    await send(env);
    return result;
  },

  async openSession(p) {
    const r = client!.openSession(p.device, p.agent, p.cwd, p.title ?? null, p.prompt, p.task ?? null, p.workspace ?? null, p.start ?? null) as {
      session: string;
      envelope: Uint8Array;
      task: TaskSpec | null;
    };
    emitOwn(r.session, p.device, true, {
      type: "session_open",
      agent: p.agent,
      cwd: p.cwd,
      title: p.title ?? null,
      prompt: p.prompt,
      origin: null,
      task: r.task,
      ...(p.workspace ? { workspace: { id: p.workspace.id, branch: p.workspace.branch, base: p.workspace.base ?? null } } : {}),
    });
    loaded.add(r.session);
    await send(r.envelope);
    return { session: r.session };
  },

  async sendInSession(session, payload) {
    await ensureSession(session);
    const env = client!.sealInSession(session, payload);
    emitOwn(session, null, false, payload);
    await send(env);
    return { ok: true };
  },

  async sendPolicy(device, policy) {
    await send(client!.sealPolicy(device, policy));
    return { ok: true };
  },

  async selfTest() {
    await ready;
    const t0 = performance.now();
    const value = selfTest();
    return { value, ms: performance.now() - t0 };
  },

  async forgetBrowser() {
    wantConnection = false;
    ws?.close();
    client?.free();
    client = null;
    await kvDel("client");
    await cacheDel().catch(() => {});
    return { ok: true };
  },
};

// Our own envelopes don't come back to this connection, so show them locally.
// (After a reload they arrive through history and are verified like any other.)
function emitOwn(session: string, device: string | null, isOpen: boolean, payload: Payload) {
  emit({
    type: "envelope",
    ev: {
      kind: "session",
      session,
      index: isOpen ? 0 : null,
      slot: null,
      envelopeId: crypto.randomUUID(),
      from: client!.endpointId(),
      fromRole: "client",
      device,
      isOpen,
      mine: true,
      local: true,
      ts: Date.now(),
      payload,
    },
  });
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

void authed;

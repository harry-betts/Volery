/// <reference lib="webworker" />
// The client runtime. Owns the WebSocket, local key storage and the Rust core
// (WebAssembly). The UI thread only ever sees decrypted, verified events.
//
//   UI ──rpc──▶ worker ──frames──▶ server
//   UI ◀─events── worker ◀─frames── server

import init, { Client, LinkRequest, decodeServerFrame, frameFetchBackup, recoverClient, selfTest } from "./pkg/volery_core_wasm.js";
import type { Payload } from "../generated/Payload";
import type { TaskSpec } from "../generated/TaskSpec";
import type { RpcMethods, WorkerEvent } from "./types";

const ready = init();
let client: Client | null = null;
let link: LinkRequest | null = null;
let serverUrl = "";

// ---------------------------------------------------------------- storage --
// Secrets live in IndexedDB, sealed with a non-extractable AES-GCM key that is
// itself stored in IndexedDB (structured-cloned CryptoKey). It stops casual
// extraction of the raw key material; it does not stop a compromised browser.

function idb(): Promise<IDBDatabase> {
  return new Promise((res, rej) => {
    const r = indexedDB.open("volery", 1);
    r.onupgradeneeded = () => r.result.createObjectStore("kv");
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
      deliver(push.cursor as number, push.env as Uint8Array);
      break;
    case "roster":
      try {
        emit({ type: "roster", roster: client!.applyRoster(push.roster as Uint8Array) });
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

function deliver(cursor: number, env: Uint8Array) {
  if (!client) return;
  lastCursor = Math.max(lastCursor, cursor);
  try {
    const ev = client.receive(env);
    if (ev) emit({ type: "envelope", cursor, ev });
  } catch (e) {
    emit({ type: "warning", message: `Rejected a message that failed verification: ${String(e)}` });
  }
}

async function refreshRoster() {
  const r = await request((id) => Client.frameSimple(id, "get_roster"));
  emit({ type: "roster", roster: client!.applyChain(r.chain as Uint8Array[]) });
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
    await refreshRoster();
    const p = await request((id) => Client.frameSimple(id, "presence"));
    emit({ type: "presence-all", online: p.online as string[] });
    emit({ type: "connection", state: "syncing" });
    await request((id) => Client.frameSync(id, lastCursor));
    emit({ type: "connection", state: "online" });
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

const methods: RpcMethods = {
  async start(server) {
    await ready;
    serverUrl = server;
    if (await loadClient()) {
      void connect();
      return { phase: "member", accountId: client!.accountId(), endpointId: client!.endpointId(), safetyCode: client!.safetyCode() };
    }
    try {
      const info = await withSocket(() => request((id) => Client.frameSimple(id, "info")));
      return { phase: "setup", serverName: info.name as string, signup: info.signup as string, hasAccounts: info.hasAccounts as boolean };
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

  async linkApprove(code, name) {
    const offer = await request((id) => Client.frameLinkGet(id, code));
    await request((id) => client!.frameApproveLink(id, code, offer.endpoint as string, offer.sigPk as Uint8Array, offer.kemPk as Uint8Array, offer.mac as Uint8Array, name));
    emit({ type: "roster", roster: client!.commitRoster() });
    await request((id) => client!.frameLinkComplete(id, code, offer.kemPk as Uint8Array));
    return { ok: true };
  },

  async createEnrolToken() {
    const r = await request((id) => Client.frameSimple(id, "create_enrol_token"));
    const code = client!.makeJoinCode(serverUrl, r.token as string);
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
    return { ok: true };
  },

  async rosterEdit(op, endpoint, name) {
    try {
      await request((id) =>
        op === "rename" ? client!.frameRename(id, endpoint, name ?? "") : op === "revoke" ? client!.frameRevoke(id, endpoint) : client!.frameSetOrchestrator(id, endpoint),
      );
    } catch (e) {
      client!.discardRoster();
      throw e;
    }
    emit({ type: "roster", roster: client!.commitRoster() });
    return { ok: true };
  },

  async openSession(p) {
    const r = client!.openSession(p.device, p.agent, p.cwd, p.title ?? null, p.prompt, p.task ?? null) as {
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
    });
    await send(r.envelope);
    return { session: r.session };
  },

  async sendInSession(session, payload) {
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
    return { ok: true };
  },
};

// Our own envelopes don't come back to this connection, so show them locally.
// (After a reload they arrive through history sync and are verified like any other.)
function emitOwn(session: string, device: string | null, isOpen: boolean, payload: Payload) {
  emit({
    type: "envelope",
    cursor: 0,
    ev: {
      kind: "session",
      session,
      envelopeId: crypto.randomUUID(),
      from: client!.endpointId(),
      fromRole: "client",
      device,
      isOpen,
      mine: true,
      ts: Date.now(),
      payload,
    },
  });
}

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

// The UI's only door into the Rust core (DESIGN.md §5.0).
// Browser: WebAssembly in a Web Worker. Tauri (M8): a second implementation of
// the same `RpcMethods` interface that calls native Rust.

import type { RpcMethods, WorkerEvent } from "./types";

export * from "./types";

type Pending = { resolve: (v: unknown) => void; reject: (e: Error) => void };

const worker = new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
const pending = new Map<number, Pending>();
const listeners = new Set<(e: WorkerEvent) => void>();
let next = 1;
/** The worker has answered at least once (so it loaded). */
let alive = false;
/** Set when the worker couldn't start: every call fails with it. */
let dead: string | null = null;

function dispatch(e: WorkerEvent) {
  if (e.type === "signed-out") return location.reload();
  for (const l of listeners) l(e);
}

worker.onmessage = (m: MessageEvent<{ id?: number; ok?: boolean; value?: unknown; error?: string; event?: WorkerEvent }>) => {
  alive = true;
  const d = m.data;
  if (d.event) {
    dispatch(d.event);
    return;
  }
  const p = pending.get(d.id!);
  if (!p) return;
  pending.delete(d.id!);
  if (d.ok) p.resolve(d.value);
  else p.reject(new Error(d.error));
};

function fail(message: string) {
  dead = message;
  for (const [, p] of pending) p.reject(new Error(message));
  pending.clear();
  dispatch({ type: "fatal", message });
}

// The worker's script failed to load or run (an outdated page after an update,
// WebAssembly blocked…): without this every call would wait forever.
worker.onerror = (e) => {
  if (alive) {
    // An uncaught error inside a running worker: it keeps going.
    console.error("core worker error", e.message);
    return;
  }
  e.preventDefault();
  fail(`Volery couldn't start in this browser${e.message ? ` (${e.message})` : ""}. Reload the page to try again.`);
};
worker.onmessageerror = () => console.error("core worker sent a message that couldn't be read");

export const core = new Proxy({} as RpcMethods, {
  get: (_, method: string) => {
    const call = (...args: unknown[]) =>
      new Promise((resolve, reject) => {
        if (dead) return reject(new Error(dead));
        const id = next++;
        pending.set(id, { resolve, reject });
        worker.postMessage({ id, method, args });
      });
    if (method === "forgetBrowser") return (...args: unknown[]) => call(...args).then(async (v) => (await forgetLocally(), v));
    return call;
  },
});

/** What the page itself keeps for this browser (the worker clears its own storage). */
async function forgetLocally() {
  for (const k of Object.keys(localStorage)) if (k.startsWith("volery-") && k !== "volery-theme" && k !== "volery-server-url") localStorage.removeItem(k);
  try {
    const reg = await navigator.serviceWorker?.getRegistration("/sw.js");
    await (await reg?.pushManager.getSubscription())?.unsubscribe();
  } catch {
    // No service worker or push support: nothing to undo.
  }
}

export function onCoreEvent(f: (e: WorkerEvent) => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

// Coming back to the tab or the network: check the connection now (a laptop
// that slept may hold a dead socket, and the reconnect backoff may be long).
const wake = () => void core.wake().catch(() => {});
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") wake();
});
window.addEventListener("online", wake);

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

worker.onmessage = (m: MessageEvent<{ id?: number; ok?: boolean; value?: unknown; error?: string; event?: WorkerEvent }>) => {
  const d = m.data;
  if (d.event) {
    for (const l of listeners) l(d.event);
    return;
  }
  const p = pending.get(d.id!);
  if (!p) return;
  pending.delete(d.id!);
  if (d.ok) p.resolve(d.value);
  else p.reject(new Error(d.error));
};

export const core = new Proxy({} as RpcMethods, {
  get:
    (_, method: string) =>
    (...args: unknown[]) =>
      new Promise((resolve, reject) => {
        const id = next++;
        pending.set(id, { resolve, reject });
        worker.postMessage({ id, method, args });
      }),
});

export function onCoreEvent(f: (e: WorkerEvent) => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

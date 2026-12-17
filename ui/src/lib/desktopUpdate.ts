// The desktop app's own updates (desktop/src/update.rs). Checked at start and
// every few hours; nothing is downloaded until the person asks for it.

import { useSyncExternalStore } from "react";
import { isDesktop } from "./desktop";
import { toast } from "./store";

type State = { enabled: boolean; version: string | null; installing: boolean };

let state: State = { enabled: false, version: null, installing: false };
const subs = new Set<() => void>();
function set(patch: Partial<State>) {
  state = { ...state, ...patch };
  subs.forEach((f) => f());
}

function invoke<T>(cmd: string): Promise<T> {
  return (window as unknown as { __TAURI_INTERNALS__: { invoke<R>(cmd: string): Promise<R> } }).__TAURI_INTERNALS__.invoke<T>(cmd);
}

/** Whether this app can tell by itself that an update exists (AppImage, macOS, Windows). */
export function desktopUpdaterEnabled() {
  return state.enabled;
}

/** Asks the app's updater for a newer release. Fails when offline or while a release is still uploading. */
export function checkDesktopUpdate(): Promise<void> {
  if (!isDesktop || state.installing) return Promise.resolve();
  return invoke<{ enabled: boolean; version: string | null }>("update_check").then((r) => set(r));
}

function check() {
  checkDesktopUpdate().catch(() => {}); // the next check will do
}

export function installUpdate() {
  set({ installing: true });
  // On success the app restarts, so this only ever comes back with an error.
  invoke("update_install").catch((e) => {
    set({ installing: false });
    toast(String(e), "error");
  });
}

export function useDesktopUpdate(): State {
  return useSyncExternalStore(
    (f) => {
      subs.add(f);
      return () => subs.delete(f);
    },
    () => state,
  );
}

if (isDesktop) {
  check();
  setInterval(check, 6 * 60 * 60 * 1000);
}

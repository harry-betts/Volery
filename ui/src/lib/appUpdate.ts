// "Is this the newest Volery?" for the apps' Settings: asks GitHub for the
// latest release, and on the desktop also the app's own updater (which can
// install it). Nothing is sent but the request itself.

import { useSyncExternalStore } from "react";
import { checkDesktopUpdate, desktopUpdaterEnabled } from "./desktopUpdate";
import { isApp } from "./desktop";
import { LATEST_RELEASE_API } from "./project";

type State = { latest: string | null; checking: boolean; failed: boolean; checkedAt: number };

let state: State = { latest: null, checking: false, failed: false, checkedAt: 0 };
const subs = new Set<() => void>();
function set(patch: Partial<State>) {
  state = { ...state, ...patch };
  subs.forEach((f) => f());
}

async function latestRelease(): Promise<string> {
  const r = await fetch(LATEST_RELEASE_API, { headers: { Accept: "application/vnd.github+json" }, cache: "no-store" });
  if (!r.ok) throw new Error(`GitHub answered ${r.status}`);
  const tag = ((await r.json()) as { tag_name?: string }).tag_name;
  if (!tag) throw new Error("No release found");
  return tag.replace(/^v/, "");
}

/** Looks for a newer version now. */
export async function checkForUpdates() {
  if (!isApp || state.checking) return;
  set({ checking: true, failed: false });
  const [release, desktop] = await Promise.allSettled([latestRelease(), checkDesktopUpdate()]);
  set({
    checking: false,
    latest: release.status === "fulfilled" ? release.value : state.latest,
    // GitHub's answer is enough to know, and so is the app's own updater where it has one.
    failed: release.status === "rejected" && !(desktop.status === "fulfilled" && desktopUpdaterEnabled()),
    checkedAt: Date.now(),
  });
}

/** Checks when Settings opens, unless it did a few minutes ago. */
export function checkIfStale() {
  if (Date.now() - state.checkedAt > 5 * 60 * 1000) void checkForUpdates();
}

export function useAppUpdate(): State {
  return useSyncExternalStore(
    (f) => {
      subs.add(f);
      return () => subs.delete(f);
    },
    () => state,
  );
}

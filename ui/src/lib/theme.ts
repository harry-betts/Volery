// Light or dark. Follows the system until you pick one; public/theme-init.js applies the
// same rule before first paint.

import { useSyncExternalStore } from "react";

export type Theme = "dark" | "light";

const KEY = "volery-theme";
const system = window.matchMedia("(prefers-color-scheme: light)");
const listeners = new Set<() => void>();

function saved(): Theme | null {
  try {
    const t = localStorage.getItem(KEY);
    return t === "light" || t === "dark" ? t : null;
  } catch {
    return null;
  }
}

function current(): Theme {
  return saved() ?? (system.matches ? "light" : "dark");
}

function apply() {
  const t = current();
  document.documentElement.dataset.theme = t;
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", t === "light" ? "#ffffff" : "#161920");
  for (const f of listeners) f();
}

system.addEventListener("change", apply);
// Another tab picked a theme.
window.addEventListener("storage", (e) => e.key === KEY && apply());

function subscribe(f: () => void) {
  listeners.add(f);
  return () => listeners.delete(f);
}

/** Picks a theme for this browser, or `null` to follow the system again. */
export function setTheme(t: Theme | null) {
  try {
    if (t) localStorage.setItem(KEY, t);
    else localStorage.removeItem(KEY);
  } catch {
    /* storage blocked: nothing to remember it in */
  }
  apply();
}

/** `[theme, toggle, followsSystem]` */
export function useTheme(): [Theme, () => void, boolean] {
  const theme = useSyncExternalStore(subscribe, current);
  const follows = useSyncExternalStore(subscribe, () => saved() === null);
  return [theme, () => setTheme(theme === "dark" ? "light" : "dark"), follows];
}

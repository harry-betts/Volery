// The iPhone and iPad app (ios/) runs this same UI in a WKWebView. The native
// side sets __VOLERY_IOS__ before any script runs; in development,
// `localStorage.setItem("volery-dev-ios", "1")` shows the iOS UI in a browser.
//
// `html[data-ios]` is set in the app (safe areas, touch), and `html[data-phone]`
// while it's also phone-width: that's when the layout changes. A full-screen
// iPad gets the same layout as a laptop.

import { useSyncExternalStore } from "react";

type Tauri = { invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> };
const w = window as { __VOLERY_IOS__?: boolean; __TAURI_INTERNALS__?: Tauri };

export const isIOS = !!w.__VOLERY_IOS__ || (import.meta.env.DEV && localStorage.getItem("volery-dev-ios") === "1");

const narrow = window.matchMedia("(max-width: 767px)");
const phoneNow = () => isIOS && narrow.matches;
const subscribe = (f: () => void) => {
  narrow.addEventListener("change", f);
  return () => narrow.removeEventListener("change", f);
};

export function usePhone(): boolean {
  return useSyncExternalStore(subscribe, phoneNow);
}

/** Where a new chat on `device` is started (on a phone, the device's own page is its list of chats). */
export function newChatPath(device: string): string {
  return phoneNow() ? `/device/${device}/new` : `/device/${device}`;
}

export const isPhone = phoneNow;

/** Opens the system share sheet for a text file ("Save to Files" is in it). False if it was dismissed. */
export async function shareTextFile(name: string, text: string): Promise<boolean> {
  const file = new File([text], name, { type: "text/plain" });
  try {
    if (navigator.canShare?.({ files: [file] })) await navigator.share({ files: [file] });
    else if (navigator.share) await navigator.share({ text });
    else throw new Error("Sharing isn't available. Copy the key instead.");
    return true;
  } catch (e) {
    if (e instanceof DOMException && e.name === "AbortError") return false;
    throw e;
  }
}

if (isIOS) {
  const root = document.documentElement;
  root.dataset.ios = "";
  const mark = () => root.toggleAttribute("data-phone", narrow.matches);
  mark();
  narrow.addEventListener("change", mark);

  // Edge to edge (the layout handles the safe areas), and no zooming the app's chrome.
  document.querySelector('meta[name="viewport"]')?.setAttribute("content", "width=device-width, initial-scale=1, maximum-scale=1, viewport-fit=cover");

  // The keyboard covers a WKWebView instead of resizing it: size the app to
  // what's still visible, so the message box sits on top of the keyboard.
  const vv = window.visualViewport;
  let full = 0;
  let width = 0;
  const size = () => {
    if (!vv) return;
    if (window.innerWidth !== width) {
      width = window.innerWidth;
      full = 0;
    }
    full = Math.max(full, vv.height, window.innerHeight);
    const keyboard = full - vv.height > 120;
    root.toggleAttribute("data-keyboard", keyboard);
    root.style.setProperty("--app-h", `${Math.round(vv.height)}px`);
    // iOS scrolls the page to reveal the focused field; the layout already has.
    if (window.scrollY) window.scrollTo(0, 0);
  };
  size();
  vv?.addEventListener("resize", size);
  vv?.addEventListener("scroll", size);

  // Links to the web open in Safari; the app's own window only ever shows Volery.
  document.addEventListener(
    "click",
    (e) => {
      const a = e.target instanceof Element ? e.target.closest("a[href]") : null;
      if (!(a instanceof HTMLAnchorElement) || !w.__TAURI_INTERNALS__) return;
      if (!/^(https?|mailto):$/.test(a.protocol) || a.origin === location.origin) return;
      e.preventDefault();
      e.stopPropagation();
      void w.__TAURI_INTERNALS__.invoke("open_link", { url: a.href });
    },
    true,
  );
}

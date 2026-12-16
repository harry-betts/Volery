import { isIOS } from "./ios";

// The desktop app (desktop/) and the iOS app (ios/) run this same UI in a native window. It's served
// from the app itself, so the server's address is something the person enters,
// and a few things a browser does are asked of the Rust side instead.

type Tauri = { invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> };
const tauri = (window as { __TAURI_INTERNALS__?: Tauri }).__TAURI_INTERNALS__;

/** In the desktop or iOS app, rather than a browser tab. */
export const isApp = !!tauri || isIOS;
export const isDesktop = !!tauri && !isIOS;
if (isDesktop && /Linux/.test(navigator.userAgent)) document.documentElement.dataset.webkitgtk = "";

const SERVER_KEY = "volery-server-url";

/** The Volery server's origin; null in the desktop app until one is entered. */
export function savedServer(): string | null {
  return isApp ? localStorage.getItem(SERVER_KEY) : location.origin;
}

/** The Volery server's origin, for connecting and for commands shown to the person. */
export function serverOrigin(): string {
  return savedServer() ?? location.origin;
}

/** This build's version. In a browser it's the server's; the apps carry their own. */
export const appVersion: string = __APP_VERSION__;

/** Whether release `a` is newer than release `b` ("0.1.10" is newer than "0.1.9"). */
export function newerThan(a: string, b: string): boolean {
  const [x, y] = [a, b].map((v) => v.split(".").map((n) => parseInt(n, 10) || 0));
  for (let i = 0; i < 3; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  return false;
}

/** What this client is called in the interface. */
export const thisClient = isApp ? "this app" : "this browser";

/** An origin from what was typed ("volery.example.com", "localhost:7878", a full URL). */
export function parseServer(input: string): string | null {
  let text = input.trim();
  if (!text) return null;
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(text)) {
    const local = /^(localhost|127\.|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|\[::1\])/i.test(text);
    text = `${local ? "http" : "https"}://${text}`;
  }
  try {
    const u = new URL(text);
    return (u.protocol === "https:" || u.protocol === "http:") && u.hostname ? u.origin : null;
  } catch {
    return null;
  }
}

/** Resolves if a WebSocket to the server's API opens. */
function probe(origin: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const fail = () => {
      clearTimeout(timer);
      s.close();
      reject(new Error(`Couldn't reach a Volery server at ${origin}. Check the address and that the server is running.`));
    };
    const s = new WebSocket(`${origin.replace(/^http/, "ws")}/v1/ws`);
    const timer = setTimeout(fail, 12_000);
    s.onerror = fail;
    s.onopen = () => {
      clearTimeout(timer);
      s.onerror = null;
      s.close();
      resolve();
    };
  });
}

/** Checks the address, remembers it and restarts the UI against it. */
export async function connectTo(origin: string): Promise<void> {
  await probe(origin);
  localStorage.setItem(SERVER_KEY, origin);
  location.replace("/");
}

/** Back to the screen that asks for the server's address. Only for a client that isn't signed in. */
export function forgetServer() {
  localStorage.removeItem(SERVER_KEY);
  location.replace("/");
}

export function saveRecoveryKit(text: string): Promise<boolean> {
  return tauri!.invoke<boolean>("save_recovery_kit", { text });
}

export function nativeNotify(title: string, body: string, path: string): Promise<void> {
  return tauri!.invoke("notify", { title, body, path });
}

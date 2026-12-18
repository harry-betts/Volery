// The page's side of web push: routing notification clicks inside the app, and
// keeping the devices' copy of this browser's push subscription current.

import { core, onCoreEvent } from "../core";

const supported = typeof navigator !== "undefined" && "serviceWorker" in navigator && typeof window !== "undefined" && "PushManager" in window;

/** Goes to `url` inside the app, without reloading it (the router follows popstate). */
export function openInApp(url: string) {
  if (location.pathname + location.search + location.hash === url) return;
  const idx = ((history.state as { idx?: number } | null)?.idx ?? 0) + 1;
  history.pushState({ usr: null, key: Math.random().toString(36).slice(2, 10), idx }, "", url);
  dispatchEvent(new PopStateEvent("popstate", { state: history.state }));
}

/** Tells the core about this browser's current push subscription, if it changed
 * (browsers rotate them) or went away. Only once notifications were turned on here. */
async function checkPush() {
  const reg = await navigator.serviceWorker.getRegistration("/sw.js");
  if (!reg) return;
  const sub = await reg.pushManager.getSubscription();
  const j = sub?.toJSON();
  await core.pushCheck(sub && j?.keys?.p256dh && j.keys.auth ? { endpoint: sub.endpoint, p256dh: j.keys.p256dh, auth: j.keys.auth } : null);
}

if (supported) {
  navigator.serviceWorker.addEventListener("message", (e: MessageEvent<{ type?: string; url?: unknown }>) => {
    const d = e.data;
    if (d?.type === "volery-open" && typeof d.url === "string" && d.url.startsWith("/")) {
      // Answer, so the service worker knows this page handled it.
      e.ports[0]?.postMessage("ok");
      openInApp(d.url);
    } else if (d?.type === "volery-push-changed") {
      void checkPush().catch(() => {});
    }
  });

  // Once per page load, when first connected.
  let checked = false;
  const off = onCoreEvent((e) => {
    if (checked || e.type !== "connection" || e.state !== "online") return;
    checked = true;
    off();
    void checkPush().catch(() => {});
  });
}

function b64ToBytes(s: string): Uint8Array {
  const b = atob(
    s
      .replace(/-/g, "+")
      .replace(/_/g, "/")
      .padEnd(Math.ceil(s.length / 4) * 4, "="),
  );
  return Uint8Array.from(b, (c) => c.charCodeAt(0));
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The registration once its worker is active: `pushManager.subscribe` fails before that. */
async function activeRegistration(): Promise<ServiceWorkerRegistration> {
  const reg = await navigator.serviceWorker.register("/sw.js");
  const sw = reg.installing ?? reg.waiting;
  if (!reg.active && sw) {
    await new Promise<void>((resolve) => {
      const done = () => sw.state === "activated" && (sw.removeEventListener("statechange", done), resolve());
      sw.addEventListener("statechange", done);
      done();
    });
  }
  return reg;
}

function sameKey(sub: PushSubscription, key: Uint8Array): boolean {
  const k = sub.options.applicationServerKey;
  if (!k) return false;
  const a = new Uint8Array(k);
  return a.length === key.length && a.every((v, i) => v === key[i]);
}

/** Subscribes this browser to web push and hands the subscription to the core.
 * Must start from a click (the permission prompt needs one). The first
 * subscription after a worker is installed, or before the browser has reached
 * its push service, often fails once: retried here rather than by a second click. */
export async function enablePush(serverKey: string): Promise<void> {
  const permission = Notification.permission === "granted" ? "granted" : await Notification.requestPermission();
  if (permission !== "granted") {
    throw new Error(permission === "denied" ? "Notifications are blocked. Allow them in your browser's site settings." : "Notifications weren't allowed.");
  }
  const reg = await activeRegistration();
  const key = b64ToBytes(serverKey);
  let sub: PushSubscription | null = null;
  let last: unknown;
  for (let attempt = 0; attempt < 4 && !sub; attempt++) {
    if (attempt) await sleep(600 * attempt);
    try {
      const existing = await reg.pushManager.getSubscription();
      // One for another server key (the server's changed) can't be reused.
      if (existing && !sameKey(existing, key)) await existing.unsubscribe();
      sub = existing && sameKey(existing, key) ? existing : await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key as BufferSource });
    } catch (e) {
      last = e;
    }
  }
  if (!sub) {
    const why = last instanceof Error ? last.message : String(last);
    throw new Error(`Couldn't reach your browser's notification service (${why}).`);
  }
  const j = sub.toJSON();
  if (!j.keys?.p256dh || !j.keys.auth) throw new Error("Couldn't turn on notifications. Try again.");
  // Loaded when needed: desktopNotifications uses the store, which imports this file.
  void import("./desktopNotifications").then((m) => m.shareKindsWithServiceWorker());
  await core.pushSubscribed({ endpoint: sub.endpoint, p256dh: j.keys.p256dh, auth: j.keys.auth });
}

export async function disablePush(): Promise<void> {
  const reg = await navigator.serviceWorker.getRegistration("/sw.js");
  await (await reg?.pushManager.getSubscription())?.unsubscribe();
  await core.pushSubscribed(null);
}

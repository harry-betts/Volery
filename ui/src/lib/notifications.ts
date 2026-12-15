// The page's side of web push: routing notification clicks inside the app, and
// keeping the devices' copy of this browser's push subscription current.

import { core, onCoreEvent } from "../core";

const supported = typeof navigator !== "undefined" && "serviceWorker" in navigator && typeof window !== "undefined" && "PushManager" in window;

/** Goes to `url` inside the app, without reloading it (the router follows popstate). */
function openInApp(url: string) {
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

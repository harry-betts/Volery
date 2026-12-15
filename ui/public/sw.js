// Volery notifications. Push messages are encrypted by your device for this
// browser alone (RFC 8291); the browser decrypts them before this runs.
// Nothing here talks to the network.

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

self.addEventListener("push", (event) => {
  event.waitUntil(
    (async () => {
      let n = {};
      try {
        n = event.data ? event.data.json() : {};
      } catch {
        return;
      }
      // Don't interrupt someone who's looking at Volery right now.
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      if (windows.some((w) => w.visibilityState === "visible" && w.focused)) return;
      await self.registration.showNotification(String(n.title || "Volery"), {
        body: String(n.body || ""),
        tag: String(n.tag || "volery"),
        renotify: true,
        data: { url: typeof n.url === "string" && n.url.startsWith("/") ? n.url : "/" },
      });
    })(),
  );
});

/** Asks an open Volery page to show `url` itself (no reload); false if it doesn't answer. */
function askToOpen(client, url) {
  return new Promise((resolve) => {
    const ch = new MessageChannel();
    const timer = setTimeout(() => resolve(false), 1000);
    ch.port1.onmessage = () => {
      clearTimeout(timer);
      resolve(true);
    };
    client.postMessage({ type: "volery-open", url }, [ch.port2]);
  });
}

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const url = event.notification.data?.url || "/";
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      // Prefer the tab the person used last.
      const w = windows.find((c) => c.focused) || windows.find((c) => c.visibilityState === "visible") || windows[0];
      if (w) {
        if ("focus" in w) await w.focus().catch(() => {});
        // A page from before this version doesn't answer: load the URL instead.
        if (!(await askToOpen(w, url)) && "navigate" in w) await w.navigate(url).catch(() => {});
        return;
      }
      await self.clients.openWindow(url);
    })(),
  );
});

// The browser replaced or expired the push subscription: make a new one, and let
// open pages hand it to the devices (or the next page load will, by comparing).
self.addEventListener("pushsubscriptionchange", (event) => {
  event.waitUntil(
    (async () => {
      const key = event.oldSubscription?.options?.applicationServerKey;
      if (!event.newSubscription && key) {
        await self.registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key }).catch(() => null);
      }
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      for (const w of windows) w.postMessage({ type: "volery-push-changed" });
    })(),
  );
});

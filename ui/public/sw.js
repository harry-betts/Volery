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

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const url = event.notification.data?.url || "/";
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      for (const w of windows) {
        if ("focus" in w) {
          await w.focus();
          if ("navigate" in w) await w.navigate(url);
          return;
        }
      }
      await self.clients.openWindow(url);
    })(),
  );
});

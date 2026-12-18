// Volery notifications. Push messages are encrypted by your device for this
// browser alone (RFC 8291); the browser decrypts them before this runs.
// Nothing here talks to the network.

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

// Which kinds of notification this person turned off (set from Settings; the page can't
// share localStorage with this worker, so it keeps them in IndexedDB).
function prefsDb() {
  return new Promise((resolve, reject) => {
    const r = indexedDB.open("volery-sw", 1);
    r.onupgradeneeded = () => r.result.createObjectStore("kv");
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}
async function kindsOff() {
  try {
    const db = await prefsDb();
    return await new Promise((resolve) => {
      const q = db.transaction("kv").objectStore("kv").get("off");
      q.onsuccess = () => resolve(Array.isArray(q.result) ? q.result : []);
      q.onerror = () => resolve([]);
    });
  } catch {
    return [];
  }
}
async function setKindsOff(off) {
  const db = await prefsDb();
  await new Promise((resolve, reject) => {
    const t = db.transaction("kv", "readwrite");
    t.objectStore("kv").put(off, "off");
    t.oncomplete = resolve;
    t.onerror = () => reject(t.error);
  });
}
self.addEventListener("message", (event) => {
  if (event.data?.type === "volery-notification-kinds" && Array.isArray(event.data.off)) event.waitUntil(setKindsOff(event.data.off.map(String)));
});
/** What a device's notification is about, from its tag (a: approval, r: finished, else a problem). */
function kindOf(tag) {
  return tag.startsWith("a") ? "approval" : tag.startsWith("r") ? "finished" : "problem";
}

self.addEventListener("push", (event) => {
  event.waitUntil(
    (async () => {
      let n = {};
      try {
        n = event.data ? event.data.json() : {};
      } catch {
        return;
      }
      if ((await kindsOff()).includes(kindOf(String(n.tag || "")))) return;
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

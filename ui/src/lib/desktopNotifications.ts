// Notifications in the desktop app. A webview has no web push, but the app is
// connected while it's open, so it watches the same state the Inbox shows and
// raises a system notification when the window isn't the one in front.

import { isDesktop, nativeNotify } from "./desktop";
import { attention } from "./health";
import { openInApp } from "./notifications";
import { type State, endpointName, getState, liveDevices, pendingApprovals, subscribe } from "./store";

const KEY = "volery-desktop-notifications";

export function desktopNotificationsOn() {
  return localStorage.getItem(KEY) !== "off";
}

export function setDesktopNotifications(on: boolean) {
  if (on) localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, "off");
}

/** The kinds of notification, each of which can be turned off. */
export const NOTIFICATION_KINDS = [
  { id: "approval", label: "An agent needs your approval" },
  { id: "finished", label: "An agent finished replying" },
  { id: "problem", label: "A device is offline or a scheduled check found something" },
] as const;
export type NotificationKind = (typeof NOTIFICATION_KINDS)[number]["id"];

export function notificationKindOn(kind: NotificationKind) {
  return localStorage.getItem(`${KEY}:${kind}`) !== "off";
}

export function setNotificationKind(kind: NotificationKind, on: boolean) {
  if (on) localStorage.removeItem(`${KEY}:${kind}`);
  else localStorage.setItem(`${KEY}:${kind}`, "off");
  void shareKindsWithServiceWorker();
}

/** Web notifications arrive in the service worker, which can't read localStorage: tell it what's off. */
export async function shareKindsWithServiceWorker() {
  try {
    const reg = await navigator.serviceWorker?.getRegistration("/sw.js");
    const off = NOTIFICATION_KINDS.filter((k) => !notificationKindOn(k.id)).map((k) => k.id);
    (reg?.active ?? reg?.waiting)?.postMessage({ type: "volery-notification-kinds", off });
  } catch {
    // No service worker: nothing to tell.
  }
}

/** After connecting, devices report what was already going on: not news. */
const SETTLE_MS = 4000;

if (isDesktop) {
  Object.assign(window, { __voleryOpen: openInApp });
  let onlineSince: number | null = null;
  const asked = new Set<string>();
  let live: State["deviceLive"] = {};
  const checks = new Set<string>();
  const offline = new Set<string>();

  subscribe(() => {
    const s = getState();
    if (s.phase !== "member" || s.connection !== "online") {
      onlineSince = null;
      return;
    }
    onlineSince ??= Date.now();
    const tell = desktopNotificationsOn() && Date.now() - onlineSince > SETTLE_MS && !document.hasFocus();
    const path = (device: string, session: string) => (s.sessions[session]?.openedBy === "orchestrator" ? "/" : `/device/${device}/s/${session}`);

    for (const { session, item } of pendingApprovals(s)) {
      const id = `${session.id}:${item.requestId}`;
      if (asked.has(id)) continue;
      asked.add(id);
      if (tell && notificationKindOn("approval"))
        void nativeNotify(`${endpointName(s, session.device)} needs your approval`, session.title || item.tool, path(session.device, session.id));
    }

    // A device that has been gone for an hour (once per absence).
    for (const p of attention(
      s.info,
      s.online,
      liveDevices(s).map((d) => d.id),
    )) {
      if (!p.id.endsWith(":offline") || offline.has(p.device)) continue;
      offline.add(p.device);
      if (tell && notificationKindOn("problem")) void nativeNotify(`${endpointName(s, p.device)} is offline`, p.text, "/devices");
    }
    for (const d of s.online) offline.delete(d);

    // Scheduled checks that found something or didn't run.
    for (const [device, info] of Object.entries(s.info)) {
      for (const c of info.health?.checks ?? []) {
        const id = `${device}:${c.name}:${c.at}`;
        if (checks.has(id)) continue;
        checks.add(id);
        if (tell && notificationKindOn("problem"))
          void nativeNotify(`${endpointName(s, device)}: ${c.name}`, c.summary, c.session ? `/device/${device}/s/${c.session}` : `/device/${device}/settings`);
      }
    }

    for (const [device, sessions] of Object.entries(s.deviceLive)) {
      for (const [id, now] of Object.entries(sessions)) {
        const x = s.sessions[id];
        if (live[device]?.[id] !== "working" || now !== "idle" || !x || x.agent === "terminal" || x.openedBy === "orchestrator") continue;
        if (tell && notificationKindOn("finished")) void nativeNotify(`Finished on ${endpointName(s, device)}`, x.title || "An agent is waiting for your reply.", path(device, id));
      }
    }
    live = s.deviceLive;
  });
}

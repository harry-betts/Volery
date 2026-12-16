// Notifications in the desktop app. A webview has no web push, but the app is
// connected while it's open, so it watches the same state the Inbox shows and
// raises a system notification when the window isn't the one in front.

import { isDesktop, nativeNotify } from "./desktop";
import { openInApp } from "./notifications";
import { type State, endpointName, getState, pendingApprovals, subscribe } from "./store";

const KEY = "volery-desktop-notifications";

export function desktopNotificationsOn() {
  return localStorage.getItem(KEY) !== "off";
}

export function setDesktopNotifications(on: boolean) {
  if (on) localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, "off");
}

/** After connecting, devices report what was already going on: not news. */
const SETTLE_MS = 4000;

if (isDesktop) {
  Object.assign(window, { __voleryOpen: openInApp });
  let onlineSince: number | null = null;
  const asked = new Set<string>();
  let live: State["deviceLive"] = {};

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
      if (tell) void nativeNotify(`${endpointName(s, session.device)} needs your approval`, session.title || item.tool, path(session.device, session.id));
    }

    for (const [device, sessions] of Object.entries(s.deviceLive)) {
      for (const [id, now] of Object.entries(sessions)) {
        const x = s.sessions[id];
        if (live[device]?.[id] !== "working" || now !== "idle" || !x || x.agent === "terminal" || x.openedBy === "orchestrator") continue;
        if (tell) void nativeNotify(`Finished on ${endpointName(s, device)}`, x.title || "An agent is waiting for your reply.", path(device, id));
      }
    }
    live = s.deviceLive;
  });
}

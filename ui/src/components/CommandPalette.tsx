// ⌘K / Ctrl+K: jump anywhere or start something, from the keyboard.

import clsx from "clsx";
import { Inbox, LayoutGrid, ListTodo, MessageSquarePlus, Monitor, MessagesSquare, Plus, Search, Settings, Sparkles, SquareTerminal, SunMoon } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { newChatPath } from "../lib/ios";
import { setTheme, useTheme } from "../lib/theme";
import { type Item, type SessionState, getState, liveDevices, timeAgo, useStore } from "../lib/store";

type Cmd = { id: string; label: string; hint?: string; icon: typeof Inbox; run: () => void; keywords?: string; snippet?: string };

const NONE: never[] = [];

// Lower-cased message text, cached per item (items are replaced, not mutated, when they change).
const lowered = new WeakMap<Item, string>();
function lower(it: Item & { text: string }) {
  let t = lowered.get(it);
  if (t === undefined) {
    t = it.text.toLowerCase();
    lowered.set(it, t);
  }
  return t;
}

/** A short piece of `text` around the first of `words`, on one line. */
function snippet(text: string, low: string, words: string[]) {
  const at = Math.max(0, Math.min(...words.map((w) => low.indexOf(w)).filter((i) => i >= 0)));
  const from = Math.max(0, at - 30);
  const s = text
    .slice(from, from + 110)
    .replace(/\s+/g, " ")
    .trim();
  return `${from > 0 ? "…" : ""}${s}${from + 110 < text.length ? "…" : ""}`;
}

/** The newest message in a loaded chat (yours or the agent's) that has all the words. */
function findInMessages(x: SessionState, words: string[]): string | null {
  for (let i = x.items.length - 1; i >= 0; i--) {
    const it = x.items[i];
    if (it.kind !== "user" && it.kind !== "agent") continue;
    const low = lower(it);
    if (words.every((w) => low.includes(w))) return snippet(it.text, low, words);
  }
  return null;
}

/** `onAddDevice`: only for admin browsers (approving a device is a roster change only they can sign). */
export function CommandPalette({ onAddDevice, onToggleTheme }: { onAddDevice?: () => void; onToggleTheme: () => void }) {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState("");
  const [sel, setSel] = useState(0);
  const navigate = useNavigate();
  const input = useRef<HTMLInputElement>(null);
  const devices = useStore(liveDevices);
  // Only while open: nothing to sort on every update otherwise.
  const sessions = useStore((s) =>
    !open
      ? NONE
      : Object.values(s.sessions)
          .filter((x) => x.agent !== "terminal")
          .sort((a, b) => b.lastActivity - a.lastActivity)
          .slice(0, 200)
          .map((x) => ({ id: x.id, title: x.title, device: x.device, task: !!x.task, at: x.lastActivity })),
  );
  const [, , followsSystem] = useTheme();
  const names = useStore((s) => Object.fromEntries((s.roster?.endpoints ?? []).map((e) => [e.id, e.name])));

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setOpen((o) => !o);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  useEffect(() => {
    if (open) {
      setQ("");
      setSel(0);
      setTimeout(() => input.current?.focus(), 0);
    }
  }, [open]);

  const go = (path: string) => () => navigate(path);
  const commands = useMemo<Cmd[]>(() => {
    const base: Cmd[] = [
      { id: "inbox", label: "Inbox", icon: Inbox, run: go("/") },
      { id: "devices", label: "Devices", icon: LayoutGrid, run: go("/devices") },
      { id: "workspaces", label: "Workspaces", icon: LayoutGrid, run: go("/workspaces"), keywords: "code branch worktree board" },
      { id: "tasks", label: "Tasks", icon: ListTodo, run: go("/tasks") },
      { id: "new-task", label: "Ask all devices", icon: Sparkles, run: go("/tasks/new"), keywords: "orchestrate task fleet every machine" },
      { id: "settings", label: "Settings", icon: Settings, run: go("/settings"), keywords: "browsers recovery retention" },
      ...(onAddDevice ? [{ id: "add-device", label: "Add a device", icon: Plus, run: onAddDevice, keywords: "enrol join install" }] : []),
      { id: "theme", label: "Toggle light / dark theme", icon: SunMoon, run: onToggleTheme },
    ];
    if (!followsSystem) base.push({ id: "theme-system", label: "Use system theme", icon: SunMoon, run: () => setTheme(null), keywords: "theme auto" });
    for (const d of devices) {
      base.push({ id: `chat-${d.id}`, label: `New chat on ${d.name}`, icon: MessageSquarePlus, run: go(newChatPath(d.id)), keywords: "start agent" });
      if (getState().roster?.iAmAdmin)
        base.push({ id: `term-${d.id}`, label: `Terminal on ${d.name}`, icon: SquareTerminal, run: go(`/device/${d.id}/terminal`), keywords: "shell ssh console command line" });
      base.push({ id: `dev-${d.id}`, label: `${d.name} settings`, hint: "Device", icon: Monitor, run: go(`/device/${d.id}/settings`), keywords: "policy" });
    }
    for (const x of sessions) {
      base.push({
        id: `s-${x.id}`,
        label: x.title || "Untitled chat",
        hint: `${names[x.device] ?? "Device"} · ${timeAgo(x.at)}`,
        icon: x.task ? Sparkles : MessagesSquare,
        run: go(x.task ? `/tasks/${x.id}` : `/device/${x.device}/s/${x.id}`),
      });
    }
    return base;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [devices, sessions, names, followsSystem, onAddDevice]);

  const results = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    if (!words.length) return commands.slice(0, 30);
    const hits = commands.filter((c) => words.every((w) => `${c.label} ${c.hint ?? ""} ${c.keywords ?? ""}`.toLowerCase().includes(w)));
    // Then chats whose messages (those loaded in this browser) mention it.
    if (q.trim().length >= 2 && hits.length < 30) {
      const all = getState().sessions;
      const seen = new Set(hits.map((c) => c.id));
      for (const c of commands) {
        if (hits.length >= 30) break;
        if (!c.id.startsWith("s-") || seen.has(c.id)) continue;
        const x = all[c.id.slice(2)];
        const found = x && findInMessages(x, words);
        if (found) hits.push({ ...c, snippet: found });
      }
    }
    return hits.slice(0, 30);
  }, [q, commands]);

  if (!open) return null;
  const pick = (c: Cmd | undefined) => {
    if (!c) return;
    setOpen(false);
    c.run();
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/40 px-4 pt-[14vh] backdrop-blur-[2px] phone:px-3 phone:pt-[calc(env(safe-area-inset-top)+0.5rem)]"
      onMouseDown={() => setOpen(false)}
    >
      <div
        className="w-full max-w-xl overflow-hidden rounded-2xl border border-border bg-surface shadow-card"
        role="dialog"
        aria-label="Command palette"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-3 border-b border-border px-4">
          <Search className="size-[18px] shrink-0 text-muted" />
          <input
            ref={input}
            value={q}
            onChange={(e) => {
              setQ(e.target.value);
              setSel(0);
            }}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setSel((i) => Math.min(i + 1, results.length - 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setSel((i) => Math.max(i - 1, 0));
              } else if (e.key === "Enter") {
                e.preventDefault();
                pick(results[sel]);
              } else if (e.key === "Escape") {
                e.stopPropagation();
                setOpen(false);
              }
            }}
            placeholder="Search…"
            className="h-13 min-w-0 flex-1 bg-transparent py-3.5 text-[15.5px] text-fg outline-none placeholder:text-muted"
            aria-label="Search"
          />
          <kbd className="rounded border border-border px-1.5 text-[11.5px] text-muted phone:hidden">Esc</kbd>
          <button type="button" className="hidden h-11 text-[15px] text-accent phone:block" onClick={() => setOpen(false)}>
            Cancel
          </button>
        </div>
        <ul className="max-h-[52vh] overflow-y-auto p-2 phone:max-h-[calc(var(--app-h)-env(safe-area-inset-top)-5rem)]" role="listbox">
          {results.length === 0 && <li className="px-3 py-6 text-center text-[14px] text-muted">Nothing matches.</li>}
          {results.map((c, i) => (
            <li key={c.id} role="option" aria-selected={i === sel}>
              <button
                type="button"
                onMouseEnter={() => setSel(i)}
                onClick={() => pick(c)}
                className={clsx("flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-left text-[14.5px]", i === sel ? "bg-surface-3 text-fg" : "text-fg-soft")}
              >
                <c.icon className="size-[17px] shrink-0 text-muted" strokeWidth={1.8} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate">{c.label}</span>
                  {c.snippet && <span className="block truncate text-[13px] text-muted">{c.snippet}</span>}
                </span>
                {c.hint && <span className="hidden shrink-0 text-[12.5px] text-muted sm:inline">{c.hint}</span>}
              </button>
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

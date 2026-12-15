import clsx from "clsx";
import { Bird, FolderGit2, Inbox, LayoutGrid, ListTodo, Menu, Moon, Plus, Search, Settings, Sun, WifiOff, X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { NavLink, Outlet, useLocation } from "react-router";
import { isUnread, liveDevices, pendingApprovals, useStore } from "../lib/store";
import { useTheme } from "../lib/theme";
import { AddDevice } from "./AddDevice";
import { CommandPalette } from "./CommandPalette";
import { StatusDot } from "./ui";

const navClass = ({ isActive }: { isActive: boolean }) =>
  clsx(
    "flex h-9 items-center gap-3 rounded-lg px-2.5 text-[14px] transition-colors",
    isActive ? "bg-surface-3 font-medium text-fg" : "text-fg-soft hover:bg-surface-2 hover:text-fg",
  );

function Connection() {
  const c = useStore((s) => s.connection);
  const err = useStore((s) => s.connectionError);
  if (c === "online") return null;
  return (
    <div
      className={clsx("mx-3 mb-2 flex items-center gap-2 rounded-lg px-3 py-2 text-[12.5px]", c === "offline" ? "bg-danger-soft text-danger" : "bg-surface-2 text-muted")}
      title={err}
    >
      {c === "offline" ? <WifiOff className="size-3.5" /> : <span className="size-2 animate-pulse-dot rounded-full bg-accent" />}
      {c === "offline" ? "Offline, reconnecting…" : c === "syncing" ? "Decrypting history…" : "Connecting…"}
    </div>
  );
}

const openSearch = () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true }));

function Logo() {
  return (
    <div className="flex items-center gap-2.5">
      <div className="grid size-7 place-items-center rounded-lg bg-accent text-accent-fg">
        <Bird className="size-4" strokeWidth={2.2} />
      </div>
      <span className="text-[15px] font-semibold tracking-[-0.01em]">Volery</span>
    </div>
  );
}

export function Layout() {
  const [theme, toggleTheme] = useTheme();
  const devices = useStore(liveDevices);
  const online = useStore((s) => s.online);
  const approvals = useStore((s) => pendingApprovals(s).length);
  const unread = useStore((s) => Object.values(s.sessions).filter((x) => x.status === "idle" && x.agent !== "terminal" && isUnread(s, x)).length);
  const workingKey = useStore((s) =>
    Object.values(s.sessions)
      .filter((x) => x.status === "working")
      .map((x) => x.device)
      .sort()
      .join(","),
  );
  const working = new Set(workingKey.split(","));
  const tasks = useStore((s) => Object.values(s.sessions).filter((x) => x.task).length);
  const [adding, setAdding] = useState(false);
  // Approving a new device is a roster change only an admin browser can sign.
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const openAdd = useCallback(() => setAdding(true), []);
  // Narrow screens: the sidebar is a drawer behind the menu button.
  const [drawer, setDrawer] = useState(false);
  const location = useLocation();
  useEffect(() => setDrawer(false), [location.key]);
  useEffect(() => {
    if (!drawer) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setDrawer(false);
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [drawer]);

  // Something waiting shows in the tab title too.
  const waiting = approvals + unread;
  useEffect(() => {
    document.title = waiting > 0 ? `(${waiting}) Volery` : "Volery";
  }, [waiting]);

  return (
    <div className="flex h-dvh overflow-hidden">
      {drawer && <div className="fixed inset-0 z-30 bg-black/40 md:hidden" onClick={() => setDrawer(false)} aria-hidden />}
      <aside
        className={clsx(
          "flex w-64 shrink-0 flex-col border-r border-border bg-surface",
          "max-md:fixed max-md:inset-y-0 max-md:left-0 max-md:z-30 max-md:w-[min(18rem,85vw)] max-md:shadow-card max-md:transition-[transform,visibility] max-md:duration-200",
          !drawer && "max-md:invisible max-md:-translate-x-full",
        )}
        aria-label="Navigation"
      >
        <div className="flex h-14 items-center gap-2.5 px-4">
          <div className="flex-1">
            <Logo />
          </div>
          <button
            onClick={() => setDrawer(false)}
            className="grid size-9 place-items-center rounded-lg text-muted hover:bg-surface-2 hover:text-fg md:hidden"
            aria-label="Close menu"
          >
            <X className="size-5" />
          </button>
        </div>

        <button
          type="button"
          onClick={openSearch}
          className="mx-3 mb-1 flex h-9 items-center gap-2.5 rounded-lg border border-border bg-surface-2 px-2.5 text-[13.5px] text-muted hover:border-border-strong hover:text-fg-soft"
        >
          <Search className="size-4" />
          <span className="flex-1 text-left">Search</span>
          <kbd className="text-[11.5px] max-md:hidden">{navigator.platform.startsWith("Mac") ? "⌘K" : "Ctrl K"}</kbd>
        </button>
        <nav className="flex flex-col gap-0.5 px-3 py-2">
          <NavLink to="/" end className={navClass}>
            <Inbox className="size-[17px] shrink-0" strokeWidth={1.8} />
            <span className="flex-1">Inbox</span>
            {approvals > 0 && (
              <span className="rounded-full bg-warn-soft px-1.5 text-[12px] font-semibold tabular-nums text-warn" title="Waiting for approval">
                {approvals}
              </span>
            )}
            {unread > 0 && (
              <span className="rounded-full bg-accent-soft px-1.5 text-[12px] font-semibold tabular-nums text-accent" title="Unread replies">
                {unread}
              </span>
            )}
          </NavLink>
          <NavLink to="/workspaces" className={navClass}>
            <FolderGit2 className="size-[17px] shrink-0" strokeWidth={1.8} />
            <span className="flex-1">Workspaces</span>
          </NavLink>
          <NavLink to="/devices" className={navClass}>
            <LayoutGrid className="size-[17px] shrink-0" strokeWidth={1.8} />
            <span className="flex-1">Devices</span>
          </NavLink>
          <NavLink to="/tasks" className={navClass}>
            <ListTodo className="size-[17px] shrink-0" strokeWidth={1.8} />
            <span className="flex-1">Tasks</span>
            {tasks > 0 && <span className="text-[12px] tabular-nums text-muted">{tasks}</span>}
          </NavLink>
        </nav>

        <div className="mt-3 flex items-center px-5 pb-1.5">
          <span className="flex-1 text-[12px] font-medium uppercase tracking-[0.06em] text-muted">Devices</span>
          {admin && (
            <button
              onClick={() => setAdding(true)}
              className="grid size-6 place-items-center rounded-md text-muted hover:bg-surface-2 hover:text-fg"
              aria-label="Add device"
              title="Add device"
            >
              <Plus className="size-4" />
            </button>
          )}
        </div>
        <nav className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto px-3">
          {devices.length === 0 && <p className="px-2.5 py-1 text-[13px] text-muted">No devices yet.</p>}
          {devices.map((d) => (
            <NavLink key={d.id} to={`/device/${d.id}`} className={(a) => clsx(navClass(a), !online.has(d.id) && "opacity-70")}>
              <StatusDot online={online.has(d.id)} busy={working.has(d.id)} />
              <span className="flex-1 truncate">{d.name}</span>
            </NavLink>
          ))}
        </nav>

        <Connection />
        <div className="flex items-center gap-1 border-t border-border p-3">
          <NavLink to="/settings" className={(a) => clsx(navClass(a), "flex-1")}>
            <Settings className="size-[17px]" strokeWidth={1.8} />
            Settings
          </NavLink>
          <button
            onClick={toggleTheme}
            className="grid size-9 place-items-center rounded-lg text-fg-soft hover:bg-surface-2 hover:text-fg"
            aria-label={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
          >
            {theme === "dark" ? <Sun className="size-[17px]" /> : <Moon className="size-[17px]" />}
          </button>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-13 shrink-0 items-center gap-1 border-b border-border bg-surface px-2 md:hidden">
          <button
            onClick={() => setDrawer(true)}
            className="relative grid size-10 place-items-center rounded-lg text-fg-soft hover:bg-surface-2 hover:text-fg"
            aria-label="Open menu"
          >
            <Menu className="size-5" />
            {waiting > 0 && <span className={clsx("absolute right-2 top-2 size-2 rounded-full", approvals > 0 ? "bg-warn" : "bg-accent")} />}
          </button>
          <div className="flex-1 px-1">
            <Logo />
          </div>
          <button onClick={openSearch} className="grid size-10 place-items-center rounded-lg text-fg-soft hover:bg-surface-2 hover:text-fg" aria-label="Search">
            <Search className="size-5" />
          </button>
        </header>
        <div className="pt-2 empty:hidden md:hidden">
          <Connection />
        </div>
        <main className="min-h-0 min-w-0 flex-1 overflow-y-auto">
          <Outlet />
        </main>
      </div>
      {adding && admin && <AddDevice onClose={() => setAdding(false)} />}
      <CommandPalette onAddDevice={admin ? openAdd : undefined} onToggleTheme={toggleTheme} />
    </div>
  );
}

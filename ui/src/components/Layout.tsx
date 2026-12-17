import clsx from "clsx";
import {
  Bird,
  Download,
  FolderGit2,
  Inbox,
  LayoutGrid,
  ListTodo,
  Menu,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Search,
  Settings,
  SquarePen,
  Sun,
  WifiOff,
  X,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { NavLink, Outlet, useLocation, useNavigationType } from "react-router";
import { isUnread, liveDevices, pendingApprovals, useStore } from "../lib/store";
import { useCollapsed, useMinWidth } from "../lib/collapsed";
import { usePhone } from "../lib/ios";
import { useDesktopUpdate } from "../lib/desktopUpdate";
import { useTheme } from "../lib/theme";
import { AddDevice } from "./AddDevice";
import { CommandPalette } from "./CommandPalette";
import { useNewChat } from "./NewChat";
import { StatusDot } from "./ui";

const navClass = ({ isActive }: { isActive: boolean }) =>
  clsx(
    "flex h-9 items-center gap-3 rounded-lg px-2.5 text-[14px] transition-colors",
    isActive ? "bg-surface-3 font-medium text-fg" : "text-fg-soft hover:bg-surface-2 hover:text-fg",
  );

/** A square icon link of the collapsed sidebar. */
const railClass = ({ isActive }: { isActive: boolean }) =>
  clsx("relative grid size-9 shrink-0 place-items-center rounded-lg transition-colors", isActive ? "bg-surface-3 text-fg" : "text-fg-soft hover:bg-surface-2 hover:text-fg");

const iconButton = "grid size-9 shrink-0 place-items-center rounded-lg text-fg-soft hover:bg-surface-2 hover:text-fg";

function Dot({ tone }: { tone: "warn" | "accent" }) {
  return <span className={clsx("absolute right-1.5 top-1.5 size-2 rounded-full ring-2 ring-surface", tone === "warn" ? "bg-warn" : "bg-accent")} />;
}

function Connection({ mini }: { mini?: boolean }) {
  const c = useStore((s) => s.connection);
  const err = useStore((s) => s.connectionError);
  if (c === "online") return null;
  const text = c === "offline" ? "Can't reach the server. Retrying…" : c === "syncing" ? "Loading your chats…" : "Connecting…";
  if (mini)
    return (
      <div
        className={clsx("mx-auto mb-2 grid size-9 place-items-center rounded-lg", c === "offline" ? "bg-danger-soft text-danger" : "bg-surface-2 text-muted")}
        title={err ?? text}
      >
        {c === "offline" ? <WifiOff className="size-4" /> : <span className="size-2 animate-pulse-dot rounded-full bg-accent" />}
        <span className="sr-only">{text}</span>
      </div>
    );
  return (
    <div
      className={clsx("mx-3 mb-2 flex items-center gap-2 rounded-lg px-3 py-2 text-[12.5px]", c === "offline" ? "bg-danger-soft text-danger" : "bg-surface-2 text-muted")}
      title={err}
    >
      {c === "offline" ? <WifiOff className="size-3.5" /> : <span className="size-2 animate-pulse-dot rounded-full bg-accent" />}
      {c === "offline" ? "Can't reach the server. Retrying…" : c === "syncing" ? "Loading your chats…" : "Connecting…"}
    </div>
  );
}

/** Screens with the tab bar on a phone; anything deeper is pushed over them, with a back button. */
const TABS = [
  { to: "/", label: "Inbox", icon: Inbox },
  { to: "/devices", label: "Devices", icon: LayoutGrid },
  { to: "/tasks", label: "Tasks", icon: ListTodo },
  { to: "/workspaces", label: "Workspaces", icon: FolderGit2 },
  { to: "/settings", label: "Settings", icon: Settings },
];

function TabBar({ approvals, unread }: { approvals: number; unread: number }) {
  const badge = approvals || unread;
  return (
    <nav className="flex shrink-0 border-t border-border bg-surface/95 pb-[env(safe-area-inset-bottom)] backdrop-blur [html[data-keyboard]_&]:hidden" aria-label="Tabs">
      {TABS.map((t) => (
        <NavLink
          key={t.to}
          to={t.to}
          end={t.to === "/"}
          className={({ isActive }) =>
            clsx(
              "flex h-[54px] min-w-0 flex-1 flex-col items-center justify-center gap-[3px] text-[11px] font-medium transition-colors active:opacity-60",
              isActive ? "text-accent" : "text-muted",
            )
          }
        >
          <span className="relative">
            <t.icon className="size-[23px]" strokeWidth={1.8} />
            {t.to === "/" && badge > 0 && (
              <span
                className={clsx(
                  "absolute -top-1 left-3.5 min-w-[18px] rounded-full px-1 text-center text-[11px] font-semibold leading-[18px] tabular-nums ring-2 ring-surface",
                  approvals > 0 ? "bg-warn text-bg" : "bg-accent text-accent-fg",
                )}
                aria-label={approvals > 0 ? `${approvals} waiting for approval` : `${unread} unread`}
              >
                {badge}
              </span>
            )}
          </span>
          {t.label}
        </NavLink>
      ))}
    </nav>
  );
}

/** On a phone, a screen slides in from the right when opened and from the left on Back. */
function useSlide(ref: React.RefObject<HTMLElement | null>, on: boolean) {
  const location = useLocation();
  const type = useNavigationType();
  const prev = useRef(location.pathname);
  useEffect(() => {
    const from = prev.current;
    prev.current = location.pathname;
    const el = ref.current;
    const isTab = (p: string) => TABS.some((t) => t.to === p);
    // Switching tabs doesn't slide.
    if (from === location.pathname || (isTab(from) && isTab(location.pathname))) return;
    if (!on || !el || type === "REPLACE" || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const dx = type === "POP" ? -28 : 36;
    el.animate(
      [
        { transform: `translateX(${dx}px)`, opacity: 0.4 },
        { transform: "none", opacity: 1 },
      ],
      { duration: 220, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)" },
    );
  }, [location.pathname]); // eslint-disable-line react-hooks/exhaustive-deps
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
  // Wide screens: the sidebar can shrink to a column of icons.
  const wide = useMinWidth(768);
  const [collapsed, toggleCollapsed] = useCollapsed("nav");
  const mini = wide && collapsed;
  const location = useLocation();
  const phone = usePhone();
  const update = useDesktopUpdate();
  const [startChat, newChatDialog] = useNewChat();
  const mainRef = useRef<HTMLElement>(null);
  useSlide(mainRef, phone);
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

  if (phone) {
    const current = TABS.find((t) => t.to === location.pathname);
    return (
      <div className="flex h-dvh flex-col overflow-hidden pl-[env(safe-area-inset-left)] pr-[env(safe-area-inset-right)]">
        <div className="shrink-0 bg-surface pt-[env(safe-area-inset-top)]">
          {current && (
            <header className="flex h-[52px] items-center gap-1 border-b border-border pl-4 pr-1.5">
              <h1 className="min-w-0 flex-1 truncate text-[20px] font-semibold tracking-[-0.015em]">{current.label}</h1>
              <button onClick={openSearch} className="grid size-11 place-items-center rounded-full text-fg-soft active:bg-surface-2" aria-label="Search">
                <Search className="size-[21px]" />
              </button>
              <button onClick={startChat} className="grid size-11 place-items-center rounded-full text-accent active:bg-surface-2" aria-label="New chat">
                <SquarePen className="size-[21px]" />
              </button>
            </header>
          )}
        </div>
        <div className="pt-2 empty:hidden">
          <Connection />
        </div>
        <main ref={mainRef} className={clsx("min-h-0 min-w-0 flex-1 overflow-y-auto overscroll-contain", !current && "[&>div:not(.h-full)]:pb-[env(safe-area-inset-bottom)]")}>
          <Outlet />
        </main>
        {current && <TabBar approvals={approvals} unread={unread} />}
        {adding && admin && <AddDevice onClose={() => setAdding(false)} />}
        {newChatDialog}
        <CommandPalette onAddDevice={admin ? openAdd : undefined} onToggleTheme={toggleTheme} />
      </div>
    );
  }

  return (
    <div className="flex h-dvh overflow-hidden ios:pt-[env(safe-area-inset-top)]">
      {drawer && <div className="fixed inset-0 z-30 bg-black/40 md:hidden" onClick={() => setDrawer(false)} aria-hidden />}
      <aside
        className={clsx(
          "flex shrink-0 flex-col border-r border-border bg-surface",
          mini ? "w-14" : "w-64",
          "max-md:fixed max-md:inset-y-0 max-md:left-0 max-md:z-30 max-md:w-[min(18rem,85vw)] max-md:shadow-card max-md:transition-[transform,visibility] max-md:duration-200",
          !drawer && "max-md:invisible max-md:-translate-x-full",
        )}
        aria-label="Navigation"
      >
        {mini ? (
          <>
            <div className="flex h-14 shrink-0 items-center justify-center">
              <button onClick={toggleCollapsed} className={iconButton} aria-label="Expand sidebar" title="Expand sidebar">
                <PanelLeftOpen className="size-[18px]" />
              </button>
            </div>
            <div className="flex flex-col items-center gap-0.5 px-2.5">
              <button type="button" onClick={startChat} className={clsx(iconButton, "text-accent")} aria-label="New chat" title="New chat">
                <SquarePen className="size-[17px]" />
              </button>
              <button type="button" onClick={openSearch} className={iconButton} aria-label="Search" title="Search">
                <Search className="size-[17px]" />
              </button>
              <NavLink
                to="/"
                end
                className={railClass}
                title={`Inbox${approvals ? ` · ${approvals} waiting for approval` : ""}${unread ? ` · ${unread} unread` : ""}`}
                aria-label="Inbox"
              >
                <Inbox className="size-[17px]" strokeWidth={1.8} />
                {(approvals > 0 || unread > 0) && <Dot tone={approvals > 0 ? "warn" : "accent"} />}
              </NavLink>
              <NavLink to="/devices" className={railClass} title="Devices" aria-label="Devices">
                <LayoutGrid className="size-[17px]" strokeWidth={1.8} />
              </NavLink>
              <NavLink to="/tasks" className={railClass} title={`Tasks${tasks ? ` · ${tasks}` : ""}`} aria-label="Tasks">
                <ListTodo className="size-[17px]" strokeWidth={1.8} />
              </NavLink>
              <NavLink to="/workspaces" className={railClass} title="Workspaces" aria-label="Workspaces">
                <FolderGit2 className="size-[17px]" strokeWidth={1.8} />
              </NavLink>
            </div>
            <div className="mx-auto my-3 h-px w-6 bg-border" />
            <nav className="flex min-h-0 flex-1 flex-col items-center gap-0.5 overflow-y-auto px-2.5" aria-label="Devices">
              {devices.map((d) => (
                <NavLink
                  key={d.id}
                  to={`/device/${d.id}`}
                  className={(a) => clsx(railClass(a), "text-[13px] font-semibold", !online.has(d.id) && "opacity-70")}
                  title={`${d.name} · ${online.has(d.id) ? (working.has(d.id) ? "working" : "online") : "offline"}`}
                  aria-label={d.name}
                >
                  {d.name.trim().charAt(0).toUpperCase() || "?"}
                  <span className="absolute bottom-1 right-1">
                    <StatusDot online={online.has(d.id)} busy={working.has(d.id)} />
                  </span>
                </NavLink>
              ))}
              {admin && (
                <button onClick={() => setAdding(true)} className={clsx(iconButton, "text-muted")} aria-label="Add device" title="Add device">
                  <Plus className="size-4" />
                </button>
              )}
            </nav>
            <Connection mini />
            {update.version && (
              <NavLink to="/settings" className={clsx(iconButton, "mx-auto mb-2 text-accent")} title={`Version ${update.version} is available`} aria-label="Update available">
                <Download className="size-[17px]" />
              </NavLink>
            )}
            <div className="flex flex-col items-center gap-1 border-t border-border py-3">
              <NavLink to="/settings" className={railClass} title="Settings" aria-label="Settings">
                <Settings className="size-[17px]" strokeWidth={1.8} />
              </NavLink>
              <button
                onClick={toggleTheme}
                className={iconButton}
                aria-label={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
                title={theme === "dark" ? "Light theme" : "Dark theme"}
              >
                {theme === "dark" ? <Sun className="size-[17px]" /> : <Moon className="size-[17px]" />}
              </button>
            </div>
          </>
        ) : (
          <>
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
              <button onClick={toggleCollapsed} className={clsx(iconButton, "text-muted max-md:hidden")} aria-label="Collapse sidebar" title="Collapse sidebar">
                <PanelLeftClose className="size-[18px]" />
              </button>
            </div>

            <div className="mx-3 mb-1 flex gap-1.5">
              <button
                type="button"
                onClick={startChat}
                className="flex h-9 flex-1 items-center gap-2.5 rounded-lg bg-accent px-3 text-[14px] font-medium text-accent-fg transition-[filter] hover:brightness-110"
              >
                <SquarePen className="size-4" /> New chat
              </button>
              <button
                type="button"
                onClick={openSearch}
                className="flex h-9 items-center gap-2 rounded-lg border border-border bg-surface-2 px-2.5 text-[13px] text-muted hover:border-border-strong hover:text-fg-soft"
                title="Search"
                aria-label="Search"
              >
                <Search className="size-4" />
                <kbd className="text-[11.5px] max-md:hidden">{navigator.platform.startsWith("Mac") ? "⌘K" : "Ctrl K"}</kbd>
              </button>
            </div>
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
              <NavLink to="/devices" className={navClass}>
                <LayoutGrid className="size-[17px] shrink-0" strokeWidth={1.8} />
                <span className="flex-1">Devices</span>
              </NavLink>
              <NavLink to="/tasks" className={navClass}>
                <ListTodo className="size-[17px] shrink-0" strokeWidth={1.8} />
                <span className="flex-1">Tasks</span>
                {tasks > 0 && <span className="text-[12px] tabular-nums text-muted">{tasks}</span>}
              </NavLink>
              <NavLink to="/workspaces" className={navClass}>
                <FolderGit2 className="size-[17px] shrink-0" strokeWidth={1.8} />
                <span className="flex-1">Workspaces</span>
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
            {update.version && (
              <NavLink to="/settings" className="mx-3 mb-3 flex h-9 items-center gap-2.5 rounded-lg bg-accent-soft px-3 text-[13.5px] font-medium text-accent">
                <Download className="size-4" /> Update available
              </NavLink>
            )}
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
          </>
        )}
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
          <button onClick={startChat} className="grid size-10 place-items-center rounded-lg text-accent hover:bg-surface-2" aria-label="New chat">
            <SquarePen className="size-5" />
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
      {newChatDialog}
      <CommandPalette onAddDevice={admin ? openAdd : undefined} onToggleTheme={toggleTheme} />
    </div>
  );
}

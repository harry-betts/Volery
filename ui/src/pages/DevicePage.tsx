import { isDesktop, saveTextFile } from "../lib/desktop";
import type { AgentOption } from "../generated/AgentOption";
import { labelChoices, optionName, rank } from "../lib/agentOptions";
import clsx from "clsx";
import {
  ChevronRight,
  FileDiff,
  FolderOpen,
  GitBranch,
  List,
  MessageSquarePlus,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRight,
  Settings2,
  Sparkles,
  SquareTerminal,
  Trash2,
  X,
  Download,
  Eye,
  ScrollText,
  CalendarClock,
  Pencil,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Link, useLocation, useNavigate, useParams } from "react-router";
import type { Attachment } from "../generated/Attachment";
import { ChatChanges, ChatItems, Composer, KeepDraft, type Resend, sendPrompt, clearDraft, savedDraft } from "../components/Chat";
import { ChangesPanel, FolderPicker } from "../components/DeviceTools";
import { BackButton } from "../components/BackButton";
import { SignIn } from "../components/SignIn";
import { isIOS, isTouch, newChatPath, shareTextFile, usePhone } from "../lib/ios";
import { TerminalView } from "../components/TerminalView";
import { WorkspacePanel, useSessionWorkspace } from "../components/Workspace";
import { Badge, Button, Field, Modal, Spinner, StatusDot, inputClass } from "../components/ui";
import { core } from "../core";
import { type SessionState, forgetSession, isUnread, liveDevices, lastAgentText, markSeen, pendingApprovals, renameChat, timeAgo, toast, useStore } from "../lib/store";
import { useCollapsed } from "../lib/collapsed";
import { type AgentPicks, loadNewChatPrefs, saveNewChatPrefs } from "../lib/newChatPrefs";
import { DeviceSettings } from "./DeviceSettings";
import type { NewTaskSeed } from "./Tasks";
import { ReadOnlyToggle } from "../components/ReadOnlyToggle";
import { DeviceActivity } from "./DeviceActivity";

function agentName(info: { agents: { id: string; name: string }[] } | undefined, id: string) {
  return info?.agents.find((a) => a.id === id)?.name ?? (id === "mock" ? "Mock agent" : id || "Agent");
}

/** Confirms deleting a chat; a running one is ended first, so its agent stops too. */
function DeleteChat({ session, onClose }: { session: SessionState; onClose: () => void }) {
  const navigate = useNavigate();
  const { sid } = useParams();
  const [busy, setBusy] = useState(false);
  const running = session.status !== "ended";
  const remove = async () => {
    setBusy(true);
    try {
      // Queued for the device if it's offline: it stops the agent when it's back.
      if (running) await core.sendInSession(session.id, { type: "session_close" }).catch(() => {});
      await core.deleteSession(session.id);
      if (sid === session.id) navigate(`/device/${session.device}`);
      forgetSession(session.id);
      toast("Chat deleted.");
      onClose();
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), "error");
      setBusy(false);
    }
  };
  return (
    <Modal title={`Delete “${session.title || "Untitled"}”?`} onClose={() => !busy && onClose()}>
      <p className="text-[14.5px] leading-relaxed text-fg-soft">{running ? "This stops the agent. " : ""}The history is deleted for good.</p>
      <div className="mt-6 flex justify-end gap-2">
        <Button disabled={busy} onClick={onClose}>
          Cancel
        </Button>
        <Button variant="danger" disabled={busy} onClick={() => void remove()}>
          {busy ? <Spinner /> : running ? "End and delete" : "Delete chat"}
        </Button>
      </div>
    </Modal>
  );
}

/** A chat in a phone's list: title, time, and the last thing the agent said. */
function ChatRow({ x, device }: { x: SessionState; device: string }) {
  const unread = useStore((s) => isUnread(s, x));
  const waiting = useStore((s) => pendingApprovals(s).some((a) => a.session.id === x.id));
  const preview = waiting ? "Waiting for your approval" : x.status === "working" ? "Working…" : lastAgentText(x).replace(/\s+/g, " ").trim();
  return (
    <Link to={`/device/${device}/s/${x.id}`} className="flex items-start gap-3 px-4 py-3 transition-colors active:bg-surface-2">
      <span className="pt-[7px]">
        <StatusDot online={x.status !== "ended"} busy={x.status === "working"} />
      </span>
      <div className="min-w-0 flex-1 border-b border-border pb-3">
        <div className="flex items-baseline gap-2">
          <span className={clsx("min-w-0 flex-1 truncate text-[16px]", unread ? "font-semibold text-fg" : "font-medium text-fg")}>{x.title || "Untitled"}</span>
          <span className="shrink-0 text-[13px] tabular-nums text-muted">{timeAgo(x.lastActivity)}</span>
        </div>
        <div className="mt-0.5 flex items-center gap-2">
          <p className={clsx("line-clamp-2 min-w-0 flex-1 text-[14px] leading-snug", waiting ? "text-warn" : "text-muted")}>
            {x.task
              ? "Task orchestrator"
              : x.schedule
                ? "Scheduled check"
                : x.openedBy === "orchestrator"
                  ? `Part of a task${preview ? ` · ${preview}` : ""}`
                  : preview || (x.status === "ended" ? "Ended" : " ")}
          </p>
          {unread && <span className="size-2.5 shrink-0 rounded-full bg-accent" aria-label="Unread" />}
        </div>
      </div>
    </Link>
  );
}

/** A device's chats: a column on wide screens (`onCollapse` hides it), a drawer (`drawer`) on narrow ones. */
function SessionList({
  device,
  active,
  drawer,
  screen,
  onNavigate,
  onCollapse,
}: {
  device: string;
  active?: string;
  drawer?: boolean;
  /** The whole screen (phones), with "New chat" at the bottom, under the thumb. */
  screen?: boolean;
  onNavigate?: () => void;
  onCollapse?: () => void;
}) {
  const sessions = useStore((s) =>
    Object.values(s.sessions)
      // A task's chats (its orchestrator and the chats it started) live in the task, not here.
      .filter((x) => x.device === device && x.agent !== "terminal" && !x.task && !x.origin?.orchestrator_session)
      .sort((a, b) => b.lastActivity - a.lastActivity),
  );
  const more = useStore((s) => s.moreSessions);
  // Deleting history is for admins (the server enforces it too).
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const [deleting, setDeleting] = useState<SessionState | null>(null);
  return (
    <div
      className={
        screen
          ? "flex min-h-0 min-w-0 flex-1 flex-col-reverse"
          : drawer
            ? "flex h-full w-72 max-w-[85vw] flex-col border-r border-border bg-surface shadow-card"
            : "hidden w-64 shrink-0 flex-col border-r border-border lg:flex"
      }
    >
      <div className={clsx("flex gap-1.5 p-3", screen && "px-4 pb-[calc(env(safe-area-inset-bottom)+0.75rem)]")}>
        <Link
          to={newChatPath(device)}
          onClick={onNavigate}
          className={clsx(
            "flex flex-1 items-center justify-center gap-2 font-medium",
            screen ? "h-12 rounded-xl bg-accent text-[16px] text-accent-fg" : "h-9 rounded-lg border border-border bg-surface-2 text-[14px] text-fg hover:border-border-strong",
          )}
        >
          <MessageSquarePlus className="size-4" /> New chat
        </Link>
        {onCollapse && (
          <button
            type="button"
            onClick={onCollapse}
            className="grid size-9 shrink-0 place-items-center rounded-lg text-muted hover:bg-surface-2 hover:text-fg"
            aria-label="Hide chat list"
            title="Hide chat list"
          >
            <PanelLeftClose className="size-[18px]" />
          </button>
        )}
      </div>
      <div className={clsx("flex min-h-0 flex-1 flex-col overflow-y-auto", screen ? "pt-1" : "gap-0.5 px-2 pb-3")}>
        {sessions.length === 0 &&
          (screen ? (
            <div className="m-auto flex max-w-xs flex-col items-center px-6 py-10 text-center">
              <MessageSquarePlus className="size-8 text-muted" strokeWidth={1.5} />
              <p className="mt-3 text-[16px] font-medium">No chats on this device yet</p>
              <p className="mt-1 text-[14px] leading-relaxed text-muted">Start one below. It keeps running here even when you close the app.</p>
            </div>
          ) : (
            <p className="px-2 py-1 text-[13px] text-muted">No chats yet.</p>
          ))}
        {sessions.map((x) =>
          screen ? (
            <ChatRow key={x.id} x={x} device={device} />
          ) : (
            <div key={x.id} className="group relative">
              <Link
                to={`/device/${device}/s/${x.id}`}
                onClick={onNavigate}
                className={clsx(
                  "block rounded-lg px-2.5 py-2 text-[13.5px] transition-colors",
                  admin && "pr-9",
                  x.id === active ? "bg-surface-3 text-fg" : "text-fg-soft hover:bg-surface-2",
                )}
              >
                <div className="flex items-center gap-2">
                  <StatusDot online={x.status !== "ended"} busy={x.status === "working"} />
                  <span className="min-w-0 flex-1 truncate">{x.title || "Untitled"}</span>
                </div>
                {(x.openedBy === "orchestrator" || x.task) && (
                  <div className="mt-0.5 flex items-center gap-1 pl-[18px] text-[12px] text-muted">
                    {x.schedule ? <CalendarClock className="size-3" /> : <Sparkles className="size-3" />}{" "}
                    {x.task ? "Task orchestrator" : x.schedule ? "Scheduled check" : "Part of a task"}
                  </div>
                )}
              </Link>
              {/* Touch screens delete from the chat itself (no hover to reveal this). */}
              {admin && !isTouch && (
                <button
                  type="button"
                  onClick={() => setDeleting(x)}
                  className="absolute right-1 top-1 grid size-7 place-items-center rounded-md text-muted opacity-0 transition-opacity hover:bg-danger-soft hover:text-danger focus-visible:opacity-100 group-hover:opacity-100"
                  aria-label={`Delete ${x.title || "Untitled"}`}
                  title="Delete chat"
                >
                  <Trash2 className="size-3.5" />
                </button>
              )}
            </div>
          ),
        )}
        {more && (
          <Button size="sm" variant="ghost" onClick={() => void core.moreSessions().catch((e) => toast(String(e), "error"))}>
            Load older chats
          </Button>
        )}
      </div>
      {deleting && <DeleteChat session={deleting} onClose={() => setDeleting(null)} />}
    </div>
  );
}

function ChatsDrawer({ device, active, onClose }: { device: string; active?: string; onClose: () => void }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="fixed inset-0 z-40 flex lg:hidden" role="dialog" aria-modal="true" aria-label="Chats on this device">
      <SessionList device={device} active={active} drawer onNavigate={onClose} />
      <button type="button" className="flex-1 bg-black/40" aria-label="Close chats" onClick={onClose} />
    </div>
  );
}

/** A link to a chat this browser doesn't know (yet): load more of the list, or say it's gone. */
function MissingChat({ device }: { device: string }) {
  const connection = useStore((s) => s.connection);
  const more = useStore((s) => s.moreSessions);
  const [settling, setSettling] = useState(true);
  const [pages, setPages] = useState(0);
  const busy = useRef(false);
  // The chat list arrives just after connecting: give it a moment.
  useEffect(() => {
    const t = setTimeout(() => setSettling(false), 2500);
    return () => clearTimeout(t);
  }, []);
  // An older chat: fetch older pages of the list until it shows up (it's then rendered instead of this).
  useEffect(() => {
    if (connection !== "online" || !more || busy.current || pages >= 20) return;
    busy.current = true;
    void core
      .moreSessions()
      .catch(() => {})
      .finally(() => {
        busy.current = false;
        setPages((n) => n + 1);
      });
  }, [connection, more, pages]);
  const loading = connection === "connecting" || connection === "syncing" || settling || (more && pages < 20);
  return (
    <div className="flex min-w-0 flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
      {connection === "offline" ? (
        <p className="text-[15px] text-muted">Not connected to the server.</p>
      ) : loading ? (
        <>
          <Spinner />
          <p className="text-[15px] text-muted">Loading chat…</p>
        </>
      ) : (
        <>
          <p className="text-[16px] font-medium text-fg">This chat no longer exists.</p>
          <Link to={newChatPath(device)} className="mt-2 text-[14px] font-medium text-accent hover:underline">
            Start a new chat
          </Link>
        </>
      )}
    </div>
  );
}

/** A setting as one line on a phone: the name on the left, the value on the right. */
function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <label className="flex min-h-[50px] items-center gap-3 border-border px-4 [&+&]:border-t">
      <span className="shrink-0 text-[15.5px] text-fg">{label}</span>
      <span className="flex min-w-0 flex-1 items-center justify-end gap-1">{children}</span>
    </label>
  );
}
const rowControl = "h-[50px] min-w-0 flex-1 truncate bg-transparent text-right text-[15.5px] text-muted outline-none [text-align-last:right] placeholder:text-muted/70";

/** What a new chat can start from (from "Start a new chat" links on ended chats). */
export type NewChatSeed = { agent?: string; cwd?: string; text?: string; readOnly?: boolean };
// Images to carry into the next new chat: too big for the history entry, so kept here.
let seedImages: Attachment[] = [];

const draftReadOnly = new Map<string, boolean>();

/** How long to wait for an agent's models after asking the device to read them. */
const PROBE_WAIT_MS = 30_000;

/** The "all devices" choice in the device switcher. */
const ALL = "*all*";

function NewChat({ device }: { device: string }) {
  const info = useStore((s) => s.info[device]);
  const online = useStore((s) => s.online.has(device));
  const name = useStore((s) => s.roster?.endpoints.find((e) => e.id === device)?.name ?? "this device");
  const location = useLocation();
  // Read once: the history entry keeps it, and Back or a reload would fill the box
  // again with a message that was already sent.
  const [seed] = useState(() => (location.state as NewChatSeed | null) ?? {});
  const [fill] = useState<{ text: string; images?: Attachment[]; n: number } | null>(() => {
    const images = seedImages;
    seedImages = [];
    return seed.text || images.length ? { text: seed.text ?? "", images, n: 0 } : null;
  });
  // What's typed, to carry over when switching to another device or to all of them.
  const draft = useRef(seed.text || savedDraft(`new:${device}`));
  const devices = useStore(liveDevices);
  const switchTo = (to: string) => {
    clearDraft(`new:${device}`);
    draftReadOnly.delete(device);
    if (to === ALL) navigate("/tasks/new", { state: { text: draft.current, readOnly } satisfies NewTaskSeed });
    else navigate(newChatPath(to), { state: { text: draft.current, readOnly } satisfies NewChatSeed });
  };
  // Starts as the last chat on this device was started.
  const [last] = useState(() => loadNewChatPrefs(device));
  const [agent, setAgent] = useState(seed.agent ?? last.agent);
  const [cwd, setCwd] = useState(seed.cwd ?? "");
  const [branch, setBranch] = useState("");
  // Kept with the unsent text, so coming back to it doesn't switch Read-only off.
  const [readOnlyChosen, setReadOnly] = useState(seed.readOnly ?? draftReadOnly.get(device) ?? false);
  useEffect(() => {
    draftReadOnly.set(device, readOnlyChosen);
  }, [device, readOnlyChosen]);
  // An older voleryd ignores the flag, so it isn't offered there, and a chat that was
  // set to read-only is held back rather than sent without it.
  const canReadOnly = !info || !!info.capabilities?.includes("read_only");
  const readOnly = readOnlyChosen;
  // Updated, but still running the previous version's chats: it finishes once no terminal or chat is busy.
  const finishingUpdate = !!info?.capabilities?.includes("chats_outdated");
  const noReadOnly = finishingUpdate
    ? `${name} is finishing an update and can't hold a chat to read-only until then. That happens when nothing there is running; Device settings can do it now (it closes open terminals).`
    : `${name} can't hold a chat to read-only: its Volery is too old. Update it.`;
  const [picking, setPicking] = useState(false);
  const navigate = useNavigate();
  const phone = usePhone();
  useEffect(() => {
    if (location.state) navigate(location.pathname, { replace: true, state: null });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const agents = info?.agents ?? [];
  // A choice the device doesn't offer (any more) falls back to its first agent.
  const chosen = agents.some((a) => a.id === agent) ? agent : (agents[0]?.id ?? "");
  const current = agents.find((a) => a.id === chosen);
  // Only what the person changed, per agent; everything else stays at the agent's default.
  const [picks, setPicks] = useState<Record<string, AgentPicks>>(last.byAgent);
  const { picked = {}, mode = "" } = picks[chosen] ?? {};
  const pick = (change: (p: AgentPicks) => AgentPicks) => setPicks((all) => ({ ...all, [chosen]: change(all[chosen] ?? { picked: {}, mode: "" }) }));
  const [signingIn, setSigningIn] = useState(false);
  // Reading an agent's models: which agents were asked, and how it went.
  const probed = useRef(new Set<string>());
  const [probe, setProbe] = useState<Record<string, "pending" | "failed" | "done">>({});
  const [probeRun, setProbeRun] = useState(0);
  const timers = useRef<number[]>([]);
  useEffect(() => () => timers.current.forEach(clearTimeout), []);
  // The device learns an agent's models the first time (no prompt, nothing spent).
  useEffect(() => {
    if (
      !online ||
      !current ||
      (current.options.length && current.options.every((o) => o.default)) ||
      (!current.options.length && current.default_mode) ||
      current.signed_in === false ||
      current.id === "volery-orchestrator"
    )
      return;
    const id = current.id;
    if (probed.current.has(id)) return;
    probed.current.add(id);
    setProbe((p) => ({ ...p, [id]: "pending" }));
    core.rpc(device, "agents.probe", { agent: id }).then(
      // The answer comes as updated device info; stop waiting after a while.
      () => timers.current.push(window.setTimeout(() => setProbe((p) => (p[id] === "pending" ? { ...p, [id]: "failed" } : p)), PROBE_WAIT_MS)),
      () => setProbe((p) => ({ ...p, [id]: "failed" })),
    );
  }, [online, current, device, probeRun]);
  // The device reported what the agent offers (maybe no model choice at all): done waiting.
  const reported = !!current && (current.options.length > 0 || current.models.length > 0 || current.modes.length > 0);
  useEffect(() => {
    if (current && reported && probe[current.id] && probe[current.id] !== "done") setProbe((p) => ({ ...p, [current.id]: "done" }));
  }, [current, reported, probe]);
  const probeAgain = () => {
    if (!current) return;
    probed.current.delete(current.id);
    setProbeRun((n) => n + 1);
  };
  const settings: AgentOption[] = current?.options.length
    ? // Mode has its own picker below.
      current.options.filter((o) => o.category !== "mode").sort((a, b) => rank(a) - rank(b))
    : current?.models.length && current.model_option
      ? [{ id: current.model_option, name: "Model", category: "model", choices: current.models, default: current.default_model }]
      : [];
  const hasModel = settings.some((o) => o.category === "model" || o.id === "model");
  const probeState = current && !hasModel ? probe[current.id] : undefined;
  /** A choice still offered by the agent (an earlier pick may no longer be). */
  const pickedFor = (o: AgentOption) => {
    const v = picked[o.id];
    return v && o.choices.some((c) => c.id === v) ? v : undefined;
  };
  // Agent, model and folder are always shown; everything else waits behind "More options".
  const modelOptions = settings.filter((o) => rank(o) === 0);
  const extra = settings.filter((o) => rank(o) > 0);
  const [more, setMore] = useState(false);
  const hasMode = !!current && current.modes.length > 1;
  const optionLabel = (o: AgentOption, v: string) => labelChoices(o.choices, o.default, v).find((c) => c.id === v)?.label ?? v;
  /** Hidden settings that aren't at their default, so a closed "More options" still says what's set. */
  const changed = [
    ...extra.flatMap((o) => {
      const v = pickedFor(o);
      return v && v !== o.default ? [`${optionName(o.id, o.name, current?.id)}: ${optionLabel(o, v)}`] : [];
    }),
    ...(hasMode && mode && mode !== current?.default_mode && current?.modes.some((m) => m.id === mode)
      ? [`Mode: ${labelChoices(current.modes, current.default_mode, mode).find((m) => m.id === mode)?.label ?? mode}`]
      : []),
    ...(branch.trim() ? [`Branch: ${branch.trim()}`] : []),
  ];
  const F = phone ? Row : Field;
  const control = phone ? rowControl : inputClass;
  const optionField = (o: AgentOption) => (
    <F key={o.id} label={optionName(o.id, o.name, current?.id)}>
      <select className={control} value={pickedFor(o) ?? o.default ?? ""} onChange={(e) => pick((p) => ({ ...p, picked: { ...p.picked, [o.id]: e.target.value } }))}>
        {!o.default && <option value="">Agent decides</option>}
        {labelChoices(o.choices, o.default, pickedFor(o) ?? o.default).map((c) => (
          <option key={c.id} value={c.id} title={c.description ?? undefined}>
            {c.label}
          </option>
        ))}
      </select>
    </F>
  );
  const section = "rounded-xl border border-border bg-surface p-5 phone:p-0";
  const grid = "grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 phone:gap-0";
  const folderField = phone ? (
    <Row label="Folder">
      <input className={rowControl} value={cwd} onChange={(e) => setCwd(e.target.value)} placeholder="Home folder" spellCheck={false} autoCapitalize="off" autoCorrect="off" />
      <button
        type="button"
        disabled={!online}
        onClick={(e) => {
          e.preventDefault();
          setPicking(true);
        }}
        className="-mr-2 grid size-11 shrink-0 place-items-center rounded-full text-accent disabled:text-muted"
        aria-label="Browse folders on the device"
      >
        <FolderOpen className="size-5" />
      </button>
    </Row>
  ) : (
    <Field label="Folder">
      <div className="flex gap-2">
        <input className={inputClass} value={cwd} onChange={(e) => setCwd(e.target.value)} placeholder="Home folder" spellCheck={false} />
        <Button
          disabled={!online}
          onClick={() => setPicking(true)}
          title={online ? "Browse folders on the device" : "The device is offline"}
          aria-label="Browse folders on the device"
        >
          <FolderOpen className="size-4" />
        </Button>
      </div>
    </Field>
  );
  const branchField = phone ? (
    <Row label="New branch">
      <input className={rowControl} value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="Optional" spellCheck={false} autoCapitalize="off" autoCorrect="off" />
    </Row>
  ) : (
    <Field label="New branch (optional)">
      <div className="relative">
        <GitBranch className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" />
        <input className={clsx(inputClass, "pl-9")} value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="e.g. fix/login-timeout" spellCheck={false} />
      </div>
    </Field>
  );

  return (
    <div className="flex h-full min-w-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-3xl px-4 pb-6 pt-10 text-center sm:px-6 sm:pt-14 xl:max-w-4xl 2xl:pt-24 phone:pt-1">
          <h2 className="text-[22px] font-semibold tracking-[-0.01em] phone:hidden">
            {devices.length > 1 ? (
              <>
                Ask{" "}
                <select
                  className="cursor-pointer rounded-lg bg-transparent px-1 text-accent underline decoration-accent/40 underline-offset-4 outline-none hover:decoration-accent focus-visible:ring-2 focus-visible:ring-accent/40"
                  value={device}
                  onChange={(e) => switchTo(e.target.value)}
                  aria-label="Device"
                  // As wide as the name (plus the arrow), so the heading reads as one line.
                  style={{ width: `calc(${name.length}ch + 2rem)` }}
                >
                  {devices.map((d) => (
                    <option key={d.id} value={d.id}>
                      {d.name}
                    </option>
                  ))}
                  <option value={ALL}>all devices</option>
                </select>
              </>
            ) : (
              <>Ask {name}</>
            )}
          </h2>
          {(!online || !agents.length) && (
            <p className="mx-auto mt-2 max-w-lg text-[15px] leading-relaxed text-muted">
              {!online ? "This device is offline. Your message will wait for it." : "No agents found. Copy an install command from Device settings and run it in the terminal."}
            </p>
          )}
          {current?.signed_in === false && (
            <div className="mt-6 flex items-center gap-3 rounded-xl border border-warn/40 bg-warn-soft px-4 py-3 text-left text-[14px]">
              <span className="flex-1 text-fg-soft">
                {current.name} isn't signed in on {name}.{!admin && " Ask an admin to sign it in."}
              </span>
              {admin && current.can_sign_in && online && (
                <Button size="sm" variant="primary" onClick={() => setSigningIn(true)}>
                  Sign in
                </Button>
              )}
            </div>
          )}
          {signingIn && current && <SignIn device={device} agent={current.id} onClose={() => setSigningIn(false)} />}
          {agents.length > 0 && (
            <div className="mt-8 flex flex-col gap-4 text-left phone:mt-3">
              <section className={section}>
                <div className={grid}>
                  {phone && devices.length > 1 && (
                    <Row label="Device">
                      <select className={rowControl} value={device} onChange={(e) => switchTo(e.target.value)}>
                        {devices.map((d) => (
                          <option key={d.id} value={d.id}>
                            {d.name}
                          </option>
                        ))}
                        <option value={ALL}>All devices</option>
                      </select>
                    </Row>
                  )}
                  <F label="Agent">
                    <select className={control} value={chosen} onChange={(e) => setAgent(e.target.value)}>
                      {agents.map((a) => (
                        <option key={a.id} value={a.id}>
                          {a.name}
                        </option>
                      ))}
                    </select>
                  </F>
                  {!hasModel && (current?.signed_in === false || current?.id === "volery-orchestrator" || probeState === "pending") && (
                    <F label="Model">
                      <select className={control} disabled>
                        <option>
                          {current?.signed_in === false
                            ? admin
                              ? "Sign in first"
                              : "Not signed in"
                            : current?.id === "volery-orchestrator"
                              ? "Set in device settings"
                              : "Loading models…"}
                        </option>
                      </select>
                    </F>
                  )}
                  {!hasModel && probeState === "failed" && current?.signed_in !== false && (
                    <F label="Model">
                      <div className="flex h-10 items-center gap-2 text-[14px] text-fg-soft">
                        The agent's usual model
                        {online && (
                          <button type="button" className="text-[13px] text-muted underline-offset-2 hover:text-fg hover:underline" onClick={probeAgain}>
                            Check again
                          </button>
                        )}
                      </div>
                    </F>
                  )}
                  {modelOptions.map(optionField)}
                  {folderField}
                  {more && extra.filter((o) => rank(o) === 1).map(optionField)}
                  {more && hasMode && current && !readOnly && (
                    <F label="Mode">
                      <select className={control} value={mode || current.default_mode || ""} onChange={(e) => pick((p) => ({ ...p, mode: e.target.value }))}>
                        {!current.default_mode && <option value="">Agent decides</option>}
                        {labelChoices(current.modes, current.default_mode, mode || current.default_mode).map((m) => (
                          <option key={m.id} value={m.id} title={m.description ?? undefined}>
                            {m.label}
                          </option>
                        ))}
                      </select>
                    </F>
                  )}
                  {more && extra.filter((o) => rank(o) > 1).map(optionField)}
                  {more && branchField}
                </div>
                <ReadOnlyToggle
                  on={readOnly}
                  onChange={setReadOnly}
                  row={phone}
                  unavailable={canReadOnly ? undefined : readOnly ? `${noReadOnly} Switch it off to send, or try again later.` : noReadOnly}
                />
                <button
                  type="button"
                  aria-expanded={more}
                  className="mt-4 flex items-center gap-1 text-[13.5px] text-muted hover:text-fg phone:mt-0 phone:min-h-12 phone:w-full phone:border-t phone:border-border phone:px-4 phone:text-[14.5px] phone:text-accent"
                  onClick={() => setMore(!more)}
                >
                  <ChevronRight className={clsx("size-4 shrink-0 transition-transform", more && "rotate-90")} />
                  <span className="truncate">{more ? "Fewer options" : changed.length ? `More options · ${changed.join(", ")}` : "More options"}</span>
                </button>
              </section>
            </div>
          )}
          {picking && (
            <FolderPicker
              device={device}
              start={cwd}
              onClose={() => setPicking(false)}
              onPick={(p) => {
                setCwd(p);
                setPicking(false);
              }}
            />
          )}
        </div>
      </div>
      <div className="shrink-0 px-4 pb-4 sm:px-6 sm:pb-6 phone:px-2.5 phone:pb-[calc(env(safe-area-inset-bottom)+0.5rem)] [html[data-keyboard]_&]:pb-2">
        <div className="mx-auto max-w-3xl xl:max-w-4xl">
          <Composer
            autoFocus={!phone}
            allowImages
            draftKey={`new:${device}`}
            fill={fill}
            onDraft={(t) => (draft.current = t)}
            disabled={!chosen}
            placeholder={chosen ? `Ask ${agentName(info, chosen)} on ${name}…` : "No agent available"}
            onSend={async (text, images) => {
              // Not signed in: sign in first; the message stays in the box. (Only admin
              // browsers can run a sign-in; a member's message goes, and the agent says why it can't answer.)
              if (current?.signed_in === false && current.can_sign_in && online && admin) {
                setSigningIn(true);
                throw new KeepDraft();
              }
              if (readOnly && !canReadOnly) throw new Error(`${noReadOnly} Switch Read-only off to send, or try again later.`);
              const b = branch.trim();
              const { session } = await core.openSession({
                device,
                agent: chosen,
                cwd: cwd.trim(),
                // With images, the chat opens without a prompt and the first message follows with them.
                title: images.length ? text.split("\n")[0].slice(0, 80) || "Images" : null,
                prompt: images.length ? "" : text,
                workspace: b ? { id: "", branch: b } : null,
                readOnly,
                start: (() => {
                  const config = settings.flatMap((o): [string, string][] => {
                    const v = pickedFor(o);
                    return v && v !== o.default ? [[o.id, v]] : [];
                  });
                  const m = !readOnly && mode && mode !== current?.default_mode && current?.modes.some((x) => x.id === mode) ? mode : null;
                  return m || config.length ? { mode: m, config } : null;
                })(),
              });
              draftReadOnly.delete(device);
              saveNewChatPrefs(device, chosen, {
                // A choice that's the default now isn't kept, so it follows the agent if its default changes.
                picked: Object.fromEntries(Object.entries(picked).filter(([id, v]) => settings.find((o) => o.id === id)?.default !== v)),
                mode: mode === current?.default_mode ? "" : mode,
              });
              if (images.length) {
                // The chat is open either way; a message that doesn't go shows there as not sent, to retry.
                await sendPrompt(session, { type: "prompt", text, images }).catch((e) =>
                  toast(`The chat started, but the first message didn't send: ${e instanceof Error ? e.message : String(e)}`, "error"),
                );
              }
              // On a phone, Back from the chat goes to the device's chats, not this form.
              navigate(`/device/${device}/s/${session}`, { replace: phone });
            }}
          />
        </div>
      </div>
    </div>
  );
}

/** Downloads the chat's messages (as far as they're loaded) as a Markdown file. */
function saveChat(session: SessionState, who: string) {
  const parts = [`# ${session.title || "Chat"}`, `${who}${session.cwd ? ` · ${session.cwd}` : ""}`];
  if ((session.oldest ?? 0) > 0) parts.push("_Earlier messages weren't loaded and aren't in this file. Scroll to the top of the chat first to include them._");
  for (const it of session.items) {
    if (it.kind === "user") parts.push(`## You\n\n${it.text}`);
    else if (it.kind === "agent") parts.push(`## Agent\n\n${it.text}`);
    else if (it.kind === "tool") parts.push(`> ${it.title} (${it.status})`);
  }
  const text = parts.join("\n\n") + "\n";
  const file = `${
    (session.title || "chat")
      .replace(/[^\p{L}\p{N} _-]+/gu, "")
      .trim()
      .slice(0, 60) || "chat"
  }.md`;
  if (isIOS) return void shareTextFile(file, text).catch((e) => toast(`Couldn't share the file: ${String(e)}`, "error"));
  if (isDesktop) return void saveTextFile(file, text).catch((e) => toast(`Couldn't save the file: ${String(e)}`, "error"));
  const url = URL.createObjectURL(new Blob([text], { type: "text/markdown" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = file;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** A chat's name: click to rename it (in all your browsers). Empty goes back to the automatic name. */
function ChatName({ session }: { session: SessionState }) {
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState("");
  const cancelled = useRef(false);
  const done = () => {
    setEditing(false);
    if (!cancelled.current && text.trim() !== session.title) renameChat(session.id, text);
  };
  if (editing)
    return (
      <input
        autoFocus
        aria-label="Chat name"
        className="h-8 min-w-0 flex-1 rounded-md border border-border-strong bg-surface-2 px-2 text-[15px] font-semibold outline-none focus:border-accent"
        value={text}
        maxLength={120}
        placeholder={session.autoTitle || "Chat"}
        onChange={(e) => setText(e.target.value)}
        onFocus={(e) => e.target.select()}
        onBlur={done}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          else if (e.key === "Escape") {
            cancelled.current = true;
            e.currentTarget.blur();
          }
        }}
      />
    );
  return (
    <button
      type="button"
      className="group flex min-w-0 items-center gap-1.5 rounded-md text-left hover:text-accent"
      title="Rename this chat"
      onClick={() => {
        cancelled.current = false;
        setText(session.title);
        setEditing(true);
      }}
    >
      <span className="truncate">{session.title || "Chat"}</span>
      <Pencil className="size-3.5 shrink-0 text-muted opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100 phone:opacity-60" />
    </button>
  );
}

export function SessionView({ session, compactHeader, embedded }: { session: SessionState; compactHeader?: boolean; embedded?: boolean }) {
  const info = useStore((s) => s.info[session.device]);
  const deviceName = useStore((s) => s.roster?.endpoints.find((e) => e.id === session.device)?.name ?? "device");
  const stick = useRef(true);
  const scroller = useRef<HTMLDivElement>(null);
  const agentInfo = useStore((st) => st.info[session.device]?.agents.find((a) => a.id === session.agent));
  const name = agentName(info, session.agent);
  const online = useStore((s) => s.online.has(session.device));
  const [changes, setChanges] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [ending, setEnding] = useState(false);
  const [fill, setFill] = useState<{ text: string; images?: Attachment[]; n: number } | null>(null);
  // Coding sessions work in a workspace: review, run and git live in a side panel.
  const [ws, refreshWs] = useSessionWorkspace(session.device, session.id, online && !embedded, session.items.length);
  const [panel, setPanel] = useState(() => window.matchMedia("(min-width: 1280px)").matches);
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const navigate = useNavigate();
  const phone = usePhone();

  // History is fetched when a chat is first opened, not at sign-in.
  useEffect(() => {
    if (!session.loaded) void core.loadHistory(session.id).catch((e) => toast(String(e instanceof Error ? e.message : e), "error"));
  }, [session.id, session.loaded]);

  // Keep the newest message in view. Only this scroller moves: scrollIntoView
  // would also scroll the page around an embedded chat (task lanes).
  useEffect(() => {
    const el = scroller.current;
    if (stick.current && el) el.scrollTop = el.scrollHeight;
  }, [session.items, session.live]);
  // Messages finish laying out after they arrive (markdown, highlighting, images):
  // while following the chat, stay at the bottom as they grow.
  useEffect(() => {
    const el = scroller.current;
    const content = el?.firstElementChild;
    if (!el || !content) return;
    const ro = new ResizeObserver(() => {
      if (stick.current) el.scrollTop = el.scrollHeight;
    });
    ro.observe(content);
    return () => ro.disconnect();
  }, []);

  // Viewing a chat reads it, including when coming back to this tab.
  useEffect(() => {
    const seen = () => document.visibilityState === "visible" && markSeen(session.id, session.lastActivity);
    seen();
    document.addEventListener("visibilitychange", seen);
    return () => document.removeEventListener("visibilitychange", seen);
  }, [session.id, session.lastActivity]);

  const ended = session.status === "ended";
  // A task's orchestrator chat: starting over means a new task, not a plain chat with the orchestrator.
  const task = session.task;
  /** A new chat on this device, in the same folder with the same agent (or a new task like this one). */
  const newChatHere = (text?: string, images?: Attachment[]) => {
    if (task) {
      navigate("/tasks/new", { state: { text, devices: task.devices.map((d) => d.id), host: session.device, readOnly: session.readOnly || task.read_only } satisfies NewTaskSeed });
      return;
    }
    seedImages = images ?? [];
    navigate(newChatPath(session.device), { state: { agent: session.agent, cwd: session.cwd, text, readOnly: session.readOnly } satisfies NewChatSeed });
  };
  const resend: Resend = (text, images) => {
    if (ended) newChatHere(text, images);
    else setFill((f) => ({ text, images, n: (f?.n ?? 0) + 1 }));
  };
  const readOnlyUnknown = useStore((s) => !!s.info[session.device] && !s.info[session.device].capabilities?.includes("read_only"));
  return (
    <div className="flex h-full min-w-0 flex-1">
      <div className="flex h-full min-w-0 flex-1 flex-col">
        {!compactHeader && (
          <header className="flex h-14 shrink-0 items-center gap-2 border-b border-border px-4 sm:gap-3 sm:px-6 phone:gap-1 phone:bg-surface phone:pl-0.5 phone:pr-1.5">
            {phone && <BackButton to={`/device/${session.device}`} />}
            <StatusDot online={!ended} busy={session.status === "working"} />
            <div className="min-w-0 flex-1 phone:pl-1.5">
              <h1 className="flex items-center gap-2 text-[15px] font-semibold">
                <ChatName session={session} />
                {session.readOnly && !readOnlyUnknown && (
                  <Badge>
                    <Eye className="size-3" /> Read-only
                  </Badge>
                )}
                {session.readOnly && readOnlyUnknown && (
                  <Badge tone="warn" title={`Volery on ${deviceName} is too old to hold a chat to read-only. Update it.`}>
                    <Eye className="size-3" /> Read-only isn’t enforced
                  </Badge>
                )}
              </h1>
              <p className="truncate text-[12.5px] text-muted">
                {deviceName} · {name}
                {session.cwd && (
                  <>
                    {" · "}
                    <FolderOpen className="mb-px inline size-3.5" /> {session.cwd}
                  </>
                )}
              </p>
            </div>
            {ws ? (
              <Button size="sm" variant="ghost" onClick={() => setPanel(!panel)} title="Workspace">
                <PanelRight className="size-4" /> <span className="hidden sm:inline">Workspace</span>
              </Button>
            ) : (
              session.cwd && (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={!online}
                  onClick={() => setChanges(true)}
                  title={online ? "Uncommitted changes in this folder" : "The device is offline"}
                >
                  <FileDiff className="size-4" /> <span className="hidden sm:inline">Changes</span>
                </Button>
              )
            )}
            {changes && <ChangesPanel device={session.device} cwd={session.cwd} onClose={() => setChanges(false)} />}
            {session.items.length > 0 && (
              <Button
                size="icon"
                variant="ghost"
                onClick={() => saveChat(session, `${name} on ${deviceName}`)}
                title="Save this chat as a file"
                aria-label="Save this chat as a file"
              >
                <Download className="size-4" />
              </Button>
            )}
            {ended && admin && (
              <Button size="sm" variant="ghost" onClick={() => setDeleting(true)} title="Delete chat">
                <Trash2 className="size-4" /> <span className="hidden sm:inline">Delete</span>
              </Button>
            )}
            {deleting && <DeleteChat session={session} onClose={() => setDeleting(false)} />}
            {!ended && (
              <Button size="sm" variant="ghost" onClick={() => setEnding(true)} title="End chat">
                <X className="size-4" /> <span className="hidden sm:inline">End chat</span>
              </Button>
            )}
            {ending && (
              <Modal title="End this chat?" onClose={() => setEnding(false)}>
                <p className="text-[14.5px] leading-relaxed text-fg-soft">This stops {name}. You won't be able to send more messages here.</p>
                <div className="mt-6 flex justify-end gap-2">
                  <Button onClick={() => setEnding(false)}>Cancel</Button>
                  <Button
                    variant="danger"
                    onClick={() => {
                      setEnding(false);
                      void core.sendInSession(session.id, { type: "session_close" }).catch((e) => toast(String(e instanceof Error ? e.message : e), "error"));
                    }}
                  >
                    End chat
                  </Button>
                </div>
              </Modal>
            )}
          </header>
        )}
        <div
          ref={scroller}
          className="min-h-0 flex-1 overflow-y-auto"
          onScroll={(e) => {
            const el = e.currentTarget;
            stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          }}
        >
          <div
            className={clsx(
              "mx-auto flex max-w-4xl flex-col gap-5 xl:max-w-5xl 2xl:max-w-6xl",
              embedded ? "px-4 py-4 phone:px-3" : "px-4 py-6 sm:px-6 sm:py-8 phone:px-3.5 phone:py-5",
            )}
          >
            <ChatItems session={session} agentName={name} onResend={embedded ? undefined : resend} />
            <ChatChanges session={session} />
          </div>
        </div>
        {embedded ? (
          <div className="shrink-0 border-t border-border px-4 py-2.5 text-right">
            <Link to={`/device/${session.device}/s/${session.id}`} className="text-[13px] font-medium text-accent hover:underline">
              Open full chat →
            </Link>
          </div>
        ) : ended ? (
          <div className="shrink-0 px-4 pb-4 sm:px-6 sm:pb-6 phone:px-2.5 phone:pb-[calc(env(safe-area-inset-bottom)+0.5rem)]">
            <div className="mx-auto flex max-w-4xl flex-wrap items-center gap-3 rounded-2xl border border-border bg-surface px-4 py-3 xl:max-w-5xl 2xl:max-w-6xl">
              <span className="flex-1 text-[14px] text-muted">{task ? "This task has ended." : "This chat has ended."}</span>
              <Button size="sm" variant="primary" onClick={() => newChatHere()}>
                {task ? <Sparkles className="size-4" /> : <MessageSquarePlus className="size-4" />}{" "}
                {task ? "New task with these devices" : session.cwd ? "New chat in this folder" : "New chat"}
              </Button>
            </div>
          </div>
        ) : (
          <div className="shrink-0 px-4 pb-4 sm:px-6 sm:pb-6 phone:px-2.5 phone:pb-[calc(env(safe-area-inset-bottom)+0.5rem)] [html[data-keyboard]_&]:pb-2">
            <div className="mx-auto max-w-4xl xl:max-w-5xl 2xl:max-w-6xl">
              <Composer
                draftKey={session.id}
                fill={fill}
                working={session.status === "working"}
                onStop={() => void core.sendInSession(session.id, { type: "cancel" }).catch((e) => toast(String(e), "error"))}
                placeholder={`Message ${name} on ${deviceName}…`}
                controls={session.controls}
                agent={agentInfo}
                allowImages
                // A read-only chat keeps its mode (the device ignores changes too).
                onSetMode={session.readOnly ? undefined : (mode_id) => void core.sendInSession(session.id, { type: "set_mode", mode_id }).catch((e) => toast(String(e), "error"))}
                onSetConfig={(config_id, value) =>
                  void core
                    .sendInSession(session.id, {
                      type: "set_config_option",
                      config_id,
                      value,
                    })
                    .catch((e) => toast(String(e), "error"))
                }
                onSend={async (text, images) => {
                  // Sending always brings the newest messages into view.
                  stick.current = true;
                  // Omit `images` when empty: an `undefined` field isn't "missing" to the core.
                  // If it doesn't go, it stays in the chat as not sent (Retry, Discard), so the box clears.
                  await sendPrompt(session.id, images.length ? { type: "prompt", text, images } : { type: "prompt", text });
                }}
              />
            </div>
          </div>
        )}
      </div>
      {ws && panel && (
        <WorkspacePanel
          device={session.device}
          session={session.id}
          title={session.title}
          row={ws}
          onClose={() => setPanel(false)}
          onArchived={() => {
            setPanel(false);
            refreshWs();
          }}
        />
      )}
    </div>
  );
}

/** A shell on the device, in its home folder. */
function DeviceTerminal({ device, name, online, admin }: { device: string; name: string; online: boolean; admin: boolean }) {
  if (!admin || !online)
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center px-6 text-center">
        <p className="max-w-md text-[15px] leading-relaxed text-muted">{!admin ? "Only admin browsers can open a terminal." : `${name} is offline.`}</p>
      </div>
    );
  return (
    <div className="flex min-h-0 flex-1 p-3 phone:p-0 phone:pb-[env(safe-area-inset-bottom)] [html[data-keyboard]_&]:pb-0">
      <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden rounded-xl border border-border phone:rounded-none phone:border-0">
        <TerminalView key={device} device={device} cwd="" />
      </div>
    </div>
  );
}

export function DevicePage() {
  const { id, sid, tab } = useParams();
  const device = useStore((s) => s.roster?.endpoints.find((e) => e.id === id));
  const online = useStore((s) => (id ? s.online.has(id) : false));
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const session = useStore((s) => (sid ? s.sessions[sid] : undefined));
  const [chats, setChats] = useState(false);
  // Wide screens: the chat list is a column that can be hidden for more room.
  const [listHidden, , setListHidden] = useCollapsed("chats");
  const phone = usePhone();
  if (!device || !id)
    return (
      <div className="p-8 text-muted">
        {phone && <BackButton to="/devices" />}
        This device isn't part of your account.
      </div>
    );

  if (phone) {
    // One screen at a time: the device's chats, then a chat, a new chat, its terminal or its settings.
    if (session) return <SessionView key={session.id} session={session} />;
    const home = !sid && !tab;
    const title = tab === "terminal" ? "Terminal" : tab === "settings" ? "Device settings" : tab === "activity" ? "Changes" : tab === "new" ? "New chat" : null;
    return (
      <div className="flex h-full flex-col">
        <header className="flex h-14 shrink-0 items-center gap-1 border-b border-border bg-surface pl-0.5 pr-1.5">
          <BackButton to={home ? "/devices" : `/device/${id}`} />
          <div className="min-w-0 flex-1 pl-1">
            <div className="flex items-center gap-2">
              {!title && <StatusDot online={online} />}
              <h1 className="truncate text-[16px] font-semibold">{title ?? device.name}</h1>
            </div>
            {title ? (
              <p className="truncate text-[12.5px] text-muted">{device.name}</p>
            ) : (
              device.orchestratorHost && <p className="truncate text-[12.5px] text-muted">Hosts tasks</p>
            )}
          </div>
          {home && (
            <Link to={`/device/${id}/activity`} className="grid size-11 place-items-center rounded-lg text-fg-soft" aria-label={`What agents changed on ${device.name}`}>
              <ScrollText className="size-[22px]" />
            </Link>
          )}
          {home && admin && (
            <Link to={`/device/${id}/terminal`} className="grid size-11 place-items-center rounded-lg text-fg-soft" aria-label={`A terminal on ${device.name}`}>
              <SquareTerminal className="size-[22px]" />
            </Link>
          )}
          {home && (
            <Link to={`/device/${id}/settings`} className="grid size-11 place-items-center rounded-lg text-fg-soft" aria-label="Device settings">
              <Settings2 className="size-[22px]" />
            </Link>
          )}
        </header>
        {tab === "terminal" ? (
          <DeviceTerminal device={id} name={device.name} online={online} admin={admin} />
        ) : tab === "activity" ? (
          <div className="min-h-0 flex-1 overflow-y-auto pb-[env(safe-area-inset-bottom)]">
            <DeviceActivity id={id} online={online} />
          </div>
        ) : tab === "settings" ? (
          <div className="min-h-0 flex-1 overflow-y-auto pb-[env(safe-area-inset-bottom)]">
            <DeviceSettings id={id} />
          </div>
        ) : sid ? (
          <MissingChat key={sid} device={id} />
        ) : tab === "new" ? (
          <div className="flex min-h-0 flex-1">
            <NewChat key={id} device={id} />
          </div>
        ) : (
          <SessionList device={id} screen />
        )}
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col">
      <div className="flex h-12 shrink-0 items-center gap-3 border-b border-border px-4">
        <StatusDot online={online} />
        <span className="min-w-0 truncate text-[14.5px] font-semibold">{device.name}</span>
        {device.orchestratorHost && (
          <Badge tone="accent">
            <Sparkles className="size-3" /> Hosts tasks
          </Badge>
        )}
        <span className="flex-1" />
        {!tab && (
          <button
            type="button"
            onClick={() => setChats(true)}
            className="flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px] text-fg-soft hover:bg-surface-2 lg:hidden"
            title="This device's chats"
          >
            <List className="size-4" /> Chats
          </button>
        )}
        {!tab && listHidden && (
          <button
            type="button"
            onClick={() => setListHidden(false)}
            className="hidden h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px] text-fg-soft hover:bg-surface-2 lg:flex"
            title="Show this device's chats"
          >
            <PanelLeftOpen className="size-4" /> Chats
          </button>
        )}
        <Link
          to={`/device/${id}`}
          className={clsx("flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px] text-fg-soft hover:bg-surface-2", !listHidden && "lg:hidden")}
          title="New chat"
        >
          <MessageSquarePlus className="size-4" /> <span className="hidden sm:inline">New chat</span>
        </Link>
        <Link
          to={tab === "activity" ? `/device/${id}` : `/device/${id}/activity`}
          className={clsx("flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px]", tab === "activity" ? "bg-surface-3 text-fg" : "text-fg-soft hover:bg-surface-2")}
          title={`What agents changed on ${device.name}`}
        >
          <ScrollText className="size-4" /> <span className="hidden sm:inline">Changes</span>
        </Link>
        {admin && (
          <Link
            to={tab === "terminal" ? `/device/${id}` : `/device/${id}/terminal`}
            className={clsx("flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px]", tab === "terminal" ? "bg-surface-3 text-fg" : "text-fg-soft hover:bg-surface-2")}
            title={`A terminal on ${device.name}`}
          >
            <SquareTerminal className="size-4" /> <span className="hidden sm:inline">Terminal</span>
          </Link>
        )}
        <Link
          to={tab === "settings" ? `/device/${id}` : `/device/${id}/settings`}
          className={clsx("flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px]", tab === "settings" ? "bg-surface-3 text-fg" : "text-fg-soft hover:bg-surface-2")}
        >
          <Settings2 className="size-4" /> <span className="hidden sm:inline">Device settings</span>
        </Link>
      </div>
      {tab === "terminal" ? (
        <DeviceTerminal device={id} name={device.name} online={online} admin={admin} />
      ) : tab === "activity" ? (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <DeviceActivity id={id} online={online} />
        </div>
      ) : tab === "settings" ? (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <DeviceSettings id={id} />
        </div>
      ) : (
        <div className="flex min-h-0 flex-1">
          {!listHidden && <SessionList device={id} active={sid} onCollapse={() => setListHidden(true)} />}
          {session ? <SessionView key={session.id} session={session} /> : sid ? <MissingChat key={sid} device={id} /> : <NewChat key={id} device={id} />}
        </div>
      )}
      {chats && <ChatsDrawer device={id} active={sid} onClose={() => setChats(false)} />}
    </div>
  );
}

import { BackButton, ScreenBar } from "../components/BackButton";
import { usePhone } from "../lib/ios";
import clsx from "clsx";
import { Layers, ChevronRight, PanelRightClose, PanelRightOpen, Sparkles, Square, Trash2, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { AgentSettingsFields, agentSettings, changedSettings, settingsSummary } from "../components/AgentSettings";
import { Link, useLocation, useNavigate, useParams } from "react-router";
import { Composer } from "../components/Chat";
import { NumberInput } from "../components/NumberInput";
import { Badge, Button, Empty, Field, Modal, PageHeader, StatusDot, inputClass } from "../components/ui";
import { core } from "../core";
import type { TaskSpec } from "../generated/TaskSpec";
import { type SessionState, forgetSession, getState, liveDevices, pendingApprovals, toast, useStore } from "../lib/store";
import { ReadOnlyToggle } from "../components/ReadOnlyToggle";
import { useCollapsed } from "../lib/collapsed";
import { SessionView } from "./DevicePage";

// A task with its limits off. The time is also how long the devices accept the
// task's signed approval, so it still ends somewhere: after a week.
const NO_CHAT_LIMIT = 0xffff_ffff;
const NO_TIME_LIMIT_MINUTES = 7 * 24 * 60;

/** A limit that's off until switched on; the number shows while it's on. */
function Limit({
  label,
  off,
  on,
  onToggle,
  value,
  onChange,
  max,
}: {
  label: string;
  off: string;
  on: boolean;
  onToggle: () => void;
  value: number;
  onChange: (n: number) => void;
  max: number;
}) {
  return (
    <div className="flex min-h-16 items-center gap-4 px-4 py-2.5">
      <div className="min-w-0 flex-1">
        <div className="text-[14px] font-medium">{label}</div>
        {!on && <div className="text-[12.5px] text-muted">{off}</div>}
      </div>
      {on && (
        <div className="w-24">
          <NumberInput min={1} max={max} value={value} onChange={onChange} aria-label={label} />
        </div>
      )}
      <button
        type="button"
        role="switch"
        aria-checked={on}
        aria-label={label}
        onClick={onToggle}
        className={clsx("relative h-6 w-10 shrink-0 rounded-full transition-colors", on ? "bg-accent" : "bg-surface-3")}
      >
        <span className={clsx("absolute top-0.5 size-5 rounded-full bg-white shadow transition-[left]", on ? "left-[18px]" : "left-0.5")} />
      </button>
    </div>
  );
}

export function TaskList() {
  const tasks = useStore((s) =>
    Object.values(s.sessions)
      .filter((x) => x.task)
      .sort((a, b) => b.created - a.created),
  );
  const more = useStore((s) => s.moreSessions);
  return (
    <div className="mx-auto max-w-3xl px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
      <PageHeader
        title="Tasks"
        actions={
          <Link to="/tasks/new" className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-3.5 text-[14px] font-medium text-accent-fg hover:brightness-110">
            <Layers className="size-4" /> Ask your devices
          </Link>
        }
      />
      {tasks.length === 0 ? (
        <Empty title="No tasks yet">Try “Update every machine and tell me what changed” or “Find out why the NAS is nearly full”.</Empty>
      ) : (
        <div className="flex flex-col gap-2">
          {tasks.map((t) => (
            <Link key={t.id} to={`/tasks/${t.id}`} className="flex items-center gap-3 rounded-xl border border-border bg-surface px-4 py-3 hover:border-border-strong">
              <StatusDot online={t.status !== "ended"} busy={t.status === "working"} />
              <span className="min-w-0 flex-1 truncate text-[14.5px]">{t.title}</span>
              <span className="shrink-0 text-[13px] text-muted">
                {t.task!.devices.length} device{t.task!.devices.length === 1 ? "" : "s"}
                {t.status === "ended" ? " · ended" : ""}
              </span>
            </Link>
          ))}
        </div>
      )}
      {more && (
        <div className="mt-3 flex justify-center">
          <Button size="sm" variant="ghost" onClick={() => void core.moreSessions().catch((e) => toast(String(e), "error"))}>
            Load older tasks
          </Button>
        </div>
      )}
    </div>
  );
}

/** No device hosts tasks yet: let one, in one click. */
function ChooseHost() {
  const phone = usePhone();
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const devices = useStore((s) =>
    liveDevices(s)
      .map((d) => ({ id: d.id, name: d.name, online: s.online.has(d.id) }))
      .sort((a, b) => Number(b.online) - Number(a.online)),
  );
  const [busy, setBusy] = useState<string | null>(null);
  const host = async (id: string) => {
    setBusy(id);
    try {
      await core.rosterEdit("orchestrator", id, "on");
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(null);
    }
  };
  return (
    <>
      {phone && <ScreenBar back="/tasks" title="Ask your devices" />}
      <div className="mx-auto max-w-3xl px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
        <PageHeader title="Ask your devices" />
        {devices.length === 0 ? (
          <Empty
            title="Add a device first"
            action={
              <Link to="/devices" className="text-[14px] font-medium text-accent hover:underline">
                Go to Devices →
              </Link>
            }
          />
        ) : (
          <section className="rounded-xl border border-border bg-surface p-5 shadow-card">
            <h2 className="text-[16px] font-semibold">Which device should host tasks?</h2>
            <p className="mt-1 text-[14px] leading-relaxed text-muted">
              It plans each task and starts chats on your other devices. Pick one that's usually on.{!admin && " Ask an admin to choose one."}
            </p>
            <div className="mt-4 divide-y divide-border">
              {devices.map((d) => (
                <div key={d.id} className="flex items-center gap-3 py-2.5">
                  <StatusDot online={d.online} />
                  <span className="min-w-0 flex-1 truncate text-[14.5px]">
                    {d.name}
                    {!d.online && <span className="text-[13px] text-muted"> · offline</span>}
                  </span>
                  {admin && (
                    <Button size="sm" disabled={busy !== null} onClick={() => void host(d.id)}>
                      <Sparkles className="size-4" /> Let {d.name} host tasks
                    </Button>
                  )}
                </div>
              ))}
            </div>
          </section>
        )}
      </div>
    </>
  );
}

/** What a new task can start from (from an ended task: its devices, host and last message). */
export type NewTaskSeed = { text?: string; devices?: string[]; host?: string; readOnly?: boolean };

export function NewTask() {
  const location = useLocation();
  // Read once, then dropped from the history entry (Back or a reload mustn't refill a sent message).
  const [seed] = useState(() => (location.state as NewTaskSeed | null) ?? {});
  const [fill] = useState<{ text: string; n: number } | null>(() => (seed.text ? { text: seed.text, n: 0 } : null));
  const devices = useStore(liveDevices);
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  // Devices that may host tasks; default to an online one that's least busy.
  const hosts = useStore((s) =>
    (s.roster?.endpoints ?? [])
      .filter((e) => e.role === "device" && e.orchestratorHost && !e.revoked)
      .map((e) => ({ id: e.id, name: e.name, online: s.online.has(e.id), busy: Object.values(s.deviceLive[e.id] ?? {}).length }))
      .sort((a, b) => Number(b.online) - Number(a.online) || a.busy - b.busy),
  );
  const [hostId, setHostId] = useState(seed.host ?? "");
  // No device hosts tasks yet: an admin's first task picks one (online, with agents, a voleryd that can join in).
  const autoId = useStore((s) =>
    !admin || hosts.length
      ? undefined
      : liveDevices(s)
          .filter((d) => s.online.has(d.id) && (s.info[d.id]?.agents ?? []).some((a) => a.id !== "volery-orchestrator"))
          .sort((a, b) => Number(versionAtLeast(s.info[b.id]?.version, [0, 1, 4])) - Number(versionAtLeast(s.info[a.id]?.version, [0, 1, 4])))[0]?.id,
  );
  const autoDevice = devices.find((d) => d.id === autoId);
  const auto = useMemo(() => (autoDevice ? { id: autoDevice.id, name: autoDevice.name, online: true, busy: 0 } : undefined), [autoDevice?.id, autoDevice?.name]); // eslint-disable-line react-hooks/exhaustive-deps
  // An admin may pick any device to plan it; one that doesn't host tasks yet is set up to when the task is sent.
  const pickable = useStore((s) =>
    admin
      ? liveDevices(s)
          .filter((d) => !hosts.some((h) => h.id === d.id))
          .map((d) => ({ id: d.id, name: d.name, online: s.online.has(d.id), busy: Object.values(s.deviceLive[d.id] ?? {}).length }))
      : [],
  );
  const host = hosts.find((h) => h.id === hostId) ?? pickable.find((h) => h.id === hostId) ?? hosts[0] ?? auto;
  const hostsTasks = hosts.some((h) => h.id === host?.id);
  const hostInfo = useStore((s) => (host ? s.info[host.id] : undefined));
  const info = useStore((s) => s.info);
  const notes = useStore((s) => s.notes);
  // Until you pick, a task may use every online device.
  const [pickedSet, setPicked] = useState<Set<string> | null>(() => (seed.devices ? new Set(seed.devices) : null));
  const online = useStore((s) => s.online);
  const [more, setMore] = useState(false);
  const [agent, setAgent] = useState("");
  // Settings for the planning agent, per device and agent; only changes from its defaults are sent.
  const [plannerPicks, setPlannerPicks] = useState<Record<string, Record<string, string>>>({});
  const [limitSessions, setLimitSessions] = useState(false);
  const [readOnly, setReadOnly] = useState(seed.readOnly ?? false);
  // Devices whose voleryd would take "read-only" for an ordinary chat.
  const tooOld = devices
    .filter((d) => (d.id === host?.id || (pickedSet ? pickedSet.has(d.id) : online.has(d.id))) && info[d.id] && !info[d.id].capabilities?.includes("read_only"))
    .map((d) => d.name);
  const [limitTime, setLimitTime] = useState(false);
  const [maxSessions, setMaxSessions] = useState(6);
  const [maxMinutes, setMaxMinutes] = useState(60);
  const phone = usePhone();
  const navigate = useNavigate();
  useEffect(() => {
    if (location.state) navigate(location.pathname, { replace: true, state: null });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // The orchestrating device works on tasks like the others (voleryd 0.1.4 and later), listed first.
  const hostCanWork = versionAtLeast(hostInfo?.version, [0, 1, 4]);
  const candidates = [...devices].sort((a, b) => Number(b.id === host?.id) - Number(a.id === host?.id)).filter((d) => d.id !== host?.id || hostCanWork);
  const hostAgents = hostInfo?.agents ?? [];
  // The built-in orchestrator is the natural choice when it's set up.
  const chosenAgent = (hostAgents.some((a) => a.id === agent) ? agent : "") || hostAgents.find((a) => a.id === "volery-orchestrator")?.id || hostAgents[0]?.id || "";
  const planner = hostAgents.find((a) => a.id === chosenAgent);
  const plannerOptions = agentSettings(planner);
  const plannerPicked = plannerPicks[`${host?.id}/${chosenAgent}`] ?? {};
  // The device learns an agent's models the first time (no prompt, nothing spent).
  const probed = useRef(new Set<string>());
  useEffect(() => {
    if (!more || !host?.online || !planner || plannerOptions.length || planner.signed_in === false || planner.id === "volery-orchestrator") return;
    const key = `${host.id}/${planner.id}`;
    if (probed.current.has(key)) return;
    probed.current.add(key);
    core.rpc(host.id, "agents.probe", { agent: planner.id }).catch(() => {});
  }, [more, host?.id, host?.online, planner, plannerOptions.length]);

  if (!host) return <ChooseHost />;
  const picked = pickedSet ?? new Set(candidates.filter((d) => online.has(d.id)).map((d) => d.id));
  const agentLabel = hostAgents.find((a) => a.id === chosenAgent)?.name;
  const summary = [
    `Planned on ${host.name}`,
    agentLabel ? `Planned by ${agentLabel}` : null,
    ...settingsSummary(planner, plannerOptions, plannerPicked),
    limitSessions ? `Up to ${maxSessions} chats` : null,
    limitTime ? `${maxMinutes} min` : null,
  ].filter(Boolean);
  // Ticked devices that can still be used (one carried over from an earlier task may be gone).
  const using = [...picked].filter((id) => candidates.some((d) => d.id === id));

  return (
    <>
      {phone && <ScreenBar back="/tasks" title="Ask your devices" subtitle={host.online ? undefined : `${host.name} is offline`} />}
      <div className="mx-auto flex max-w-3xl flex-col gap-6 px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
        <PageHeader title="Ask your devices" subtitle={host.online ? undefined : `${host.name} is offline. The task starts when it's back.`} />
        <div>
          <div className="flex items-baseline justify-between gap-3">
            <div className="text-[13.5px] font-medium">Devices it may use</div>
            {candidates.length > 1 && (
              <button
                className="text-[13px] font-medium text-accent hover:underline"
                onClick={() => setPicked(new Set(using.length === candidates.length ? [] : candidates.map((d) => d.id)))}
              >
                {using.length === candidates.length ? "Clear" : "Select all"}
              </button>
            )}
          </div>
          {!hostCanWork && hostInfo && <p className="mt-1 text-[13px] text-muted">To include {host.name} itself, update voleryd on it to 0.1.4 or later.</p>}
          <div className="mt-2 grid grid-cols-1 gap-2 sm:grid-cols-2">
            {candidates.map((d) => {
              const on = picked.has(d.id);
              return (
                <button
                  key={d.id}
                  onClick={() => {
                    const n = new Set(picked);
                    if (on) n.delete(d.id);
                    else n.add(d.id);
                    setPicked(n);
                  }}
                  className={clsx(
                    "flex items-center gap-3 rounded-xl border px-4 py-3 text-left transition-colors",
                    on ? "border-accent bg-accent-soft" : "border-border bg-surface hover:border-border-strong",
                  )}
                  aria-pressed={on}
                >
                  <input type="checkbox" readOnly checked={on} className="pointer-events-none accent-[var(--accent)]" tabIndex={-1} />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2 text-[14.5px] font-medium">
                      {d.name}
                      {d.id === host.id && <Badge tone="accent">Plans the task</Badge>}
                    </div>
                    <div className="truncate text-[12.5px] text-muted">{(info[d.id]?.agents ?? []).map((a) => a.name).join(", ") || "no agents reported"}</div>
                  </div>
                </button>
              );
            })}
            {candidates.length === 0 && (
              <p className="text-[14px] text-muted">
                Add a device first.{" "}
                <Link to="/devices" className="text-accent hover:underline">
                  Devices
                </Link>
              </p>
            )}
          </div>
        </div>
        <div className="-mt-2 rounded-xl border border-border bg-surface px-4 pb-3 pt-0">
          <ReadOnlyToggle
            on={readOnly}
            onChange={setReadOnly}
            unavailable={
              tooOld.length
                ? `${tooOld.join(" and ")} can't run a read-only task right now (updating, or Volery there is too old).${readOnly ? " Switch it off to send, or try again later." : ""}`
                : undefined
            }
          />
        </div>
        <div>
          <button type="button" aria-expanded={more} className="flex max-w-full items-center gap-1 text-[13.5px] text-muted hover:text-fg" onClick={() => setMore(!more)}>
            <ChevronRight className={clsx("size-4 shrink-0 transition-transform", more && "rotate-90")} />
            <span className="truncate">{more ? "Fewer options" : summary.length ? `More options · ${summary.join(" · ")}` : "More options"}</span>
          </button>
          {more && (
            <div className="mt-4 flex flex-col gap-4">
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <Field label="Device that plans it" hint={hostsTasks ? undefined : `${host.name} will be set to host tasks when you send this.`}>
                  <select className={inputClass} value={host.id} onChange={(e) => setHostId(e.target.value)}>
                    {[...hosts, ...pickable].map((h) => (
                      <option key={h.id} value={h.id}>
                        {h.name}
                        {h.online ? (h.busy ? ` · ${h.busy} running` : "") : " · offline"}
                      </option>
                    ))}
                  </select>
                </Field>
                <Field label={`Agent that plans it (on ${host.name})`}>
                  <select className={inputClass} value={chosenAgent} onChange={(e) => setAgent(e.target.value)} disabled={hostAgents.length === 0}>
                    {hostAgents.length === 0 && <option value="">No agents reported yet</option>}
                    {hostAgents.map((a) => (
                      <option key={a.id} value={a.id}>
                        {a.name}
                      </option>
                    ))}
                  </select>
                </Field>
                {planner && (
                  <AgentSettingsFields
                    agent={planner}
                    options={plannerOptions}
                    picked={plannerPicked}
                    onPick={(id, v) => setPlannerPicks((all) => ({ ...all, [`${host.id}/${planner.id}`]: { ...plannerPicked, [id]: v } }))}
                  />
                )}
              </div>
              <div className="divide-y divide-border rounded-xl border border-border bg-surface">
                <Limit
                  label="Limit device chats"
                  off="No limit"
                  on={limitSessions}
                  onToggle={() => setLimitSessions(!limitSessions)}
                  value={maxSessions}
                  onChange={setMaxSessions}
                  max={50}
                />
                <Limit
                  label="Time limit (minutes)"
                  off="Up to 7 days"
                  on={limitTime}
                  onToggle={() => setLimitTime(!limitTime)}
                  value={maxMinutes}
                  onChange={setMaxMinutes}
                  max={1440}
                />
              </div>
            </div>
          )}
        </div>
        <Composer
          draftKey="new-task"
          fill={fill}
          disabled={using.length === 0 || !chosenAgent}
          placeholder={
            !chosenAgent
              ? `${host.name} hasn't reported its agents yet${host.online ? "" : " (it's offline)"}`
              : using.length === 0
                ? "Pick at least one device first"
                : "Describe the task…"
          }
          onSend={async (text) => {
            if (readOnly && tooOld.length) throw new Error(`${tooOld.join(" and ")} can't run a read-only task right now. Switch Read-only off to send, or try again later.`);
            const task: TaskSpec = {
              task_id: crypto.randomUUID(),
              devices: using.map((id) => ({
                id,
                name: devices.find((d) => d.id === id)?.name ?? id,
                notes: notes[id] ?? "",
                agents: (info[id]?.agents ?? []).map((a) => a.id),
              })),
              max_sessions: limitSessions ? maxSessions : NO_CHAT_LIMIT,
              max_minutes: limitTime ? maxMinutes : NO_TIME_LIMIT_MINUTES,
              read_only: readOnly || undefined,
              agent: chosenAgent,
              start: (() => {
                const config = changedSettings(plannerOptions, plannerPicked);
                return config.length ? { mode: null, config } : undefined;
              })(),
              grant: null, // signed by the core when the task is sent
            };
            // The first task: let the picked device host tasks, and give it a moment to hear so.
            if (!hostsTasks) {
              await core.rosterEdit("orchestrator", host.id, "on");
              for (let i = 0; i < 50 && !getState().roster?.endpoints.find((e) => e.id === host.id)?.orchestratorHost; i++) await new Promise((r) => setTimeout(r, 200));
              await new Promise((r) => setTimeout(r, 1500));
            }
            const { session } = await core.openSession({
              device: host.id,
              agent: chosenAgent,
              cwd: "",
              title: text.split("\n")[0].slice(0, 80),
              prompt: text,
              task,
              start: (() => {
                const config = changedSettings(plannerOptions, plannerPicked);
                return config.length ? { mode: null, config } : null;
              })(),
            });
            navigate(`/tasks/${session}`, { replace: phone });
          }}
        />
      </div>
    </>
  );
}

function versionAtLeast(v: string | undefined, min: [number, number, number]) {
  const p = v?.split(".").map(Number);
  if (!p || p.length !== 3 || p.some(Number.isNaN)) return false;
  for (let i = 0; i < 3; i++) if (p[i] !== min[i]) return p[i] > min[i];
  return true;
}

function Lane({ s }: { s: SessionState }) {
  const name = useStore((st) => st.roster?.endpoints.find((e) => e.id === s.device)?.name ?? "Device");
  // From the chat's history if it's loaded, and from the pending list otherwise (after a reload).
  const pending = useStore((st) => pendingApprovals(st).some((a) => a.session.id === s.id));
  const waiting = pending || s.items.some((i) => i.kind === "permission" && i.state === "pending");
  const [manual, setManual] = useState<boolean | null>(null);
  // Once a lane has needed you, keep it open so you see what happened next.
  useEffect(() => {
    if (waiting) setManual(true);
  }, [waiting]);
  const open = manual ?? waiting;
  return (
    <div className="overflow-hidden rounded-xl border border-border bg-surface">
      <button className="flex w-full items-center gap-3 px-4 py-3 text-left hover:bg-surface-2" onClick={() => setManual(!open)} aria-expanded={open}>
        <StatusDot online={s.status !== "ended"} busy={s.status === "working"} />
        <span className="text-[14px] font-semibold">{name}</span>
        <span className="min-w-0 flex-1 truncate text-[13px] text-muted">{s.title}</span>
        {waiting && <Badge tone="warn">Needs approval</Badge>}
        <span className="text-[12.5px] text-muted">{s.status === "working" ? "working" : s.status === "idle" ? "done" : "ended"}</span>
      </button>
      {open && (
        <div className="h-[460px] border-t border-border">
          <SessionView session={s} compactHeader embedded />
        </div>
      )}
    </div>
  );
}

export function TaskView() {
  const { sid } = useParams();
  const task = useStore((s) => (sid ? s.sessions[sid] : undefined));
  const childIds = useStore((s) =>
    Object.values(s.sessions)
      .filter((x) => x.origin?.orchestrator_session === sid)
      .sort((a, b) => a.created - b.created)
      .map((x) => x.id),
  );
  const children = useStore((s) => childIds.map((id) => s.sessions[id]));
  const hostName = useStore((s) => (task ? (s.roster?.endpoints.find((e) => e.id === task.device)?.name ?? "host") : ""));
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const lanes = useMemo(() => children.filter(Boolean), [children]);
  const [confirm, setConfirm] = useState<"end" | "delete" | null>(null);
  const navigate = useNavigate();
  const phone = usePhone();
  // Before the early return: a reloaded page renders once without the task, then with it.
  const [lanesHidden, toggleLanes] = useCollapsed("task-devices");
  // On a phone the chat and the devices take turns.
  const [view, setView] = useState<"chat" | "devices">("chat");
  if (!task)
    return (
      <div className="p-8 text-muted">
        {phone && <BackButton to="/tasks" />}
        Task not found (it may still be loading).
      </div>
    );

  const all = [task, ...lanes];
  const working = all.some((x) => x.status === "working");
  const ended = all.every((x) => x.status === "ended");
  const send = (type: "cancel" | "session_close") =>
    Promise.all(all.filter((x) => x.status !== "ended").map((x) => core.sendInSession(x.id, { type }).catch((e) => toast(String(e instanceof Error ? e.message : e), "error"))));
  const remove = async () => {
    try {
      // Device chats first: if one fails, the task is still there to retry from.
      for (const x of [...lanes, task]) {
        await core.deleteSession(x.id);
        forgetSession(x.id);
      }
      navigate("/tasks");
      toast("Task deleted.");
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), "error");
    }
  };

  return (
    <div className="flex h-full flex-col lg:flex-row">
      <div className={clsx("flex min-h-0 min-w-0 flex-col border-border", !lanesHidden && "lg:border-r", phone && view === "devices" ? "shrink-0" : "flex-1")}>
        <header className="flex h-14 shrink-0 items-center gap-3 border-b border-border px-4 sm:px-6 phone:gap-1 phone:bg-surface phone:pl-0.5 phone:pr-1.5">
          {phone ? <BackButton to="/tasks" /> : <Sparkles className="size-4 shrink-0 text-accent" />}
          <div className="min-w-0 flex-1">
            <h1 className="truncate text-[15px] font-semibold">{task.title}</h1>
            <p className="truncate text-[12.5px] text-muted">
              Orchestrated by {hostName} · {task.task?.devices.map((d) => d.name).join(", ")}
            </p>
          </div>
          {working && (
            <Button size="sm" variant="ghost" onClick={() => void send("cancel")}>
              <Square className="size-4" /> <span className="phone:sr-only">Stop everything</span>
            </Button>
          )}
          {!ended && (
            <Button size="sm" variant="ghost" onClick={() => setConfirm("end")}>
              <X className="size-4" /> <span className="phone:sr-only">End task</span>
            </Button>
          )}
          {ended && admin && (
            <Button size="sm" variant="ghost" onClick={() => setConfirm("delete")}>
              <Trash2 className="size-4" /> <span className="phone:sr-only">Delete</span>
            </Button>
          )}
          <Button size="sm" variant="ghost" className="phone:hidden" onClick={toggleLanes} title={lanesHidden ? "Show devices" : "Hide devices"}>
            {lanesHidden ? <PanelRightOpen className="size-4" /> : <PanelRightClose className="size-4" />}
            <span className="hidden sm:inline">
              {lanesHidden ? "Show devices" : "Hide devices"}
              {lanesHidden && lanes.length > 0 && ` (${lanes.length})`}
            </span>
          </Button>
        </header>
        {phone && (
          <div className="flex shrink-0 gap-1 border-b border-border bg-surface p-1.5" role="tablist">
            {(["chat", "devices"] as const).map((v) => (
              <button
                key={v}
                type="button"
                role="tab"
                aria-selected={view === v}
                onClick={() => setView(v)}
                className={clsx("h-10 flex-1 rounded-lg text-[14.5px]", view === v ? "bg-surface-3 font-medium text-fg" : "text-muted")}
              >
                {v === "chat" ? "Orchestrator" : `Devices${lanes.length ? ` (${lanes.length})` : ""}`}
                {v === "devices" && lanes.some((l) => l.items.some((i) => i.kind === "permission" && i.state === "pending")) && (
                  <span className="ml-2 inline-block size-2 rounded-full bg-warn" aria-label="Needs approval" />
                )}
              </button>
            ))}
          </div>
        )}
        <div className={clsx("min-h-0 flex-1", phone && view === "devices" && "hidden")}>
          <SessionView key={task.id} session={task} compactHeader />
        </div>
      </div>
      {(phone ? view === "devices" : !lanesHidden) && (
        <aside className="flex max-h-[45%] shrink-0 flex-col overflow-y-auto border-t border-border bg-bg p-4 lg:max-h-none lg:w-[44%] lg:max-w-[640px] lg:border-t-0 phone:max-h-none phone:min-h-0 phone:flex-1 phone:border-t-0 phone:p-3 phone:pb-[calc(env(safe-area-inset-bottom)+0.75rem)]">
          <h2 className="mb-3 px-1 text-[12px] font-medium uppercase tracking-[0.06em] text-muted phone:hidden">Devices</h2>
          {lanes.length === 0 ? (
            <p className="px-1 text-[14px] leading-relaxed text-muted">{task.status === "ended" ? "No device was used." : "No devices working yet."}</p>
          ) : (
            <div className="flex flex-col gap-3">
              {lanes.map((s) => (
                <Lane key={s.id} s={s} />
              ))}
            </div>
          )}
        </aside>
      )}
      {confirm === "end" && (
        <Modal title="End this task?" onClose={() => setConfirm(null)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">
            {lanes.length === 0 ? "The orchestrator stops" : `The orchestrator and ${lanes.length === 1 ? "its device chat" : `its ${lanes.length} device chats`} stop`}.
          </p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setConfirm(null)}>Cancel</Button>
            <Button
              variant="danger"
              onClick={() => {
                setConfirm(null);
                void send("session_close");
              }}
            >
              End task
            </Button>
          </div>
        </Modal>
      )}
      {confirm === "delete" && (
        <Modal title="Delete this task?" onClose={() => setConfirm(null)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">The task and its device chats are deleted for good.</p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setConfirm(null)}>Cancel</Button>
            <Button
              variant="danger"
              onClick={() => {
                setConfirm(null);
                void remove();
              }}
            >
              Delete task
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

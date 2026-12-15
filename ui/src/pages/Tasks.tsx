import clsx from "clsx";
import { Sparkles } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { Composer } from "../components/Chat";
import { Badge, Button, Empty, Field, PageHeader, StatusDot, inputClass } from "../components/ui";
import { core } from "../core";
import type { TaskSpec } from "../generated/TaskSpec";
import { type SessionState, liveDevices, useStore } from "../lib/store";
import { SessionView } from "./DevicePage";

export function TaskList() {
  const tasks = useStore((s) =>
    Object.values(s.sessions)
      .filter((x) => x.task)
      .sort((a, b) => b.created - a.created),
  );
  return (
    <div className="mx-auto max-w-3xl px-8 py-8">
      <PageHeader
        title="Tasks"
        subtitle="One request, several devices. The orchestrator splits the work and reports back."
        actions={
          <Link to="/tasks/new" className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-3.5 text-[14px] font-medium text-accent-fg hover:brightness-110">
            <Sparkles className="size-4" /> New task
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
              <span className="text-[13px] text-muted">{t.task!.devices.length} devices</span>
            </Link>
          ))}
        </div>
      )}
    </div>
  );
}

export function NewTask() {
  const devices = useStore(liveDevices);
  // Devices that may host tasks; default to an online one that's least busy.
  const hosts = useStore((s) =>
    (s.roster?.endpoints ?? [])
      .filter((e) => e.role === "device" && e.orchestratorHost && !e.revoked)
      .map((e) => ({ id: e.id, name: e.name, online: s.online.has(e.id), busy: Object.values(s.deviceLive[e.id] ?? {}).length }))
      .sort((a, b) => Number(b.online) - Number(a.online) || a.busy - b.busy),
  );
  const [hostId, setHostId] = useState("");
  const host = hosts.find((h) => h.id === hostId) ?? hosts[0];
  const hostInfo = useStore((s) => (host ? s.info[host.id] : undefined));
  const info = useStore((s) => s.info);
  const notes = useStore((s) => s.notes);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [agent, setAgent] = useState("");
  const [maxSessions, setMaxSessions] = useState(6);
  const [maxMinutes, setMaxMinutes] = useState(60);
  const navigate = useNavigate();

  const candidates = devices.filter((d) => d.id !== host?.id);
  const hostAgents = hostInfo?.agents ?? [];
  // The built-in orchestrator is the natural choice when it's set up.
  const chosenAgent = (hostAgents.some((a) => a.id === agent) ? agent : "") || hostAgents.find((a) => a.id === "volery-orchestrator")?.id || hostAgents[0]?.id || "";

  if (!host) {
    return (
      <div className="mx-auto max-w-3xl px-8 py-8">
        <PageHeader title="New task" />
        <Empty title="Let a device host tasks first">
          Tasks are coordinated by an orchestrator on one of your devices (ideally always on). Open a device's settings and choose “Let this device host tasks”.
        </Empty>
      </div>
    );
  }

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-6 px-8 py-8">
      <PageHeader title="New task" subtitle={`Coordinated by ${host.name}${host.online ? "" : " (offline: it starts when the device is back)"}.`} />
      <div>
        <div className="text-[13.5px] font-medium">Devices it may use</div>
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
                className={clsx("flex items-center gap-3 rounded-xl border px-4 py-3 text-left transition-colors", on ? "border-accent bg-accent-soft" : "border-border bg-surface hover:border-border-strong")}
                aria-pressed={on}
              >
                <input type="checkbox" readOnly checked={on} className="pointer-events-none accent-[var(--accent)]" tabIndex={-1} />
                <div className="min-w-0 flex-1">
                  <div className="text-[14.5px] font-medium">{d.name}</div>
                  <div className="truncate text-[12.5px] text-muted">{(info[d.id]?.agents ?? []).map((a) => a.name).join(", ") || "no agents reported"}</div>
                </div>
              </button>
            );
          })}
          {candidates.length === 0 && <p className="text-[14px] text-muted">Add another device to give the orchestrator something to coordinate.</p>}
        </div>
      </div>
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        {hosts.length > 1 && (
          <Field label="Coordinated by">
            <select className={inputClass} value={host.id} onChange={(e) => setHostId(e.target.value)}>
              {hosts.map((h) => (
                <option key={h.id} value={h.id}>
                  {h.name}
                  {h.online ? (h.busy ? ` · ${h.busy} running` : "") : " · offline"}
                </option>
              ))}
            </select>
          </Field>
        )}
        <Field label={`Orchestrator agent on ${host.name}`}>
          <select className={inputClass} value={chosenAgent} onChange={(e) => setAgent(e.target.value)}>
            {hostAgents.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Max device chats">
          <input className={inputClass} type="number" min={1} max={50} value={maxSessions} onChange={(e) => setMaxSessions(Number(e.target.value) || 1)} />
        </Field>
        <Field label="Time limit (minutes)">
          <input className={inputClass} type="number" min={1} max={1440} value={maxMinutes} onChange={(e) => setMaxMinutes(Number(e.target.value) || 1)} />
        </Field>
      </div>
      <Composer
        disabled={![...picked].some((id) => id !== host.id) || !chosenAgent}
        placeholder={picked.size === 0 ? "Pick at least one device first" : "Describe the task…"}
        onSend={async (text) => {
          const task: TaskSpec = {
            task_id: crypto.randomUUID(),
            devices: [...picked].filter((id) => id !== host.id).map((id) => ({
              id,
              name: devices.find((d) => d.id === id)?.name ?? id,
              notes: notes[id] ?? "",
              agents: (info[id]?.agents ?? []).map((a) => a.id),
            })),
            max_sessions: maxSessions,
            max_minutes: maxMinutes,
            grant: null, // signed by the core when the task is sent
          };
          const { session } = await core.openSession({ device: host.id, agent: chosenAgent, cwd: "", title: text.split("\n")[0].slice(0, 80), prompt: text, task });
          navigate(`/tasks/${session}`);
        }}
      />
      <p className="text-[13px] leading-relaxed text-muted">
        Each device's own agent does the work there. Risky steps still need your approval. What devices report back is treated as data, not instructions.
      </p>
    </div>
  );
}

function Lane({ s }: { s: SessionState }) {
  const name = useStore((st) => st.roster?.endpoints.find((e) => e.id === s.device)?.name ?? "Device");
  const waiting = s.items.some((i) => i.kind === "permission" && i.state === "pending");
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
  const lanes = useMemo(() => children.filter(Boolean), [children]);
  if (!task) return <div className="p-8 text-muted">Task not found (it may still be loading).</div>;

  return (
    <div className="flex h-full">
      <div className="flex min-w-0 flex-1 flex-col border-r border-border">
        <header className="flex h-14 shrink-0 items-center gap-3 border-b border-border px-6">
          <Sparkles className="size-4 text-accent" />
          <div className="min-w-0">
            <h1 className="truncate text-[15px] font-semibold">{task.title}</h1>
            <p className="text-[12.5px] text-muted">Orchestrated by {hostName} · {task.task?.devices.map((d) => d.name).join(", ")}</p>
          </div>
          <span className="flex-1" />
          {task.status === "working" && (
            <Button size="sm" onClick={() => void Promise.all([task.id, ...childIds].map((id) => core.sendInSession(id, { type: "cancel" }).catch(() => {})))}>
              Stop everything
            </Button>
          )}
        </header>
        <div className="min-h-0 flex-1">
          <SessionView session={task} compactHeader />
        </div>
      </div>
      <aside className="flex w-[44%] max-w-[640px] shrink-0 flex-col overflow-y-auto bg-bg p-4">
        <h2 className="mb-3 px-1 text-[12px] font-medium uppercase tracking-[0.06em] text-muted">Devices</h2>
        {lanes.length === 0 ? (
          <p className="px-1 text-[14px] leading-relaxed text-muted">The orchestrator hasn't started work on any device yet.</p>
        ) : (
          <div className="flex flex-col gap-3">
            {lanes.map((s) => (
              <Lane key={s.id} s={s} />
            ))}
          </div>
        )}
      </aside>
    </div>
  );
}

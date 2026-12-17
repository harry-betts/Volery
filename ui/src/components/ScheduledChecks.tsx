// Device settings > Scheduled checks: questions the device asks one of its
// agents on a schedule, read-only, alerting only when something's wrong.

import clsx from "clsx";
import { CalendarClock, CheckCircle2, CircleAlert, Pencil, Play, Plus, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router";
import { core } from "../core";
import { liveDevices, timeAgo, toast, useStore } from "../lib/store";
import { Button, Field, Modal, Spinner, inputClass } from "./ui";

type Schedule = {
  id: string;
  name: string;
  prompt: string;
  agent: string;
  at: string | null;
  every_hours: number | null;
  only_problems: boolean;
  enabled: boolean;
  last_run: number | null;
  last_result: "ok" | "problem" | "unclear" | "failed" | null;
  last_summary: string | null;
  last_session: string | null;
  /** Past runs, newest first (voleryd 0.1.17+). */
  history?: { at: number; result: string; summary: string; session: string }[];
};

/** "08:00" on a clock `offset` seconds east of UTC, as the time on this computer. */
function hereTime(at: string, offset: number) {
  const [h, m] = at.split(":").map(Number);
  const d = new Date();
  d.setUTCHours(0, h * 60 + m - Math.round(offset / 60), 0, 0);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

const HEALTH_CHECK =
  "Check this machine's health: disk space, memory, failed services, recent errors in the system logs, and whether system updates are waiting. Say briefly what you found.";

function when(s: Pick<Schedule, "at" | "every_hours">, offset: number | null) {
  if (s.at) {
    const here = offset === null ? s.at : hereTime(s.at, offset);
    return here === s.at ? `Every day at ${s.at}` : `Every day at ${here} your time (${s.at} on the device)`;
  }
  return s.every_hours === 1 ? "Every hour" : `Every ${s.every_hours} hours`;
}

function errText(e: unknown) {
  return e instanceof Error ? e.message : String(e);
}

export function ScheduledChecks({ id, online, admin }: { id: string; online: boolean; admin: boolean }) {
  const [list, setList] = useState<Schedule[] | null>(null);
  const [offset, setOffset] = useState<number | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<Schedule | null>(null);
  const [tooOld, setTooOld] = useState(false);
  const [editing, setEditing] = useState<Partial<Schedule> | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const r = (await core.rpc(id, "schedule.list")) as { schedules: Schedule[]; utcOffset?: number };
      setList(r.schedules);
      setOffset(r.utcOffset ?? null);
      setFailed(null);
    } catch (e) {
      if (errText(e).includes("doesn't support")) setTooOld(true);
      else setFailed(errText(e));
    }
  }, [id]);
  useEffect(() => {
    if (online) void load();
  }, [online, load]);
  // A run takes a minute or so: look again while one is going.
  useEffect(() => {
    if (!busy?.startsWith("run:")) return;
    const t = window.setInterval(() => void load(), 5000);
    return () => clearInterval(t);
  }, [busy, load]);

  if (!online && !list) return <p className="text-[14px] text-muted">The device is offline.</p>;
  if (tooOld) return <p className="text-[14px] text-muted">This device's voleryd is too old for scheduled checks. It updates itself; check again later.</p>;
  if (!list && failed)
    return (
      <div className="flex flex-wrap items-center gap-3 text-[14px] text-muted">
        <span>Couldn't load the checks: {failed}</span>
        <Button size="sm" onClick={() => void load()}>
          Try again
        </Button>
      </div>
    );
  if (!list)
    return (
      <div className="flex items-center gap-2 text-[14px] text-muted">
        <Spinner /> Asking the device…
      </div>
    );

  const run = async (s: Schedule) => {
    setBusy(`run:${s.id}`);
    try {
      await core.rpc(id, "schedule.run", { id: s.id });
      toast(`${s.name} is running. You'll be told if it finds something.`);
      window.setTimeout(() => setBusy((b) => (b === `run:${s.id}` ? null : b)), 90_000);
    } catch (e) {
      toast(errText(e), "error");
      setBusy(null);
    }
  };
  const remove = async (s: Schedule) => {
    setBusy(`del:${s.id}`);
    try {
      await core.rpc(id, "schedule.remove", { id: s.id });
      await load();
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex flex-col gap-3">
      {list.length === 0 ? (
        <p className="text-[14px] leading-relaxed text-muted">
          The device can ask one of its agents to look things over on a schedule, without changing anything, and tell you only when something's wrong.
        </p>
      ) : (
        <ul className="divide-y divide-border rounded-lg border border-border">
          {list.map((s) => (
            <li key={s.id} className="flex flex-wrap items-center gap-3 px-3.5 py-3">
              <CalendarClock className={clsx("size-4 shrink-0", s.enabled ? "text-accent" : "text-muted")} />
              <div className="min-w-0 flex-1">
                <div className="text-[14.5px] font-medium">{s.name}</div>
                <div className="text-[12.5px] text-muted">
                  {s.enabled ? when(s, offset) : "Paused"}
                  {s.only_problems ? " · tells you only about problems" : " · tells you every time"}
                </div>
                {s.last_result && (
                  <div className={clsx("mt-1 flex items-center gap-1.5 text-[13px]", s.last_result === "ok" ? "text-fg-soft" : "text-danger")}>
                    {s.last_result === "ok" ? <CheckCircle2 className="size-3.5 text-ok" /> : <CircleAlert className="size-3.5" />}
                    <span className="min-w-0 truncate">{s.last_summary}</span>
                    {s.last_run && <span className="shrink-0 text-muted">· {timeAgo(s.last_run * 1000)}</span>}
                    {s.last_session && (
                      <Link to={`/device/${id}/s/${s.last_session}`} className="shrink-0 text-accent hover:underline">
                        Open
                      </Link>
                    )}
                  </div>
                )}
                {(s.history?.length ?? 0) > 1 && (
                  <details className="mt-1 text-[12.5px] text-muted">
                    <summary className="cursor-pointer hover:text-fg">Earlier runs</summary>
                    <ul className="mt-1 flex flex-col gap-1">
                      {s.history!.slice(1).map((r) => (
                        <li key={`${r.at}:${r.session}`} className="flex items-center gap-1.5">
                          {r.result === "ok" ? <CheckCircle2 className="size-3 shrink-0 text-ok" /> : <CircleAlert className="size-3 shrink-0 text-danger" />}
                          <span className="min-w-0 truncate">{r.summary}</span>
                          <span className="shrink-0">· {timeAgo(r.at * 1000)}</span>
                          {r.session && (
                            <Link to={`/device/${id}/s/${r.session}`} className="shrink-0 text-accent hover:underline">
                              Open
                            </Link>
                          )}
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
              </div>
              {admin && (
                <div className="flex shrink-0 gap-1">
                  <Button size="sm" variant="ghost" disabled={!online || busy === `run:${s.id}`} onClick={() => void run(s)} title="Run it now">
                    {busy === `run:${s.id}` ? <Spinner /> : <Play className="size-4" />} <span className="phone:hidden">Run now</span>
                  </Button>
                  <Button size="icon" variant="ghost" disabled={busy === `del:${s.id}`} onClick={() => setEditing(s)} aria-label={`Change ${s.name}`} title="Change">
                    <Pencil className="size-4" />
                  </Button>
                  <Button size="icon" variant="ghost" disabled={busy === `del:${s.id}`} onClick={() => setDeleting(s)} aria-label={`Delete ${s.name}`} title="Delete">
                    <Trash2 className="size-4" />
                  </Button>
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
      {admin && (
        <div>
          <Button
            disabled={!online}
            onClick={() => setEditing({ name: "Daily health check", prompt: HEALTH_CHECK, at: "08:00", every_hours: null, only_problems: true, enabled: true })}
          >
            <Plus className="size-4" /> Add a check
          </Button>
        </div>
      )}
      {deleting && (
        <Modal title={`Delete ${deleting.name}?`} onClose={() => setDeleting(null)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">The check stops running on this device. The chats from its past runs are kept.</p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setDeleting(null)}>Cancel</Button>
            <Button
              variant="danger"
              onClick={() => {
                const s = deleting;
                setDeleting(null);
                void remove(s);
              }}
            >
              Delete check
            </Button>
          </div>
        </Modal>
      )}
      {editing && (
        <CheckEditor
          device={id}
          offset={offset}
          initial={editing}
          onClose={() => setEditing(null)}
          onSaved={() => {
            setEditing(null);
            void load();
          }}
        />
      )}
    </div>
  );
}

function CheckEditor({
  device,
  offset,
  initial,
  onClose,
  onSaved,
}: {
  device: string;
  offset: number | null;
  initial: Partial<Schedule>;
  onClose: () => void;
  onSaved: () => void;
}) {
  const info = useStore((s) => s.info[device]);
  const devices = useStore(liveDevices);
  const online = useStore((s) => s.online);
  const allInfo = useStore((s) => s.info);
  const agents = (info?.agents ?? []).filter((a) => a.id !== "volery-orchestrator");
  const [name, setName] = useState(initial.name ?? "");
  const [prompt, setPrompt] = useState(initial.prompt ?? "");
  const [daily, setDaily] = useState(!!initial.at || !initial.every_hours);
  const [at, setAt] = useState(initial.at ?? "08:00");
  const [hours, setHours] = useState(initial.every_hours ?? 6);
  const [agent, setAgent] = useState(initial.agent || agents.find((a) => a.signed_in !== false)?.id || agents[0]?.id || "");
  const [onlyProblems, setOnlyProblems] = useState(initial.only_problems ?? true);
  const [enabled, setEnabled] = useState(initial.enabled ?? true);
  const [everywhere, setEverywhere] = useState(false);
  const [saving, setSaving] = useState(false);
  const others = devices.filter((d) => d.id !== device && online.has(d.id));

  const save = async () => {
    setSaving(true);
    const body = (id: string, agentId: string) => ({
      schedule: { id, name, prompt, agent: agentId, at: daily ? at : null, every_hours: daily ? null : hours, only_problems: onlyProblems, enabled },
    });
    try {
      await core.rpc(device, "schedule.save", body(initial.id ?? "", agent));
      // The same check on the other online devices, with the same agent where they have it.
      const failed: string[] = [];
      if (everywhere) {
        for (const d of others) {
          const theirs = (allInfo[d.id]?.agents ?? []).filter((a) => a.id !== "volery-orchestrator");
          const pick = theirs.find((a) => a.id === agent)?.id ?? theirs.find((a) => a.signed_in !== false)?.id ?? "";
          await core.rpc(d.id, "schedule.save", body("", pick)).catch(() => failed.push(d.name));
        }
      }
      if (failed.length) toast(`Saved, but not on ${failed.join(", ")} (its voleryd may be too old).`, "error");
      onSaved();
    } catch (e) {
      toast(errText(e), "error");
      setSaving(false);
    }
  };

  return (
    <Modal title={initial.id ? `Change ${initial.name}` : "Add a scheduled check"} onClose={onClose} wide>
      <div className="flex flex-col gap-4">
        <Field label="Name">
          <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} maxLength={80} />
        </Field>
        <Field label="What to check" hint="It runs read-only: the agent can look but not change anything.">
          <textarea className={`${inputClass} h-28 resize-y py-2`} value={prompt} onChange={(e) => setPrompt(e.target.value)} />
        </Field>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <Field
            label="When"
            hint={daily && offset !== null && at && hereTime(at, offset) !== at ? `The time is on the device's clock: ${hereTime(at, offset)} your time.` : undefined}
          >
            <div className="flex gap-2">
              <select className={inputClass} value={daily ? "daily" : "hours"} onChange={(e) => setDaily(e.target.value === "daily")}>
                <option value="daily">Every day at</option>
                <option value="hours">Every few hours</option>
              </select>
              {daily ? (
                <input type="time" className={`${inputClass} w-32`} value={at} onChange={(e) => setAt(e.target.value)} aria-label="Time of day" />
              ) : (
                <select className={`${inputClass} w-32`} value={hours} onChange={(e) => setHours(Number(e.target.value))} aria-label="How often">
                  {[1, 2, 3, 4, 6, 8, 12].map((n) => (
                    <option key={n} value={n}>
                      {n === 1 ? "1 hour" : `${n} hours`}
                    </option>
                  ))}
                </select>
              )}
            </div>
          </Field>
          <Field label="Agent">
            <select className={inputClass} value={agent} onChange={(e) => setAgent(e.target.value)}>
              {agents.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                  {a.signed_in === false ? " (not signed in)" : ""}
                </option>
              ))}
            </select>
          </Field>
        </div>
        <Field label="Tell me">
          <select className={`${inputClass} sm:max-w-sm`} value={onlyProblems ? "problems" : "always"} onChange={(e) => setOnlyProblems(e.target.value === "problems")}>
            <option value="problems">Only when it finds a problem</option>
            <option value="always">After every run</option>
          </select>
        </Field>
        {initial.id && (
          <label className="flex items-center gap-2 text-[14px]">
            <input type="checkbox" className="accent-[var(--accent)]" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} /> Running (untick to pause it)
          </label>
        )}
        {!initial.id && others.length > 0 && (
          <label className="flex items-center gap-2 text-[14px]">
            <input type="checkbox" className="accent-[var(--accent)]" checked={everywhere} onChange={(e) => setEverywhere(e.target.checked)} /> Also add it to{" "}
            {others.map((d) => d.name).join(", ")}
          </label>
        )}
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={saving || !name.trim() || !prompt.trim() || !agent} onClick={() => void save()}>
            {saving ? <Spinner /> : initial.id ? "Save" : "Add check"}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

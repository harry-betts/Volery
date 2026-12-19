// What agents changed on a device: files edited, deleted or moved, and what
// was refused, newest first, from the device's own log (voleryd 0.1.17+).
// Every command they ran is in the log too, but it's behind "Everything":
// nobody reads those day to day; the log is for when something went wrong.

import clsx from "clsx";
import { ArrowRightLeft, FilePen, ShieldCheck, ShieldX, SquareTerminal, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router";
import { Button, Spinner } from "../components/ui";
import { core } from "../core";
import { toast } from "../lib/store";

type Entry = { at: number; session: string; chat: string; kind: "command" | "edit" | "delete" | "move" | "approval"; summary: string; status: string; detail?: string };

const FILTERS = [
  ["changes", "Changes"],
  ["all", "Everything"],
] as const;
type Filter = (typeof FILTERS)[number][0];

const ICON = { command: SquareTerminal, edit: FilePen, delete: Trash2, move: ArrowRightLeft, approval: ShieldCheck };

/** Changes: files touched, plus anything that failed or was turned down. */
function matches(f: Filter, e: Entry) {
  return f === "all" || e.kind === "edit" || e.kind === "delete" || e.kind === "move" || e.status === "failed" || e.status === "denied";
}

function day(at: number) {
  const d = new Date(at * 1000);
  const today = new Date();
  const yesterday = new Date(Date.now() - 86_400_000);
  if (d.toDateString() === today.toDateString()) return "Today";
  if (d.toDateString() === yesterday.toDateString()) return "Yesterday";
  return d.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long" });
}

export function DeviceActivity({ id, online }: { id: string; online: boolean }) {
  const [entries, setEntries] = useState<Entry[] | null>(null);
  const [tooOld, setTooOld] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [more, setMore] = useState(true);
  const [busy, setBusy] = useState(false);
  const [filter, setFilter] = useState<Filter>("changes");

  const load = useCallback(
    async (before?: number) => {
      setBusy(true);
      setFailed(null);
      try {
        const r = (await core.rpc(id, "activity.list", { limit: 200, ...(before ? { before } : {}) })) as { entries: Entry[] };
        setEntries((e) => (before && e ? [...e, ...r.entries] : r.entries));
        setMore(r.entries.length >= 200);
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        if (msg.includes("doesn't support")) setTooOld(true);
        else {
          setFailed(msg);
          toast(msg, "error");
        }
      } finally {
        setBusy(false);
      }
    },
    [id],
  );
  useEffect(() => {
    if (online) void load();
  }, [online, load]);

  if (!online && !entries) return <p className="p-8 text-center text-[15px] text-muted">The device is offline. Its activity shows when it's back.</p>;
  if (tooOld) return <p className="p-8 text-center text-[15px] text-muted">This device's voleryd is too old to keep an activity log. It updates itself; check again later.</p>;
  if (!entries && failed)
    return (
      <div className="flex flex-wrap items-center gap-3 text-[14px] text-muted">
        <span>Couldn’t load the activity: {failed}</span>
        <Button size="sm" onClick={() => void load()}>
          Try again
        </Button>
      </div>
    );
  if (!entries)
    return (
      <div className="flex items-center justify-center gap-2 p-8 text-[14px] text-muted">
        <Spinner /> Asking the device…
      </div>
    );

  const shown = entries.filter((e) => matches(filter, e));
  const days: [string, Entry[]][] = [];
  for (const e of shown) {
    const d = day(e.at);
    if (days.length && days[days.length - 1][0] === d) days[days.length - 1][1].push(e);
    else days.push([d, [e]]);
  }

  return (
    <div className="mx-auto flex max-w-4xl flex-col gap-5 px-4 py-6 sm:px-6 lg:px-8 lg:py-8 phone:px-3">
      <div role="radiogroup" aria-label="Show" className="flex self-start rounded-lg border border-border bg-surface-2 p-0.5 phone:self-stretch">
        {FILTERS.map(([f, label]) => (
          <button
            key={f}
            type="button"
            role="radio"
            aria-checked={filter === f}
            onClick={() => setFilter(f)}
            className={clsx(
              "h-8 rounded-md px-3 text-[13.5px] font-medium transition-colors phone:h-10 phone:flex-1 phone:px-1",
              filter === f ? "bg-surface text-fg shadow-card" : "text-muted hover:text-fg",
            )}
          >
            {label}
          </button>
        ))}
      </div>
      {days.length === 0 && (
        <p className="rounded-xl border border-dashed border-border-strong px-6 py-12 text-center text-[14.5px] text-muted">
          {entries.length === 0
            ? "Nothing yet. Files agents edit, delete or move on this device show up here."
            : "No files changed or refused yet. “Everything” also lists the commands agents ran."}
        </p>
      )}
      {days.map(([d, list]) => (
        <section key={d}>
          <h2 className="mb-2 text-[12px] font-medium uppercase tracking-[0.06em] text-muted">{d}</h2>
          <ul className="divide-y divide-border overflow-hidden rounded-xl border border-border bg-surface">
            {list.map((e, i) => {
              const Icon = e.kind === "approval" && e.status === "denied" ? ShieldX : ICON[e.kind];
              const bad = e.status === "failed" || e.status === "denied";
              return (
                <li key={`${e.at}-${i}`} className="flex items-start gap-3 px-4 py-2.5">
                  <span className="w-[4.5rem] shrink-0 whitespace-nowrap pt-px text-[12.5px] tabular-nums text-muted">
                    {new Date(e.at * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })}
                  </span>
                  <Icon className={clsx("mt-0.5 size-4 shrink-0", bad ? "text-danger" : "text-muted")} />
                  <div className="min-w-0 flex-1">
                    <code className="block break-all text-[13px] text-fg" title={e.summary}>
                      {e.summary.length > 300 ? `${e.summary.slice(0, 300)}…` : e.summary}
                    </code>
                    <div className="mt-0.5 flex flex-wrap items-center gap-x-1.5 text-[12.5px] text-muted">
                      {e.kind === "approval" ? (
                        <span className={clsx(e.status === "denied" && "text-danger")}>
                          {/* "approved by Laptop" already says it was allowed. */}
                          {e.detail && /^(approved|denied|allowed)\b/i.test(e.detail)
                            ? e.detail[0].toUpperCase() + e.detail.slice(1)
                            : `${e.status === "allowed" ? "Allowed" : "Denied"}${e.detail ? ` · ${e.detail}` : ""}`}
                        </span>
                      ) : (
                        bad && <span className="text-danger">{e.status === "failed" ? "Failed" : e.status}</span>
                      )}
                      {(e.kind === "approval" || bad) && <span>·</span>}
                      <Link to={`/device/${id}/s/${e.session}`} className="truncate hover:text-fg hover:underline">
                        {e.chat || "a chat"}
                      </Link>
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
      {more && entries.length > 0 && (
        <Button className="self-center" variant="ghost" disabled={busy} onClick={() => void load(entries[entries.length - 1].at)}>
          {busy ? <Spinner /> : "Show older"}
        </Button>
      )}
    </div>
  );
}

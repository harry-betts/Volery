import clsx from "clsx";
import { Layers, Cpu, Plus, Server, Sparkles } from "lucide-react";
import { useMemo, useState } from "react";
import { Link, useNavigate } from "react-router";
import { bytes, problemsFor, uptime } from "../lib/health";
import { newChatPath } from "../lib/ios";
import type { NewChatSeed } from "./DevicePage";
import { AddDevice } from "../components/AddDevice";
import { Badge, Button, Empty, Meter, PageHeader, StatusDot } from "../components/ui";
import { liveDevices, pendingApprovals, timeAgo, useStore } from "../lib/store";

function DeviceCard({ id }: { id: string }) {
  const d = useStore((s) => s.roster?.endpoints.find((e) => e.id === id));
  const info = useStore((s) => s.info[id]);
  const online = useStore((s) => s.online.has(id));
  const note = useStore((s) => s.notes[id]);
  const working = useStore((s) => Object.values(s.sessions).some((x) => x.device === id && x.status === "working"));
  const approvals = useStore((s) => pendingApprovals(s).filter((a) => a.session.device === id).length);
  const infos = useStore((s) => s.info);
  const onlineSet = useStore((s) => s.online);
  const problems = useMemo(() => problemsFor(infos, onlineSet, id), [infos, onlineSet, id]);
  const lastChat = useStore((s) =>
    Math.max(
      0,
      ...Object.values(s.sessions)
        .filter((x) => x.device === id && x.agent !== "terminal")
        .map((x) => x.lastActivity),
    ),
  );
  const navigate = useNavigate();
  if (!d) return null;
  const h = info?.health;
  const facts = [
    h?.uptime_secs !== undefined && `Up ${uptime(h.uptime_secs)}`,
    h?.disk_free_bytes !== undefined && `${bytes(h.disk_free_bytes)} free`,
    h?.updates === 0 && "Up to date",
    lastChat > 0 && `Last chat ${timeAgo(lastChat)}`,
  ].filter(Boolean) as string[];
  const Icon = info?.os.toLowerCase().includes("raspberry") ? Cpu : Server;

  return (
    <Link
      to={`/device/${id}`}
      className={clsx("group flex flex-col rounded-xl border border-border bg-surface p-4 shadow-card transition-colors hover:border-border-strong", !online && "opacity-75")}
    >
      <div className="flex items-start gap-3">
        <div className="grid size-10 shrink-0 place-items-center rounded-lg bg-surface-2 text-fg-soft">
          <Icon className="size-5" strokeWidth={1.7} />
        </div>
        <div className="min-w-0 flex-1">
          <h3 className="truncate text-[16px] font-semibold text-fg">{d.name}</h3>
          <p className="truncate text-[13px] text-muted">{info ? `${info.hostname} · ${info.os}` : online ? "Waiting for device details…" : "Offline"}</p>
        </div>
        <div className="flex shrink-0 items-center gap-1.5 pt-1 text-[13px] text-muted">
          <StatusDot online={online} busy={working} />
          {online ? (working ? "Working" : "Online") : info ? `Seen ${timeAgo(info.at)}` : "Offline"}
        </div>
      </div>

      {note && <p className="mt-3 line-clamp-2 text-[14px] leading-relaxed text-fg-soft">{note}</p>}

      {info?.load && (
        <div className="mt-4 flex gap-4">
          <Meter label="CPU" value={info.load.cpu} />
          <Meter label="Memory" value={info.load.mem} />
          <Meter label="Disk" value={info.load.disk} />
        </div>
      )}

      {online && facts.length > 0 && <p className="mt-3 text-[12.5px] text-muted">{facts.join(" · ")}</p>}

      {problems.length > 0 && (
        <ul className="mt-3 flex flex-col gap-1.5">
          {problems.map((p) => (
            <li key={p.id} className="flex items-center gap-2 text-[13px]">
              <span className={clsx("size-2 shrink-0 rounded-full", p.severity === "danger" ? "bg-danger" : p.severity === "warn" ? "bg-warn" : "bg-accent")} />
              <span className={clsx("min-w-0 flex-1 truncate", p.severity === "danger" ? "text-danger" : "text-fg-soft")}>{p.text}</span>
              {p.session && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    navigate(`/device/${id}/s/${p.session}`);
                  }}
                  className="shrink-0 rounded-md px-1.5 py-0.5 text-[12.5px] font-medium text-accent hover:bg-accent-soft"
                >
                  See what it found
                </button>
              )}
              {p.prompt && (
                <button
                  type="button"
                  onClick={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    navigate(newChatPath(id), { state: { text: p.prompt, readOnly: true } satisfies NewChatSeed });
                  }}
                  className="shrink-0 rounded-md px-1.5 py-0.5 text-[12.5px] font-medium text-accent hover:bg-accent-soft"
                >
                  Ask an agent
                </button>
              )}
            </li>
          ))}
        </ul>
      )}

      <div className="min-h-4 flex-1" />
      <div className="flex flex-wrap items-center gap-1.5 border-t border-border pt-3">
        {d.orchestratorHost && (
          <Badge tone="accent">
            <Sparkles className="size-3" /> Orchestrator
          </Badge>
        )}
        {(info?.agents ?? []).map((a) => (
          <Badge key={a.id}>{a.name}</Badge>
        ))}
        {info && info.agents.length === 0 && <span className="text-[12.5px] text-muted">No agents found</span>}
        <span className="flex-1" />
        {approvals > 0 && <Badge tone="warn">{approvals} awaiting approval</Badge>}
      </div>
    </Link>
  );
}

export function Devices() {
  const devices = useStore(liveDevices);
  const onlineCount = useStore((s) => liveDevices(s).filter((d) => s.online.has(d.id)).length);
  const synced = useStore((s) => s.roster !== null);
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const [adding, setAdding] = useState(false);

  return (
    <div className="mx-auto max-w-6xl px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
      <PageHeader
        title="Devices"
        subtitle={devices.length ? `${onlineCount} of ${devices.length} device${devices.length === 1 ? "" : "s"} online` : undefined}
        actions={
          devices.length > 0 && (
            <>
              {admin && (
                <Button onClick={() => setAdding(true)}>
                  <Plus className="size-4" /> Add device
                </Button>
              )}
              <Link to="/tasks/new" className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-3.5 text-[14px] font-medium text-accent-fg hover:brightness-110">
                <Layers className="size-4" /> Ask all devices
              </Link>
            </>
          )
        }
      />
      {synced && devices.length === 0 ? (
        <Empty
          title="Add your first device"
          action={
            admin && (
              <Button variant="primary" onClick={() => setAdding(true)}>
                <Plus className="size-4" /> Add a device
              </Button>
            )
          }
        >
          {!admin && "Only admin browsers can add devices."}
        </Empty>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
          {devices.map((d) => (
            <DeviceCard key={d.id} id={d.id} />
          ))}
        </div>
      )}
      {adding && <AddDevice onClose={() => setAdding(false)} />}
    </div>
  );
}

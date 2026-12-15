// Workspace board (DESIGN.md §9): every coding workspace on every online
// device, by what it needs: approval, running, ready for review, idle.

import clsx from "clsx";
import { FolderGit2, FolderOpen, GitBranch, Plus, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Link, useNavigate } from "react-router";
import { AddDevice } from "../components/AddDevice";
import { FolderPicker } from "../components/DeviceTools";
import { Composer } from "../components/Chat";
import { type WorkspaceRow, errText, listWorkspaces } from "../components/Workspace";
import { Button, Empty, Field, Modal, PageHeader, Spinner, StatusDot, inputClass } from "../components/ui";
import { core } from "../core";
import { liveDevices, pendingApprovals, timeAgo, toast, useStore } from "../lib/store";

type Item = WorkspaceRow & { device: string };
type Column = "approval" | "running" | "review" | "idle";

const COLUMNS: { id: Column; title: string; hint: string }[] = [
  { id: "approval", title: "Needs approval", hint: "An agent is waiting for you" },
  { id: "running", title: "Running", hint: "Agents at work" },
  { id: "review", title: "Ready for review", hint: "Changes or commits to look at" },
  { id: "idle", title: "Idle", hint: "No changes yet" },
];

function basename(p: string) {
  return p.split("/").filter(Boolean).pop() ?? p;
}

function NewWorkspace({ onClose }: { onClose: () => void }) {
  const devices = useStore(liveDevices);
  const online = useStore((s) => s.online);
  const info = useStore((s) => s.info);
  const first = devices.find((d) => online.has(d.id))?.id ?? devices[0]?.id ?? "";
  const [device, setDevice] = useState(first);
  const [repo, setRepo] = useState("");
  const [branch, setBranch] = useState("");
  const [agent, setAgent] = useState("");
  const [picking, setPicking] = useState(false);
  const navigate = useNavigate();
  const agents = (info[device]?.agents ?? []).filter((a) => a.id !== "volery-orchestrator");
  const chosen = agents.some((a) => a.id === agent) ? agent : (agents[0]?.id ?? "");

  return (
    <Modal title="New workspace" onClose={onClose} wide>
      <p className="mb-4 text-[14px] leading-relaxed text-muted">
        The agent works on its own branch in a separate copy of the repository folder, so your copy isn't touched and several agents can work at once.
      </p>
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Field label="Device">
          <select className={inputClass} value={device} onChange={(e) => setDevice(e.target.value)}>
            {devices.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
                {online.has(d.id) ? "" : " (offline)"}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Agent">
          <select className={inputClass} value={chosen} onChange={(e) => setAgent(e.target.value)}>
            {agents.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Repository">
          <div className="flex gap-2">
            <input className={inputClass} value={repo} onChange={(e) => setRepo(e.target.value)} placeholder="~/code/project" spellCheck={false} />
            <Button disabled={!online.has(device)} onClick={() => setPicking(true)} title="Browse folders on the device">
              <FolderOpen className="size-4" />
            </Button>
          </div>
        </Field>
        <Field label="Branch (new or existing)">
          <div className="relative">
            <GitBranch className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" />
            <input className={clsx(inputClass, "pl-9")} value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="feature/better-search" spellCheck={false} />
          </div>
        </Field>
      </div>
      <div className="mt-5">
        <Composer
          autoFocus
          disabled={!repo.trim() || !branch.trim() || !chosen}
          placeholder={!repo.trim() || !branch.trim() ? "Choose a repository and a branch first" : "What should the agent do?"}
          onSend={async (text) => {
            const { session } = await core.openSession({
              device,
              agent: chosen,
              cwd: repo.trim(),
              title: text.split("\n")[0].slice(0, 80),
              prompt: text,
              workspace: { id: "", branch: branch.trim() },
            });
            onClose();
            navigate(`/device/${device}/s/${session}`);
          }}
        />
      </div>
      {picking && (
        <FolderPicker
          device={device}
          start={repo}
          onClose={() => setPicking(false)}
          onPick={(p) => {
            setRepo(p);
            setPicking(false);
          }}
        />
      )}
    </Modal>
  );
}

export function Workspaces() {
  const devices = useStore(liveDevices);
  const online = useStore((s) => s.online);
  const names = useStore((s) => Object.fromEntries((s.roster?.endpoints ?? []).map((e) => [e.id, e.name])));
  const sessions = useStore((s) => s.sessions);
  const waiting = useStore((s) => new Set(pendingApprovals(s).map((a) => a.session.id)));
  const [items, setItems] = useState<Item[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [creating, setCreating] = useState(false);
  const [adding, setAdding] = useState(false);
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const offline = devices.filter((d) => !online.has(d.id)).map((d) => d.name);

  const onlineIds = devices
    .filter((d) => online.has(d.id))
    .map((d) => d.id)
    .join(",");
  const load = useCallback(() => {
    const ids = onlineIds ? onlineIds.split(",") : [];
    setBusy(true);
    Promise.all(
      ids.map((d) =>
        listWorkspaces(d).then(
          (rows) => rows.map((r) => ({ ...r, device: d })),
          () => [] as Item[],
        ),
      ),
    )
      .then(
        (all) => setItems(all.flat()),
        (e) => toast(errText(e), "error"),
      )
      .finally(() => setBusy(false));
  }, [onlineIds]);
  useEffect(load, [load]);

  const column = (it: Item): Column => {
    const ss = it.workspace.sessions;
    if (ss.some((s) => waiting.has(s))) return "approval";
    if (ss.some((s) => sessions[s]?.status === "working")) return "running";
    if (it.changed > 0 || it.commits > 0) return "review";
    return "idle";
  };

  return (
    <div className="flex h-full flex-col px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
      <PageHeader
        title="Workspaces"
        subtitle="Coding work on your devices, each on its own branch."
        actions={
          onlineIds && (
            <div className="flex gap-2">
              <Button size="sm" variant="ghost" onClick={load} disabled={busy} title="Refresh" aria-label="Refresh">
                <RefreshCw className={clsx("size-4", busy && "animate-spin")} />
              </Button>
              <Button size="sm" variant="primary" onClick={() => setCreating(true)}>
                <Plus className="size-4" /> New workspace
              </Button>
            </div>
          )
        }
      />
      {onlineIds && offline.length > 0 && items !== null && items.length > 0 && (
        <p className="mb-3 text-[13px] text-muted">Not shown: workspaces on {offline.join(", ")} (offline).</p>
      )}
      {devices.length === 0 ? (
        <Empty
          title="No devices yet"
          action={
            admin && (
              <Button variant="primary" onClick={() => setAdding(true)}>
                <Plus className="size-4" /> Add a device
              </Button>
            )
          }
        >
          In a workspace, an agent works on its own branch of a git repository on one of your devices. Add a device first.
        </Empty>
      ) : items === null ? (
        <Spinner />
      ) : items.length === 0 ? (
        <Empty
          title="No workspaces yet"
          action={
            onlineIds && (
              <Button onClick={() => setCreating(true)}>
                <Plus className="size-4" /> New workspace
              </Button>
            )
          }
        >
          {onlineIds
            ? `Start one to have an agent work on a branch of a repository.${offline.length ? ` Workspaces on ${offline.join(", ")} show when ${offline.length === 1 ? "it's" : "they're"} online.` : ""}`
            : `Your devices are offline. Their workspaces show up here when they're back.`}
        </Empty>
      ) : (
        <div className="grid min-h-0 flex-1 grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-4">
          {COLUMNS.map((c) => {
            const list = items.filter((it) => column(it) === c.id);
            return (
              <section key={c.id} className="flex min-h-0 flex-col rounded-xl border border-border bg-surface">
                <header className="border-b border-border px-4 py-3">
                  <div className="flex items-center gap-2 text-[14px] font-semibold">
                    {c.title} <span className="text-[12.5px] font-normal tabular-nums text-muted">{list.length}</span>
                  </div>
                  <div className="text-[12.5px] text-muted">{c.hint}</div>
                </header>
                <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-2">
                  {list.map((it) => {
                    const last = it.workspace.sessions[it.workspace.sessions.length - 1];
                    const s = last ? sessions[last] : undefined;
                    return (
                      <Link
                        key={it.workspace.id}
                        to={last ? `/device/${it.device}/s/${last}` : `/device/${it.device}`}
                        className="rounded-lg border border-border bg-bg/40 p-3 transition-colors hover:border-border-strong"
                      >
                        <div className="flex items-center gap-2">
                          <FolderGit2 className="size-4 shrink-0 text-muted" />
                          <span className="min-w-0 flex-1 truncate text-[14px] font-medium">{basename(it.workspace.repo)}</span>
                          {s && <StatusDot online={s.status !== "ended"} busy={s.status === "working"} />}
                        </div>
                        <div className="mt-1 truncate font-mono text-[12.5px] text-fg-soft">{it.workspace.branch}</div>
                        {s?.title && <div className="mt-1 truncate text-[13px] text-muted">{s.title}</div>}
                        <div className="mt-2 flex items-center gap-2 text-[12px] text-muted">
                          <span>{names[it.device] ?? "device"}</span>
                          <span>·</span>
                          <span>
                            {it.changed} changed · {it.commits} commit{it.commits === 1 ? "" : "s"}
                          </span>
                          <span className="flex-1" />
                          <span>{timeAgo(s?.lastActivity ?? it.workspace.created)}</span>
                        </div>
                      </Link>
                    );
                  })}
                </div>
              </section>
            );
          })}
        </div>
      )}
      {adding && <AddDevice onClose={() => setAdding(false)} />}
      {creating && (
        <NewWorkspace
          onClose={() => {
            setCreating(false);
            setTimeout(load, 1500);
          }}
        />
      )}
    </div>
  );
}

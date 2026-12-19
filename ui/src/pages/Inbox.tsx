import { core } from "../core";
// Home: everything that needs you, across all devices, most urgent first.
// Needs approval → waiting for your reply → running → recently finished.

import clsx from "clsx";
import { useMemo, useEffect } from "react";
import { CheckCheck, ChevronRight, Inbox as InboxIcon, Layers, SquarePen, X } from "lucide-react";
import { Link } from "react-router";
import { attention, problemHint, problemLink } from "../lib/health";
import { PermissionCard } from "../components/Chat";
import { useNewChat } from "../components/NewChat";
import { Button, Empty, PageHeader, StatusDot } from "../components/ui";
import {
  type SessionState,
  type State,
  clearFromInbox,
  endpointName,
  isChat,
  isCleared,
  isUnread,
  liveDevices,
  lastAgentText,
  markSeen,
  pendingApprovals,
  timeAgo,
  useStore,
} from "../lib/store";

const RECENT_DAYS = 7;

/** A task's device chats: how many, and how many are working. */
function laneCounts(s: State, task: string): [number, number] {
  let n = 0;
  let working = 0;
  for (const c of Object.values(s.sessions)) {
    if (c.origin?.orchestrator_session !== task) continue;
    n++;
    if (c.status === "working") working++;
  }
  return [n, working];
}

function groups(s: State) {
  // A task's device chats show in the task itself (their approvals still come here).
  const all = Object.values(s.sessions)
    // Scheduled checks show under "Needs attention" when they find something, not as chats.
    .filter((x) => isChat(x) && !x.origin?.orchestrator_session && !x.schedule)
    .sort((a, b) => b.lastActivity - a.lastActivity);
  const waitingIds = new Set(pendingApprovals(s).map((a) => a.session.id));
  const recentCut = Date.now() - RECENT_DAYS * 86_400_000;
  const reply: SessionState[] = [];
  const running: SessionState[] = [];
  const finished: SessionState[] = [];
  for (const x of all) {
    if (waitingIds.has(x.id) || isCleared(s, x)) continue;
    if (x.status === "working" || (x.task && laneCounts(s, x.id)[1] > 0)) running.push(x);
    else if (x.status === "idle" && isUnread(s, x)) reply.push(x);
    else if (x.lastActivity > recentCut) finished.push(x);
  }
  return { reply, running, finished: finished.slice(0, 30) };
}

function Row({ x, clearable }: { x: SessionState; clearable?: boolean }) {
  const device = useStore((s) => endpointName(s, x.device));
  const unread = useStore((s) => isUnread(s, x));
  const [lanes, working] = useStore((s) => (x.task ? laneCounts(s, x.id) : [0, 0]));
  const preview = working > 0 ? `${working} of ${lanes} device chat${lanes === 1 ? "" : "s"} working` : lastAgentText(x).replace(/\s+/g, " ").trim();
  return (
    <div className="group relative">
      <Link
        to={x.task ? `/tasks/${x.id}` : `/device/${x.device}/s/${x.id}`}
        className={clsx("flex items-start gap-3 rounded-xl px-3 py-2.5 transition-colors hover:bg-surface-2 active:bg-surface-3 phone:py-3", clearable && "pr-11")}
      >
        <span className="pt-1.5">
          <StatusDot online={x.status !== "ended"} busy={x.status === "working" || working > 0} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex items-baseline gap-2">
            <span className={clsx("min-w-0 flex-1 truncate text-[14.5px] phone:text-[16px]", unread ? "font-semibold text-fg" : "text-fg-soft")}>{x.title || "Untitled chat"}</span>
            <span className="shrink-0 text-[12.5px] tabular-nums text-muted">{timeAgo(x.lastActivity)}</span>
          </div>
          <div className="flex items-center gap-1.5 text-[13px] text-muted phone:text-[14px]">
            {x.task && <Layers className="size-3.5 shrink-0 text-accent" />}
            <span className="shrink-0">{x.task ? `${x.task.devices.length} device${x.task.devices.length === 1 ? "" : "s"}` : device}</span>
            {preview && (
              <>
                <span>·</span>
                <span className="truncate">{preview}</span>
              </>
            )}
          </div>
        </div>
        {unread && <span className="mt-2 size-2 shrink-0 rounded-full bg-accent" aria-label="Unread" />}
      </Link>
      {clearable && (
        <button
          type="button"
          onClick={() => clearFromInbox([x.id])}
          className="absolute right-2 top-1/2 grid size-8 -translate-y-1/2 place-items-center rounded-lg text-muted opacity-0 transition-opacity hover:bg-surface-3 hover:text-fg focus-visible:opacity-100 group-hover:opacity-100 [@media(hover:none)]:opacity-70"
          aria-label={`Clear “${x.title || "Untitled chat"}” from the inbox`}
          title="Clear from the inbox"
        >
          <X className="size-4" />
        </button>
      )}
    </div>
  );
}

function Section({ title, count, children }: { title: string; count: number; children: React.ReactNode }) {
  if (count === 0) return null;
  return (
    <section className="flex flex-col gap-1">
      <h2 className="mb-1 flex items-center gap-2 px-3 text-[12.5px] font-medium uppercase tracking-[0.06em] text-muted">
        {title} <span className="tabular-nums">{count}</span>
      </h2>
      {children}
    </section>
  );
}

export function Inbox() {
  const approvals = useStore(pendingApprovals);
  // A device's approval report has no diff: load the chat's messages, so what's approved is shown in full.
  const unloaded = approvals
    .filter((a) => a.item.id === `${a.session.id}:${a.item.requestId}`)
    .map((a) => a.session.id)
    .join(" ");
  useEffect(() => {
    for (const id of new Set(unloaded.split(" ").filter(Boolean))) void core.loadHistory(id).catch(() => {});
  }, [unloaded]);
  const names = useStore((s) => Object.fromEntries((s.roster?.endpoints ?? []).map((e) => [e.id, e.name])));
  const g = useStore((s) => {
    const r = groups(s);
    return [r.reply, r.running, r.finished] as const;
  });
  const [reply, running, finished] = g;
  const hasDevices = useStore((s) => (s.roster?.endpoints ?? []).some((e) => e.role === "device" && !e.revoked));
  const devices = useStore(liveDevices);
  const infos = useStore((s) => s.info);
  const onlineSet = useStore((s) => s.online);
  const problems = useMemo(
    () =>
      attention(
        infos,
        onlineSet,
        devices.map((d) => d.id),
      ),
    [infos, onlineSet, devices],
  );
  const empty = problems.length + approvals.length + reply.length + running.length + finished.length === 0;
  const [startChat, newChatDialog] = useNewChat();

  return (
    <div className="mx-auto max-w-3xl px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
      <PageHeader
        title="Inbox"
        actions={
          <>
            {reply.length > 0 && (
              <Button size="sm" variant="ghost" onClick={() => reply.forEach((x) => markSeen(x.id, x.lastActivity))}>
                <CheckCheck className="size-4" /> Mark all read
              </Button>
            )}
            {reply.length + finished.length > 0 && (
              <Button size="sm" variant="ghost" onClick={() => clearFromInbox([...reply, ...finished].map((x) => x.id))}>
                <X className="size-4" /> Clear inbox
              </Button>
            )}
          </>
        }
      />
      {empty ? (
        <Empty
          title={hasDevices ? "All caught up" : "Nothing here yet"}
          action={
            hasDevices ? (
              <Button variant="primary" onClick={startChat}>
                <SquarePen className="size-4" /> Ask something
              </Button>
            ) : (
              <Link to="/devices" className="text-[14px] font-medium text-accent hover:underline">
                Add your first device →
              </Link>
            )
          }
        >
          {hasDevices ? "Chats that need you, are running or finished lately show up here." : "Add a computer or server, then look after it with the AI agents on it from here."}
        </Empty>
      ) : null}
      {empty ? null : (
        <div className="flex flex-col gap-8">
          <Section title="Needs attention" count={problems.length}>
            <div className="flex flex-col">
              {problems.map((p) => {
                const l = problemLink(p);
                return (
                  <Link key={p.id} to={l.to} state={l.state} title={problemHint(p)} className="flex items-center gap-3 rounded-lg px-3 py-2.5 hover:bg-surface-2">
                    <span className={clsx("size-2 shrink-0 rounded-full", p.severity === "danger" ? "bg-danger" : "bg-warn")} />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[14.5px] text-fg phone:text-[16px]">{p.text}</div>
                      <div className="text-[13px] text-muted">{devices.find((d) => d.id === p.device)?.name}</div>
                    </div>
                    <ChevronRight className="size-4 shrink-0 text-muted" />
                  </Link>
                );
              })}
            </div>
          </Section>
          <Section title="Needs your approval" count={approvals.length}>
            <div className="flex flex-col gap-5 px-3">
              {approvals.map(({ session, item }) => (
                <div key={item.id}>
                  <Link to={`/device/${session.device}/s/${session.id}`} className="mb-2 block text-[13.5px] text-muted hover:text-fg">
                    <span className="font-medium text-fg-soft">{names[session.device] ?? "Device"}</span> · {session.title || "Chat"}
                  </Link>
                  <PermissionCard it={item} session={session} compact />
                </div>
              ))}
            </div>
          </Section>
          <Section title="Waiting for your reply" count={reply.length}>
            {reply.map((x) => (
              <Row key={x.id} x={x} clearable />
            ))}
          </Section>
          <Section title="Running" count={running.length}>
            {running.map((x) => (
              <Row key={x.id} x={x} />
            ))}
          </Section>
          <Section title={`Recently finished`} count={finished.length}>
            {finished.map((x) => (
              <Row key={x.id} x={x} clearable />
            ))}
          </Section>
        </div>
      )}
      {newChatDialog}
    </div>
  );
}

export { InboxIcon };

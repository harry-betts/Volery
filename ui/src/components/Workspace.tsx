// Coding workspaces (DESIGN.md §9): review the agent's changes with line
// comments that go back to it as one structured prompt, run commands, and
// commit / push / open a PR with the device's own git and gh.

import clsx from "clsx";
import { Archive, CircleCheck, CircleDot, CircleX, ExternalLink, GitBranch, GitCommitHorizontal, MessageSquareText, Play, RefreshCw, Send, Upload, X } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { core } from "../core";
import { sendPrompt } from "./Chat";
import { TerminalView } from "./TerminalView";
import { toast, useStore } from "../lib/store";
import { Button, Spinner, inputClass } from "./ui";

export type Workspace = { id: string; repo: string; branch: string; base: string; path: string; created: number; sessions: string[] };
export type WorkspaceRow = { workspace: Workspace; changed: number; commits: number };

const LONG = 150_000;

export function errText(e: unknown) {
  return e instanceof Error ? e.message : String(e);
}

export async function listWorkspaces(device: string): Promise<WorkspaceRow[]> {
  const r = (await core.rpc(device, "workspace.list")) as { workspaces: WorkspaceRow[] };
  return r.workspaces;
}

/** The workspace a session works in, if any. While none is known it asks
 * again on chat activity and a few times with backoff (the device creates the
 * workspace as the session opens, and early requests can race the connection). */
export function useSessionWorkspace(device: string, session: string, online: boolean, activity: number) {
  const [row, setRow] = useState<WorkspaceRow | null | undefined>(undefined);
  const [attempt, setAttempt] = useState(0);
  const asked = useRef(0);
  const refresh = useCallback(() => {
    if (!online) return;
    asked.current = Date.now();
    listWorkspaces(device).then(
      (rows) => setRow(rows.find((r) => r.workspace.sessions.includes(session)) ?? null),
      () => setRow((r) => r ?? null),
    );
  }, [device, session, online]);
  useEffect(refresh, [refresh, attempt]);
  // Chat activity changes many times a minute, and each look runs git on the device.
  useEffect(() => {
    const t = setTimeout(refresh, Math.max(400, 15_000 - (Date.now() - asked.current)));
    return () => clearTimeout(t);
  }, [refresh, activity]);
  useEffect(() => {
    if (row || !online || attempt >= 4) return;
    const t = setTimeout(() => setAttempt((a) => a + 1), 1500 * 2 ** attempt);
    return () => clearTimeout(t);
  }, [row, online, attempt]);
  return [row, refresh] as const;
}

// ---- review -------------------------------------------------------------------

type DiffLine = { kind: "add" | "del" | "ctx" | "hunk"; text: string; line?: number };
type FileDiff = { file: string; lines: DiffLine[] };

/** Unified diff → files with new-file line numbers (for anchoring comments). */
function parse(diff: string): FileDiff[] {
  const out: FileDiff[] = [];
  let n = 0;
  // Header lines only come before a file's first hunk: inside one, "--- x" is a deleted "-- x".
  let inHunk = false;
  for (const raw of diff.split("\n")) {
    if (raw.startsWith("diff --git ")) {
      inHunk = false;
      const m = / b\/(.*)$/.exec(raw);
      out.push({ file: m?.[1] ?? raw.slice(11), lines: [] });
      continue;
    }
    const f = out[out.length - 1];
    if (!f || raw.startsWith("\\ No newline") || (!inHunk && /^(index |--- |\+\+\+ |new file mode|deleted file mode|similarity index|rename (from|to) )/.test(raw))) continue;
    if (raw.startsWith("@@")) {
      inHunk = true;
      n = Number(/\+(\d+)/.exec(raw)?.[1] ?? 1);
      f.lines.push({ kind: "hunk", text: raw });
    } else if (raw.startsWith("+")) f.lines.push({ kind: "add", text: raw.slice(1), line: n++ });
    else if (raw.startsWith("-")) f.lines.push({ kind: "del", text: raw.slice(1) });
    else if (raw.length) f.lines.push({ kind: "ctx", text: raw.slice(1), line: n++ });
  }
  return out;
}

type Comment = { file: string; line: number; code: string; text: string };

function Review({ device, cwd, session, active }: { device: string; cwd: string; session: string; active: boolean }) {
  const [files, setFiles] = useState<FileDiff[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [comments, setComments] = useState<Comment[]>([]);
  const [draft, setDraft] = useState<{ file: string; line: number; code: string; text: string } | null>(null);

  const load = useCallback(() => {
    setBusy(true);
    setError(null);
    core
      .rpc(device, "git.diff", { cwd, base: "workspace" })
      .then(
        (r) => setFiles(parse((r as { diff: string }).diff)),
        (e) => setError(errText(e)),
      )
      .finally(() => setBusy(false));
  }, [device, cwd]);
  // Fresh changes each time the tab is shown (it stays mounted to keep unsent comments).
  useEffect(() => {
    if (active) load();
  }, [load, active]);

  const send = async () => {
    const text =
      "Review comments on your changes. Please address each one:\n\n" + comments.map((c) => `- ${c.file}:${c.line} (\`${c.code.trim().slice(0, 80)}\`): ${c.text}`).join("\n");
    try {
      // One that doesn't go stays in the chat as not sent (Retry there), so it isn't kept here too.
      const sent = await sendPrompt(session, { type: "prompt", text });
      setComments([]);
      if (sent) toast(`Sent ${comments.length} comment${comments.length === 1 ? "" : "s"} to the agent.`);
      else toast("The comments didn't send. Retry from the chat.", "error");
    } catch (e) {
      toast(errText(e), "error");
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-2 border-b border-border px-4 py-2 text-[13px] text-muted">
        <span className="flex-1">{files ? `${files.length} file${files.length === 1 ? "" : "s"} changed` : "Changes"}</span>
        <Button size="sm" variant="ghost" onClick={load} disabled={busy} title="Refresh">
          <RefreshCw className={clsx("size-4", busy && "animate-spin")} />
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        {error && <p className="text-[13.5px] text-danger">{error}</p>}
        {!files && !error && <Spinner />}
        {files?.length === 0 && <p className="py-8 text-center text-[14px] text-muted">No changes yet.</p>}
        <div className="flex flex-col gap-3">
          {files?.map((f) => (
            <div key={f.file} className="shrink-0 overflow-hidden rounded-lg border border-border">
              <div className="border-b border-border bg-surface-2 px-3 py-1.5 font-mono text-[12.5px] text-fg-soft">{f.file}</div>
              <div className="overflow-x-auto font-mono text-[12.5px] leading-[1.55]">
                {f.lines.map((l, i) => {
                  const mine = comments.filter((c) => c.file === f.file && c.line === l.line && l.kind !== "del");
                  const editing = draft && draft.file === f.file && draft.line === l.line && l.kind !== "del";
                  return (
                    <div key={i}>
                      <button
                        type="button"
                        disabled={l.line === undefined}
                        onClick={() => l.line !== undefined && setDraft({ file: f.file, line: l.line, code: l.text, text: "" })}
                        title={l.line !== undefined ? "Comment on this line" : undefined}
                        className={clsx(
                          "group flex w-full whitespace-pre text-left",
                          l.kind === "add" && "bg-ok/10",
                          l.kind === "del" && "bg-danger/10",
                          l.kind === "hunk" && "bg-surface-2 text-muted",
                          l.line !== undefined && "hover:bg-accent-soft",
                        )}
                      >
                        <span className="w-11 shrink-0 select-none pr-2 text-right text-muted">{l.line ?? ""}</span>
                        <span className="w-4 shrink-0 select-none text-muted">{l.kind === "add" ? "+" : l.kind === "del" ? "−" : ""}</span>
                        <span className="pr-3 text-fg">{l.text || " "}</span>
                      </button>
                      {mine.map((c, j) => (
                        <div key={j} className="mx-3 my-1 flex items-start gap-2 rounded-md border border-accent/40 bg-accent-soft px-2.5 py-1.5 font-sans text-[13px]">
                          <MessageSquareText className="mt-0.5 size-3.5 shrink-0 text-accent" />
                          <span className="flex-1 whitespace-pre-wrap">{c.text}</span>
                          <button type="button" onClick={() => setComments(comments.filter((x) => x !== c))} aria-label="Remove comment" className="text-muted hover:text-fg">
                            <X className="size-3.5" />
                          </button>
                        </div>
                      ))}
                      {editing && (
                        <div className="mx-3 my-1.5 flex flex-col gap-2 font-sans">
                          <textarea
                            autoFocus
                            rows={2}
                            value={draft.text}
                            onChange={(e) => setDraft({ ...draft, text: e.target.value })}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && draft.text.trim()) {
                                setComments([...comments, { ...draft, text: draft.text.trim() }]);
                                setDraft(null);
                              } else if (e.key === "Escape") setDraft(null);
                            }}
                            placeholder={`Comment on line ${draft.line}…`}
                            className={clsx(inputClass, "h-auto py-2 text-[13.5px]")}
                          />
                          <div className="flex justify-end gap-2">
                            <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>
                              Cancel
                            </Button>
                            <Button
                              size="sm"
                              disabled={!draft.text.trim()}
                              onClick={() => {
                                setComments([...comments, { ...draft, text: draft.text.trim() }]);
                                setDraft(null);
                              }}
                            >
                              Add comment
                            </Button>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            </div>
          ))}
        </div>
      </div>
      {comments.length > 0 && (
        <div className="flex items-center gap-3 border-t border-border px-4 py-2.5">
          <span className="flex-1 text-[13.5px] text-fg-soft">
            {comments.length} comment{comments.length === 1 ? "" : "s"}
          </span>
          <Button variant="primary" size="sm" onClick={() => void send()}>
            <Send className="size-4" /> Send to agent
          </Button>
        </div>
      )}
    </div>
  );
}

// ---- run ---------------------------------------------------------------------------

function Run({ device, cwd }: { device: string; cwd: string }) {
  const [cmd, setCmd] = useState("");
  const [runs, setRuns] = useState<{ cmd: string; code?: number; output?: string; ms?: number; error?: string }[]>([]);
  const [busy, setBusy] = useState(false);
  const run = async () => {
    const c = cmd.trim();
    if (!c) return;
    setBusy(true);
    setRuns((r) => [{ cmd: c }, ...r].slice(0, 20));
    try {
      const r = (await core.rpc(device, "shell.run", { cwd, command: c, timeoutSecs: 600 }, 620_000)) as { exitCode: number; output: string; ms: number };
      setRuns((rs) => [{ cmd: c, code: r.exitCode, output: r.output, ms: r.ms }, ...rs.slice(1)]);
      setCmd("");
    } catch (e) {
      setRuns((rs) => [{ cmd: c, error: errText(e) }, ...rs.slice(1)]);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <form
        className="flex gap-2 border-b border-border p-3"
        onSubmit={(e) => {
          e.preventDefault();
          void run();
        }}
      >
        <input
          className={clsx(inputClass, "font-mono text-[13.5px]")}
          value={cmd}
          onChange={(e) => setCmd(e.target.value)}
          placeholder="npm test, cargo build, make…"
          spellCheck={false}
        />
        <Button type="submit" variant="primary" disabled={busy || !cmd.trim()}>
          <Play className="size-4" /> Run
        </Button>
      </form>
      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        <div className="flex flex-col gap-3">
          {runs.map((r, i) => (
            <div key={i} className="overflow-hidden rounded-lg border border-border">
              <div className="flex items-center gap-2 border-b border-border bg-surface-2 px-3 py-1.5 font-mono text-[12.5px]">
                <span className="flex-1 truncate">$ {r.cmd}</span>
                {r.code === undefined && !r.error && <Spinner className="size-3.5" />}
                {r.code !== undefined && (
                  <span className={clsx("font-sans text-[12px]", r.code === 0 ? "text-ok" : "text-danger")}>
                    exit {r.code} · {(r.ms! / 1000).toFixed(1)} s
                  </span>
                )}
              </div>
              {(r.output || r.error) && <pre className={clsx("max-h-80 overflow-auto px-3 py-2 text-[12.5px] leading-[1.5]", r.error && "text-danger")}>{r.error ?? r.output}</pre>}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

// ---- git -----------------------------------------------------------------------------

type Pr = { url: string; state: string; title: string; checks: { name: string; status: string; conclusion: string }[] };

function Git(props: { device: string; row: WorkspaceRow; title: string; active: boolean; onArchived: () => void }) {
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  if (!admin) return <p className="p-4 text-[14px] leading-relaxed text-muted">Committing, pushing and archiving a workspace need an admin of this account.</p>;
  return <GitActions {...props} />;
}

function GitActions({ device, row, title, active, onArchived }: { device: string; row: WorkspaceRow; title: string; active: boolean; onArchived: () => void }) {
  const cwd = row.workspace.path;
  const [msg, setMsg] = useState("");
  const [prTitle, setPrTitle] = useState(title);
  const [pr, setPr] = useState<Pr | null | undefined>(undefined);
  const [busy, setBusy] = useState<string | null>(null);
  const [status, setStatus] = useState<{ changed: number; commits: number }>({ changed: row.changed, commits: row.commits });
  // Archiving was refused: uncommitted changes, or the repository is gone (only the folder is left to delete).
  const [discard, setDiscard] = useState<null | "changes" | "repo-gone">(null);

  const refresh = useCallback(() => {
    listWorkspaces(device).then(
      (rows) => {
        const r = rows.find((x) => x.workspace.id === row.workspace.id);
        if (r) setStatus({ changed: r.changed, commits: r.commits });
      },
      () => {},
    );
    core.rpc(device, "gh.pr_status", { cwd }, 70_000).then(
      (r) => setPr((r as { pr: Pr | null }).pr),
      () => setPr(null),
    );
  }, [device, cwd, row.workspace.id]);
  useEffect(() => {
    if (active) refresh();
  }, [refresh, active]);
  // The chat's activity refreshes `row`: follow it (the agent may have changed files).
  useEffect(() => setStatus({ changed: row.changed, commits: row.commits }), [row.changed, row.commits]);

  const act = async (what: string, f: () => Promise<unknown>, done: string) => {
    setBusy(what);
    try {
      await f();
      if (done) toast(done);
      refresh();
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-4">
      <div className="flex items-center gap-2 text-[14px]">
        <GitBranch className="size-4 text-muted" />
        <code className="text-fg">{row.workspace.branch}</code>
        <span className="text-muted">
          · {status.changed} uncommitted file{status.changed === 1 ? "" : "s"} · {status.commits} commit{status.commits === 1 ? "" : "s"} since start
        </span>
      </div>

      <div className="flex flex-col gap-2">
        <div className="text-[13.5px] font-medium">Commit everything</div>
        <textarea className={clsx(inputClass, "h-auto py-2")} rows={2} value={msg} onChange={(e) => setMsg(e.target.value)} placeholder="Commit message" />
        <div className="flex gap-2">
          <Button
            disabled={!!busy || !msg.trim() || status.changed === 0}
            onClick={() => void act("commit", () => core.rpc(device, "git.commit", { cwd, message: msg }, 70_000).then(() => setMsg("")), "Committed.")}
          >
            <GitCommitHorizontal className="size-4" /> {busy === "commit" ? "Committing…" : "Commit"}
          </Button>
          <Button disabled={!!busy || status.commits === 0} onClick={() => void act("push", () => core.rpc(device, "git.push", { cwd }, LONG), "Pushed.")}>
            <Upload className="size-4" /> {busy === "push" ? "Pushing…" : "Push"}
          </Button>
        </div>
      </div>

      <div className="flex flex-col gap-2">
        <div className="text-[13.5px] font-medium">Pull request</div>
        {pr === undefined ? (
          <Spinner />
        ) : pr ? (
          <div className="rounded-lg border border-border p-3">
            <a href={pr.url} target="_blank" rel="noreferrer noopener" className="flex items-center gap-1.5 text-[14px] font-medium text-accent hover:underline">
              {pr.title} <ExternalLink className="size-3.5" />
            </a>
            <div className="mt-0.5 text-[12.5px] uppercase tracking-[0.04em] text-muted">{pr.state}</div>
            {pr.checks.length > 0 && (
              <ul className="mt-2 flex flex-col gap-1 text-[13px]">
                {pr.checks.map((c, i) => {
                  const ok = c.conclusion === "SUCCESS";
                  const bad = ["FAILURE", "ERROR", "CANCELLED", "TIMED_OUT"].includes(c.conclusion);
                  return (
                    <li key={i} className="flex items-center gap-2">
                      {ok ? <CircleCheck className="size-4 text-ok" /> : bad ? <CircleX className="size-4 text-danger" /> : <CircleDot className="size-4 text-warn" />}
                      <span className="flex-1 truncate">{c.name}</span>
                      <span className="text-muted">{(c.conclusion || c.status).toLowerCase()}</span>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        ) : (
          <>
            <input className={inputClass} value={prTitle} onChange={(e) => setPrTitle(e.target.value)} placeholder="Pull request title" />
            <div>
              <Button
                disabled={!!busy || !prTitle.trim()}
                onClick={() => void act("pr", () => core.rpc(device, "gh.pr_create", { cwd, title: prTitle, body: "Opened from Volery." }, LONG), "Pull request opened.")}
              >
                {busy === "pr" ? "Opening…" : "Open pull request"}
              </Button>
              <p className="mt-1.5 text-[12.5px] text-muted">Push your commits first. Needs gh signed in on the device.</p>
            </div>
          </>
        )}
      </div>

      <div className="mt-auto border-t border-border pt-4">
        {discard ? (
          <div className="flex flex-col gap-2 rounded-lg border border-danger/40 bg-danger-soft p-3">
            <p className="text-[13.5px] text-fg-soft">
              {discard === "changes"
                ? "Archiving deletes this workspace's uncommitted changes. Commits are kept."
                : `The repository no longer exists. Archiving deletes ${row.workspace.path} and everything in it.`}
            </p>
            <div className="flex gap-2">
              <Button
                variant="danger"
                disabled={!!busy}
                onClick={() =>
                  void act(
                    "archive",
                    () => core.rpc(device, "workspace.archive", { id: row.workspace.id, force: true }, 70_000).then(onArchived),
                    discard === "changes" ? "Workspace archived. The branch is kept." : "Workspace archived.",
                  )
                }
              >
                {discard === "changes" ? "Discard changes and archive" : "Delete folder and archive"}
              </Button>
              <Button variant="ghost" onClick={() => setDiscard(null)}>
                Cancel
              </Button>
            </div>
          </div>
        ) : (
          <Button
            variant="ghost"
            disabled={!!busy}
            title="Deletes the workspace folder. The branch is kept."
            onClick={() =>
              void act(
                "archive",
                () =>
                  core.rpc(device, "workspace.archive", { id: row.workspace.id }, 70_000).then(onArchived, (e) => {
                    // Ask in place instead of raising an error.
                    const m = errText(e);
                    if (/uncommitted/.test(m)) setDiscard("changes");
                    else if (/no longer exists/.test(m)) setDiscard("repo-gone");
                    else throw e;
                  }),
                "",
              )
            }
          >
            <Archive className="size-4" /> Archive workspace
          </Button>
        )}
      </div>
    </div>
  );
}

// ---- panel ---------------------------------------------------------------------------

type Tab = "review" | "terminal" | "run" | "git";

export function WorkspacePanel({
  device,
  session,
  title,
  row,
  onClose,
  onArchived,
}: {
  device: string;
  session: string;
  title: string;
  row: WorkspaceRow;
  onClose: () => void;
  onArchived: () => void;
}) {
  const [tab, setTab] = useState<Tab>("review");
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  // Tabs stay mounted once opened, so unsent review comments, run history and
  // the terminal survive switching between them.
  const [opened, setOpened] = useState<Set<Tab>>(() => new Set(["review"]));
  const show = (t: Tab) => {
    setTab(t);
    setOpened((o) => (o.has(t) ? o : new Set(o).add(t)));
  };
  const pane = (t: Tab, node: ReactNode) =>
    opened.has(t) && (
      <div className={clsx("min-h-0 flex-1 flex-col", tab === t ? "flex" : "hidden")} key={t}>
        {node}
      </div>
    );
  return (
    // Beside the chat on wide screens; a drawer over it on narrower ones.
    <aside className="fixed inset-y-0 right-0 z-30 flex w-[min(560px,94vw)] shrink-0 flex-col border-l border-border bg-surface shadow-card xl:static xl:z-auto xl:w-[min(560px,40vw)] xl:shadow-none ios:bottom-auto ios:h-[var(--app-h)] ios:pt-[env(safe-area-inset-top)] ios:pb-[env(safe-area-inset-bottom)] phone:w-full phone:border-l-0 [html[data-keyboard]_&]:pb-0">
      <div className="flex h-12 shrink-0 items-center gap-1 border-b border-border px-2">
        {(admin ? (["review", "terminal", "run", "git"] as const) : (["review"] as const)).map((t) => (
          <button
            key={t}
            type="button"
            onClick={() => show(t)}
            className={clsx(
              "h-8 rounded-lg px-3 text-[13.5px] capitalize phone:h-10 phone:px-2.5 phone:text-[14.5px]",
              tab === t ? "bg-surface-3 font-medium text-fg" : "text-fg-soft hover:bg-surface-2",
            )}
          >
            {t}
          </button>
        ))}
        <span className="min-w-0 flex-1 truncate px-2 text-right font-mono text-[12px] text-muted phone:text-transparent" title={row.workspace.path}>
          {row.workspace.branch}
        </span>
        <Button size="sm" variant="ghost" onClick={onClose} aria-label="Close panel">
          <X className="size-4" />
        </Button>
      </div>
      {pane("review", <Review device={device} cwd={row.workspace.path} session={session} active={tab === "review"} />)}
      {pane("terminal", <TerminalView device={device} cwd={row.workspace.path} />)}
      {pane("run", <Run device={device} cwd={row.workspace.path} />)}
      {pane("git", <Git device={device} row={row} title={title} active={tab === "git"} onArchived={onArchived} />)}
    </aside>
  );
}

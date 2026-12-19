import clsx from "clsx";
import {
  ArrowRightLeft,
  ArrowUp,
  Bot,
  Brain,
  CornerDownRight,
  FileText,
  Globe,
  Search,
  Trash2,
  Wrench,
  Check,
  ChevronRight,
  Copy,
  FileDiff,
  ImagePlus,
  ListChecks,
  LoaderCircle,
  Minus,
  MoreHorizontal,
  RotateCcw,
  ShieldAlert,
  Square,
  Terminal,
  X,
  SlidersHorizontal,
  ChevronDown,
  ClipboardList,
} from "lucide-react";
import type { AgentInfo } from "../generated/AgentInfo";
import { labelChoices, optionName, rank } from "../lib/agentOptions";
import { useEffect, useMemo, useRef, useState } from "react";
import type { Attachment } from "../generated/Attachment";
import { hasAnsi, parseAnsi } from "../lib/ansi";
import { lineDiff } from "../lib/diff";
import { highlight } from "../lib/highlight";
import { core } from "../core";
import type { Payload } from "../generated/Payload";
import { type Item, type SessionState, discardFailed, getState, retrySend, toast, useStore } from "../lib/store";
import { Markdown } from "./Markdown";
import { isPhone, isTouch } from "../lib/ios";
import { withdrawnReason } from "./uiLogic";
import { Button } from "./ui";

function Avatar({ who, label }: { who: "user" | "agent" | "orchestrator"; label: string }) {
  return (
    <div
      className={clsx(
        "grid size-7 shrink-0 place-items-center rounded-full text-[11.5px] font-semibold",
        who === "user" && "bg-surface-3 text-fg-soft",
        who === "agent" && "bg-accent-soft text-accent",
        who === "orchestrator" && "bg-warn-soft text-warn",
      )}
      aria-hidden
    >
      {label}
    </div>
  );
}

function when(at: number) {
  if (!at) return "";
  const d = new Date(at);
  const today = new Date();
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === today.toDateString() ? time : `${d.toLocaleDateString([], { month: "short", day: "numeric" })}, ${time}`;
}

function Meta({ name, at }: { name: string; at: number }) {
  return (
    <div className="mb-1 flex items-baseline gap-2 text-[13px]">
      <span className="font-semibold text-fg">{name}</span>
      {at > 0 && (
        <time className="text-[12px] text-muted" dateTime={new Date(at).toISOString()}>
          {when(at)}
        </time>
      )}
    </div>
  );
}

/** Copies text, with a fallback for pages served without HTTPS (no Clipboard API there). */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.append(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    return ok;
  }
}

/** Puts a message back into the message box (to retry or resend it). */
export type Resend = (text: string, images: Attachment[]) => void;

function attachments(it: Extract<Item, { kind: "user" }>): Attachment[] {
  return (it.images ?? []).map((im) => ({ mime_type: im.mime_type, data: im.data, name: null }));
}

/** Sends a prompt into a chat. When it doesn't get to the server, the message
 * stays in the chat marked "Not sent" with Retry and Discard, so this resolves
 * `false` (the caller shouldn't keep a second copy, e.g. a draft to send again).
 * Rejects only when the message never showed up in the chat at all. */
export async function sendPrompt(session: string, payload: Extract<Payload, { type: "prompt" }>): Promise<boolean> {
  const own = (st: ReturnType<typeof getState>) => new Set((st.sessions[session]?.items ?? []).flatMap((i) => (i.kind === "user" && i.localId ? [i.localId] : [])));
  const before = own(getState());
  try {
    await core.sendInSession(session, payload);
    return true;
  } catch (e) {
    // The core reports the failure (marking the message) before it rejects.
    const shown = (getState().sessions[session]?.items ?? []).some((i) => i.kind === "user" && i.send === "failed" && !!i.localId && !before.has(i.localId));
    if (shown) return false;
    throw e;
  }
}

function UserMessage({ it, session, ended }: { it: Extract<Item, { kind: "user" }>; session: string; ended: boolean }) {
  const orch = it.author === "Orchestrator";
  const [busy, setBusy] = useState(false);
  // A first message with images opens the chat with an empty prompt; the images follow.
  if (!it.text && !it.images?.length) return null;
  const failed = it.mine && it.send === "failed" && !!it.localId;
  const pending = it.mine && it.send === "pending";
  return (
    <div className="flex gap-3.5">
      <Avatar who={orch ? "orchestrator" : "user"} label={orch ? "◆" : it.author.slice(0, 1).toUpperCase()} />
      <div className={clsx("min-w-0 flex-1", pending && "opacity-60")}>
        <Meta name={it.author} at={it.at} />
        {it.text && <div className="prose-chat whitespace-pre-wrap">{it.text}</div>}
        {it.images && (
          <div className="mt-2 flex flex-wrap gap-2">
            {it.images.map((im, i) => (
              <img key={i} src={`data:${im.mime_type};base64,${im.data}`} alt="" className="max-h-40 max-w-60 rounded-lg border border-border object-contain" />
            ))}
          </div>
        )}
        {pending && <p className="mt-1.5 text-[12.5px] text-muted">Sending…</p>}
        {failed && (
          <p className="mt-1.5 text-[13px] text-danger">
            Not sent{it.error ? `: ${it.error}` : "."}
            {!ended && (
              <>
                {" "}
                <button
                  type="button"
                  disabled={busy}
                  className="font-medium underline-offset-2 hover:underline disabled:opacity-60"
                  onClick={() => {
                    setBusy(true);
                    void retrySend(session, it.localId!).finally(() => setBusy(false));
                  }}
                >
                  Retry
                </button>
              </>
            )}
            {" · "}
            <button type="button" className="font-medium text-muted underline-offset-2 hover:text-fg hover:underline" onClick={() => discardFailed(session, it.localId!)}>
              Discard
            </button>
          </p>
        )}
      </div>
    </div>
  );
}

// Shown on hover or keyboard focus; always on touch screens (no hover there).
const REVEAL = "opacity-0 transition-opacity focus-visible:opacity-100 [@media(hover:none)]:opacity-100";

/** `agentName` only on the first thing the agent does after a message to it:
 * the rest of its turn continues under that name. */
function AgentMessage({ it, agentName }: { it: Extract<Item, { kind: "agent" }>; agentName: string | null }) {
  const body = useRef<HTMLDivElement>(null);
  const [copied, setCopied] = useState(false);
  // A copy button in the corner of each code block. The Markdown is set as
  // HTML, so the buttons are added after it renders (again when it changes).
  useEffect(() => {
    for (const pre of body.current?.querySelectorAll("pre") ?? []) {
      if (pre.parentElement?.dataset.code) continue;
      const wrap = document.createElement("div");
      wrap.dataset.code = "1";
      wrap.className = "group/code relative";
      pre.replaceWith(wrap);
      wrap.append(pre);
      const b = document.createElement("button");
      b.type = "button";
      b.dataset.copy = "1";
      b.textContent = "Copy";
      b.setAttribute("aria-label", "Copy code");
      b.className = `absolute right-2 top-2 rounded-md border border-border bg-surface px-2 py-0.5 font-sans text-[12px] text-muted hover:text-fg group-hover/code:opacity-100 ${REVEAL}`;
      wrap.append(b);
    }
  }, [it.text]);
  return (
    <div className="group/msg flex gap-3.5">
      {agentName ? <Avatar who="agent" label="AI" /> : <div className="w-7 shrink-0" />}
      <div className="min-w-0 flex-1">
        {agentName && <Meta name={agentName} at={it.at} />}
        <div
          ref={body}
          onClick={(e) => {
            const b = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-copy]");
            const code = b?.parentElement?.querySelector("pre")?.textContent;
            if (!b || code == null) return;
            void copyText(code.replace(/\n$/, "")).then((ok) => {
              b.textContent = ok ? "Copied" : "Couldn't copy";
              setTimeout(() => (b.textContent = "Copy"), 1500);
            });
          }}
        >
          <Markdown text={it.text} />
        </div>
        {it.done && it.text.trim() && (
          <button
            type="button"
            className={clsx("mt-1.5 flex items-center gap-1.5 rounded-md py-0.5 text-[12.5px] text-muted hover:text-fg group-hover/msg:opacity-100", REVEAL)}
            onClick={() =>
              void copyText(it.text).then((ok) => {
                if (!ok) return toast("Couldn't copy to the clipboard.", "error");
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              })
            }
            title="Copy reply"
          >
            {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />} {copied ? "Copied" : "Copy"}
          </button>
        )}
      </div>
    </div>
  );
}

function Thought({ it, nested }: { it: Extract<Item, { kind: "thought" }>; nested?: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <div className={clsx(!nested && "ml-[42px] phone:ml-0")}>
      <button onClick={() => setOpen((o) => !o)} className="flex items-center gap-1.5 text-[13px] text-muted hover:text-fg-soft" aria-expanded={open}>
        <Brain className="size-3.5" /> Thinking <ChevronRight className={clsx("size-3.5 transition-transform", open && "rotate-90")} />
      </button>
      {open && <div className="mt-1.5 whitespace-pre-wrap border-l-2 border-border pl-3 text-[14px] leading-relaxed text-muted">{it.text}</div>}
    </div>
  );
}

function inputSummary(input: unknown): string | null {
  const i = input as Record<string, unknown> | null;
  if (!i || typeof i !== "object") return null;
  const c = i.command;
  if (Array.isArray(c)) return c.join(" ");
  if (typeof c === "string") return c;
  for (const k of ["path", "file_path", "notebook_path", "pattern", "query", "url"]) if (typeof i[k] === "string") return i[k] as string;
  return null;
}

const KIND_ICON: Record<string, typeof Terminal> = {
  read: FileText,
  edit: FileDiff,
  delete: Trash2,
  move: ArrowRightLeft,
  search: Search,
  execute: Terminal,
  think: Brain,
  fetch: Globe,
};

type Output =
  { view: "terminal"; body: string; exit?: number } | { view: "code"; body: string; lang: string } | { view: "markdown"; body: string } | { view: "plain"; body: string };

/** How to show a tool's output. Agents often wrap it in a Markdown fence
 * (Claude sends command output as ```console …```): that's unwrapped. */
export function parseOutput(text: string, toolKind: string): Output {
  const t = text.replace(/\s+$/, "");
  const fence = /^(`{3,}|~{3,})([^\n`]*)\n([\s\S]*?)\n?\1$/.exec(t.trimStart());
  const command = toolKind === "execute";
  if (fence) {
    const lang = fence[2].trim().toLowerCase();
    const body = fence[3];
    if (command || ["console", "shell", "sh", "bash", "terminal", "output", "text", "log"].includes(lang)) return withExit({ view: "terminal", body });
    return lang ? { view: "code", body, lang } : { view: "plain", body };
  }
  if (command) return withExit({ view: "terminal", body: t });
  if (/(^|\n)(```|#{1,6} |\s*[-*] |\s*\d+\. |\|.+\|)|\*\*[^*]+\*\*|`[^`\n]+`/.test(t)) return { view: "markdown", body: t };
  return { view: "plain", body: t };
}

function withExit(o: { view: "terminal"; body: string }): Output {
  const m = /^Exit code (\d+)\n?/.exec(o.body);
  return m ? { view: "terminal", body: o.body.slice(m[0].length), exit: Number(m[1]) } : o;
}

function TerminalText({ text }: { text: string }) {
  if (!hasAnsi(text)) return <>{text}</>;
  return (
    <>
      {parseAnsi(text).map((r, i) => (
        <span
          key={i}
          style={{
            color: r.fg !== undefined ? `var(--term-${r.fg})` : undefined,
            fontWeight: r.bold ? 600 : undefined,
            opacity: r.dim ? 0.7 : undefined,
            fontStyle: r.italic ? "italic" : undefined,
            textDecoration: r.underline ? "underline" : undefined,
          }}
        >
          {r.text}
        </span>
      ))}
    </>
  );
}

const PREVIEW_LINES = 24;

/** A tool's output: a terminal, highlighted code, Markdown or plain text; long ones folded. */
function OutputView({ text, toolKind }: { text: string; toolKind: string }) {
  const out = useMemo(() => parseOutput(text, toolKind), [text, toolKind]);
  const [all, setAll] = useState(false);
  const lines = out.body.split("\n");
  const long = out.view !== "markdown" && lines.length > PREVIEW_LINES + 4;
  const body = long && !all ? lines.slice(0, PREVIEW_LINES).join("\n") : out.body;
  const html = useMemo(() => (out.view === "code" ? highlight(body, out.lang) : ""), [out, body]);
  return (
    <div className="relative">
      {out.view === "terminal" && out.exit !== undefined && <div className="px-4 pt-2.5 text-[12px] font-medium text-danger">Exited with code {out.exit}</div>}
      {out.view === "markdown" ? (
        <div className="max-h-[32rem] overflow-auto px-4 py-3">
          <Markdown text={out.body} className="prose-chat prose-tool" />
        </div>
      ) : out.view === "code" ? (
        <pre className="terminal max-h-[32rem] overflow-auto px-4 py-3" dangerouslySetInnerHTML={{ __html: html }} />
      ) : (
        <pre className={clsx("terminal max-h-[32rem] overflow-auto px-4 py-3", out.view === "plain" && "whitespace-pre-wrap break-words")}>
          {body ? <TerminalText text={body} /> : <span className="text-muted">(no output)</span>}
        </pre>
      )}
      {long && (
        <button type="button" onClick={() => setAll(!all)} className="w-full border-t border-border py-1.5 text-[12.5px] text-muted hover:bg-surface-2 hover:text-fg">
          {all ? "Show less" : `Show all ${lines.length} lines`}
        </button>
      )}
      <CopyButton text={out.body} className="absolute right-2 top-2" label="Copy output" />
    </div>
  );
}

function CopyButton({ text, className, label }: { text: string; className?: string; label: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={clsx("grid size-7 place-items-center rounded-md border border-border bg-surface text-muted hover:text-fg group-hover/tool:opacity-100", REVEAL, className)}
      onClick={() =>
        void copyText(text).then((ok) => {
          if (!ok) return toast("Couldn't copy to the clipboard.", "error");
          setDone(true);
          setTimeout(() => setDone(false), 1500);
        })
      }
    >
      {done ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
    </button>
  );
}

function StatusIcon({ status }: { status: string }) {
  if (status === "pending" || status === "in_progress") return <LoaderCircle className="size-4 shrink-0 animate-spin text-accent" aria-label="Running" />;
  if (status === "completed") return <Check className="size-4 shrink-0 text-ok" aria-label="Done" />;
  if (status === "failed") return <X className="size-4 shrink-0 text-danger" aria-label="Failed" />;
  return <Minus className="size-4 shrink-0 text-muted" aria-label="Stopped" />;
}

function Tool({ it, nested }: { it: Extract<Item, { kind: "tool" }>; nested?: boolean }) {
  // A failed step shows why straight away.
  const [open, setOpen] = useState(it.status === "failed");
  const summary = inputSummary(it.input);
  const description = typeof (it.input as { description?: unknown } | null)?.description === "string" ? (it.input as { description: string }).description : null;
  const hasBody = !!it.output || it.diffs.length > 0;
  const Icon = it.diffs.length ? FileDiff : (KIND_ICON[it.toolKind] ?? Wrench);
  const command = it.toolKind === "execute";
  const title = command && summary ? summary : it.title;
  const detail = command ? (description ?? (it.title !== summary ? it.title : null)) : summary && summary !== it.title ? summary : null;
  return (
    <div className={clsx("group/tool overflow-hidden rounded-lg border border-border bg-surface", !nested && "ml-[42px] phone:ml-0")}>
      <button
        onClick={() => setOpen((o) => !o)}
        className={clsx("flex w-full items-center gap-2.5 px-3 text-left hover:bg-surface-2", nested ? "py-1.5" : "py-2")}
        aria-expanded={open}
        disabled={!hasBody}
      >
        <ChevronRight className={clsx("size-4 shrink-0 text-muted transition-transform", open && "rotate-90", !hasBody && "opacity-0")} />
        <Icon className="size-4 shrink-0 text-muted" />
        <span className={clsx("min-w-0 truncate text-fg", command ? "font-mono text-[12.5px]" : "text-[13.5px]", !detail && "flex-1")} title={title}>
          {title}
        </span>
        {detail && <span className={clsx("min-w-0 flex-1 truncate text-muted", command ? "text-[12.5px]" : "font-mono text-[12px]")}>{detail}</span>}
        <StatusIcon status={it.status} />
      </button>
      {open && (
        <div className="border-t border-border bg-bg">
          {it.diffs.map((d) => (
            <Diff key={d.path} path={d.path} oldText={d.oldText} newText={d.newText} />
          ))}
          {it.output && <OutputView text={it.output} toolKind={it.toolKind} />}
        </div>
      )}
    </div>
  );
}

/** Whether a tool call ran a subagent (Claude's Task/Agent tool). */
function isSubagent(it: Extract<Item, { kind: "tool" }>, hasChildren: boolean): boolean {
  const i = it.input as { subagent_type?: unknown } | null;
  return hasChildren || it.toolName === "Task" || it.toolName === "Agent" || typeof i?.subagent_type === "string";
}

function firstLine(s: string) {
  return s
    .trim()
    .split("\n")[0]
    .replace(/[#*`>]/g, "")
    .trim();
}

/** A subagent: what it was asked, what it's doing, and its result, like Claude Code shows them. */
function Subagent({ it, steps, renderStep }: { it: Extract<Item, { kind: "tool" }>; steps: Item[]; renderStep: (i: Item) => React.ReactNode }) {
  const [open, setOpen] = useState(false);
  const input = (it.input ?? {}) as { subagent_type?: string; description?: string; prompt?: string };
  const running = it.status === "pending" || it.status === "in_progress";
  const uses = steps.filter((x) => x.kind === "tool").length;
  const last = [...steps].reverse().find((x) => x.kind === "tool" || (x.kind === "agent" && x.text.trim()));
  const activity = last?.kind === "tool" ? (inputSummary(last.input) ?? last.title) : last?.kind === "agent" ? firstLine(last.text) : null;
  const kind = input.subagent_type && input.subagent_type !== "general-purpose" ? input.subagent_type : "Subagent";
  const title = input.description || it.title;
  return (
    <div className="ml-[42px] phone:ml-0 overflow-hidden rounded-lg border border-border bg-surface">
      <button onClick={() => setOpen((o) => !o)} className="flex w-full items-center gap-2.5 px-3 py-2 text-left hover:bg-surface-2" aria-expanded={open}>
        <ChevronRight className={clsx("size-4 shrink-0 text-muted transition-transform", open && "rotate-90")} />
        <Bot className="size-4 shrink-0 text-accent" />
        <span className="shrink-0 rounded-md bg-accent-soft px-1.5 py-px text-[12px] font-medium text-accent">{kind}</span>
        <span className="min-w-0 flex-1 truncate text-[13.5px] text-fg">{title}</span>
        <span className="shrink-0 text-[12.5px] tabular-nums text-muted">
          {uses} {uses === 1 ? "step" : "steps"}
        </span>
        <StatusIcon status={it.status} />
      </button>
      {!open && running && activity && (
        <div className="flex items-center gap-2 border-t border-border px-3 py-1.5 pl-[3.25rem] text-[12.5px] text-muted">
          <CornerDownRight className="size-3.5 shrink-0" />
          <span className="min-w-0 truncate font-mono">{activity}</span>
        </div>
      )}
      {open && (
        <div className="flex flex-col gap-2 border-t border-border bg-bg px-3 py-3">
          {input.prompt && (
            <details className="group/p rounded-lg border border-border bg-surface px-3 py-2">
              <summary className="cursor-pointer list-none text-[12.5px] font-medium text-muted hover:text-fg">
                <ChevronRight className="mb-px mr-1 inline size-3.5 transition-transform group-open/p:rotate-90" />
                Instructions it was given
              </summary>
              <div className="mt-2 whitespace-pre-wrap text-[13px] leading-relaxed text-fg-soft">{input.prompt}</div>
            </details>
          )}
          {steps.length === 0 && <p className="text-[13px] text-muted">{running ? "Starting…" : "No steps recorded."}</p>}
          {steps.map((x) => (
            <div key={x.id}>{renderStep(x)}</div>
          ))}
        </div>
      )}
      {it.output && !running && (
        <div className="border-t border-border px-4 py-3">
          <div className="mb-1 text-[12px] font-medium uppercase tracking-[0.06em] text-muted">Result</div>
          <Markdown text={it.output} className="prose-chat prose-tool" />
        </div>
      )}
    </div>
  );
}

function Diff({ path, oldText, newText }: { path: string; oldText: string | null; newText: string }) {
  const lines = useMemo(() => lineDiff(oldText, newText), [oldText, newText]);
  const added = lines.filter((l) => l.kind === "add").length;
  const removed = lines.filter((l) => l.kind === "del").length;
  return (
    <div className="border-b border-border last:border-b-0">
      <div className="flex items-center gap-2 px-4 pt-2 text-[12px]">
        <span className="min-w-0 flex-1 truncate text-muted">{visibleText(path)}</span>
        {oldText === null && <span className="text-ok">new file</span>}
        <span className="text-ok">+{added}</span>
        <span className="text-danger">−{removed}</span>
      </div>
      <pre className="max-h-96 overflow-auto py-2 text-[12.5px] leading-[1.6]">
        {lines.map((l, i) =>
          l.kind === "gap" ? (
            <div key={i} className="bg-surface-2 px-4 text-muted">
              ⋯ {l.hidden} unchanged line{l.hidden === 1 ? "" : "s"}
            </div>
          ) : (
            <div key={i} className={clsx("flex", l.kind === "add" && "bg-ok-soft", l.kind === "del" && "bg-danger-soft")}>
              <span className="w-10 shrink-0 select-none pr-2 text-right text-muted/70">{l.kind === "add" ? "" : l.oldNo}</span>
              <span className="w-10 shrink-0 select-none pr-2 text-right text-muted/70">{l.kind === "del" ? "" : l.newNo}</span>
              <span className={clsx("w-4 shrink-0 select-none", l.kind === "add" ? "text-ok" : l.kind === "del" ? "text-danger" : "text-muted")}>
                {l.kind === "add" ? "+" : l.kind === "del" ? "−" : " "}
              </span>
              <span className="whitespace-pre pr-4">{visibleText(l.text)}</span>
            </div>
          ),
        )}
      </pre>
    </div>
  );
}

function Plan({ it }: { it: Extract<Item, { kind: "plan" }> }) {
  return (
    <div className="ml-[42px] phone:ml-0 rounded-lg border border-border bg-surface px-4 py-3">
      <div className="mb-2 flex items-center gap-2 text-[13px] font-semibold text-fg">
        <ListChecks className="size-4 text-muted" /> Plan
      </div>
      <ul className="flex flex-col gap-1.5">
        {it.entries.map((e, i) => (
          <li key={i} className="flex items-start gap-2.5 text-[14px]">
            <span
              className={clsx(
                "mt-1 grid size-3.5 shrink-0 place-items-center rounded-full border",
                e.status === "completed" ? "border-ok bg-ok" : e.status === "in_progress" ? "border-accent" : "border-border-strong",
              )}
            >
              {e.status === "completed" && <Check className="size-2.5 text-bg" strokeWidth={3} />}
            </span>
            <span className={clsx(e.status === "completed" && "text-muted line-through")}>{e.content}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** A command line or a file path (not a tool's title), for wording what "allow again" covers. */
function looksLikePath(s: string) {
  return /^[~/.]|^[A-Za-z]:\\/.test(s) && !/\s/.test(s);
}

/**
 * What the approval is about, in plain words. "Allow for this chat" on the
 * device matches the same kind of tool with exactly the same command or path
 * (crates/daemon/src/run.rs, allow_key), so the wording says just that.
 */
function permissionWording(kind: string | undefined, summary: string) {
  const path = looksLikePath(summary);
  switch (kind) {
    case "execute":
      return {
        title: "Run this command?",
        hint: "Don't ask again for this exact command in this chat.",
      };
    case "edit":
      return path
        ? { title: "Change this file?", hint: "Don't ask again for edits to this file in this chat." }
        : { title: "Change files?", hint: "Don't ask again for this exact request in this chat." };
    case "delete":
      return { title: "Delete this?", hint: "Don't ask again for this exact deletion in this chat." };
    case "move":
      return { title: "Move or rename this?", hint: "Don't ask again for this exact move in this chat." };
    case "read":
      return path
        ? { title: "Read this file?", hint: "Don't ask again for reading this file in this chat." }
        : { title: "Read files?", hint: "Don't ask again for this exact request in this chat." };
    case "fetch":
      return { title: "Fetch from the web?", hint: "Don't ask again for this exact request in this chat." };
    default:
      return { title: "Approval needed", hint: "Don't ask again for this exact request in this chat." };
  }
}

function versionAtLeast(v: string | undefined, min: [number, number, number]) {
  const p = v?.split(".").map(Number);
  if (!p || p.length !== 3 || p.some(Number.isNaN)) return false;
  for (let i = 0; i < 3; i++) if (p[i] !== min[i]) return p[i] > min[i];
  return true;
}

const capitalise = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);

export function PermissionCard({
  it,
  session,
  compact,
}: {
  it: Extract<Item, { kind: "permission" }>;
  session: Pick<SessionState, "id"> & { device?: string };
  compact?: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState(false);
  const deviceName = useStore((s) => s.roster?.endpoints.find((e) => e.id === session.device)?.name ?? "the device");
  const online = useStore((s) => (session.device ? s.online.has(session.device) : true));
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const version = useStore((s) => (session.device ? s.info[session.device]?.version : undefined));
  const riskTone = { low: "text-ok", medium: "text-warn", high: "text-danger" }[it.risk];
  // A device's approval report has no diff or arguments: don't offer Allow until the chat's own copy has loaded (or clearly won't).
  const [gaveUp, setGaveUp] = useState(false);
  useEffect(() => {
    if (!it.partial) return;
    const t = setTimeout(() => setGaveUp(true), 8000);
    return () => clearTimeout(t);
  }, [it.partial]);
  const waiting = !!it.partial && !gaveUp;

  if (it.state !== "pending") {
    const allowed = it.state === "allowed";
    const why = withdrawnReason(it.reason);
    return (
      <div className={clsx("flex items-center gap-2.5 rounded-lg border border-border bg-surface px-3 py-2 text-[13.5px]", !compact && "ml-[42px] phone:ml-0")}>
        {allowed ? <Check className="size-4 shrink-0 text-ok" /> : why !== null ? <Minus className="size-4 shrink-0 text-muted" /> : <X className="size-4 shrink-0 text-danger" />}
        <code className="min-w-0 flex-1 truncate text-[12.5px] text-fg-soft">{visibleText(it.summary)}</code>
        <span className="shrink-0 text-muted">
          {why !== null
            ? `Not needed any more${why ? ` (${why})` : ""}`
            : capitalise((it.reason ?? (allowed ? "Allowed" : "Denied")).replace(/ for this session$/, " for this chat"))}
        </span>
      </div>
    );
  }

  // "Always" needs a voleryd that knows it, an admin, and an exact command or file to remember.
  const canAlways = admin && !it.orchestrated && versionAtLeast(version, [0, 1, 3]) && (it.toolKind === "execute" || looksLikePath(it.summary));

  const answer = async (decision: "allow" | "deny", scope: "once" | "session" | "always") => {
    setBusy(true);
    try {
      await core.sendInSession(session.id, { type: "permission_response", request_id: it.requestId, decision, scope });
      // The card changes when the device answers; until then say where it is.
      setSent(true);
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), "error");
      setBusy(false);
    }
  };

  const words = permissionWording(it.toolKind, it.summary);
  const diffs = it.diffs ?? [];
  return (
    <div className={clsx("rounded-xl border border-warn/40 bg-warn-soft p-4", !compact && "ml-[42px] phone:ml-0")} role="alert">
      <div className="flex items-center gap-2 text-[14px] font-semibold text-fg">
        <ShieldAlert className="size-[18px] shrink-0 text-warn" />
        {it.orchestrated ? `${words.title} (part of a task)` : words.title}
        <span className={clsx("ml-auto shrink-0 text-[12px] font-medium uppercase tracking-[0.05em]", riskTone)}>{it.risk} risk</span>
      </div>
      {/* The tool's own name, unless it only repeats the title or the command ("Run command", "Edit /etc/motd"). */}
      {it.tool && !it.tool.includes(it.summary) && !/^[A-Za-z]+( [A-Za-z]+)?$/.test(it.tool.trim()) && <p className="mt-1 text-[13px] text-muted">{visibleText(it.tool)}</p>}
      <pre className="mt-2.5 overflow-x-auto whitespace-pre-wrap break-all rounded-lg border border-border bg-surface px-3.5 py-2.5 text-[13.5px] text-fg">
        {visibleText(it.summary)}
      </pre>
      {it.input && (
        <pre className="mt-2.5 max-h-64 overflow-auto whitespace-pre-wrap break-all rounded-lg border border-border bg-bg px-3.5 py-2.5 text-[12.5px] text-fg-soft">
          {visibleText(it.input)}
        </pre>
      )}
      {waiting && (
        <p className="mt-2.5 flex items-center gap-2 text-[13px] text-muted">
          <LoaderCircle className="size-3.5 shrink-0 animate-spin" /> Loading the details…
        </p>
      )}
      {it.partial && !waiting && <p className="mt-2.5 text-[13px] text-warn">The details of this request didn’t load. Open the chat to see all of it before you allow it.</p>}
      {diffs.length > 0 && (
        <div className="mt-2.5 overflow-hidden rounded-lg border border-border bg-bg">
          {diffs.map((d) => (
            <Diff key={d.path} path={d.path} oldText={d.oldText} newText={d.newText} />
          ))}
        </div>
      )}
      {sent ? (
        <p className="mt-4 flex items-center gap-2 text-[13.5px] text-fg-soft">
          <LoaderCircle className="size-4 shrink-0 animate-spin text-muted" />
          {online ? `Sent. Waiting for ${deviceName}…` : `Sent. ${deviceName} is offline; it gets your answer when it's back.`}
        </p>
      ) : (
        // Phones: a grid of big buttons, Allow once and Deny side by side on top.
        <div className="mt-4 flex flex-wrap gap-2 phone:grid phone:grid-cols-2">
          <Button variant="primary" disabled={busy || waiting} onClick={() => void answer("allow", "once")}>
            Allow once
          </Button>
          <Button disabled={busy || waiting} onClick={() => void answer("allow", "session")} title={words.hint} className={clsx("phone:order-3", !canAlways && "phone:col-span-2")}>
            Allow for this chat
          </Button>
          {canAlways && (
            <Button
              disabled={busy || waiting}
              onClick={() => void answer("allow", "always")}
              title={`Never ask again for this on ${deviceName}. You can undo it in Device settings.`}
              className="phone:order-4"
            >
              Always allow
            </Button>
          )}
          <Button variant="danger" disabled={busy} onClick={() => void answer("deny", "once")} className="phone:order-2">
            Deny
          </Button>
        </div>
      )}
    </div>
  );
}

function Working() {
  return (
    <div className="ml-[42px] phone:ml-0 flex items-center gap-1.5 py-1" aria-label="Agent is working">
      {[0, 1, 2].map((i) => (
        <span key={i} className="size-1.5 animate-pulse-dot rounded-full bg-muted" style={{ animationDelay: `${i * 0.2}s` }} />
      ))}
    </div>
  );
}

function LoadEarlier({ session }: { session: SessionState }) {
  const [busy, setBusy] = useState(false);
  if (session.oldest === null || session.oldest <= 0) return null;
  return (
    <div className="flex justify-center">
      <Button
        size="sm"
        variant="ghost"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          void core
            .loadHistory(session.id, session.oldest!)
            .catch((e) => toast(String(e instanceof Error ? e.message : e), "error"))
            .finally(() => setBusy(false));
        }}
      >
        {busy ? "Loading…" : "Show earlier messages"}
      </Button>
    </div>
  );
}

/** Splits a chat into its top-level items and, per subagent tool call, the steps that subagent took. */
function groupSubagents(shown: Item[]): { top: Item[]; steps: Map<string, Item[]> } {
  const calls = new Set(shown.flatMap((i) => (i.kind === "tool" ? [i.toolCallId] : [])));
  const steps = new Map<string, Item[]>();
  const top: Item[] = [];
  for (const it of shown) {
    const p = (it as { parent?: string }).parent;
    if (!p) {
      top.push(it);
      continue;
    }
    let list = steps.get(p);
    if (!list) {
      steps.set(p, (list = []));
      if (!calls.has(p))
        top.push({
          kind: "tool",
          id: `sub-${p}`,
          toolCallId: p,
          title: "Subagent",
          toolKind: "think",
          status: "in_progress",
          input: null,
          output: "",
          diffs: [],
          toolName: "Task",
        });
    }
    list.push(it);
  }
  return { top, steps };
}

export function ChatItems({ session, agentName, onResend }: { session: SessionState; agentName: string; onResend?: Resend }) {
  const waiting = session.items.some((i) => i.kind === "permission" && i.state === "pending");
  // Durable records, then what's streaming in for the current turn.
  const shown = session.live.length ? [...session.items, ...session.live] : session.items;
  // After a failed turn (an error since your last message): offer to send it again.
  let mine = -1;
  for (let i = shown.length - 1; i >= 0 && mine < 0; i--) if (shown[i].kind === "user" && (shown[i] as { mine: boolean }).mine) mine = i;
  const failed = mine >= 0 && shown.slice(mine + 1).some((i) => i.kind === "note" && i.tone === "error");
  const retry = onResend && failed && session.status !== "working" ? (shown[mine] as Extract<Item, { kind: "user" }>) : null;
  // What subagents did goes inside their card. A subagent whose own tool call
  // isn't here (an older page, or a reload while it runs) gets a card anyway,
  // where its first step was.
  const { top, steps } = useMemo(() => groupSubagents(shown), [shown]);
  // Where each of the agent's turns starts: its name goes there, whether it
  // begins by replying, thinking or running something.
  const starts = new Set<string>();
  let named = false;
  for (const it of top) {
    if (it.kind === "user") named = false;
    else if (!named && it.kind !== "note" && (it.kind !== "agent" || it.text.trim())) {
      starts.add(it.id);
      named = true;
    }
  }
  return (
    <>
      <LoadEarlier session={session} />
      {top.map((it) => (
        // Off-screen items skip layout and paint: long chats stay fast.
        <div key={it.id} className="cv-auto">
          {starts.has(it.id) && it.kind !== "agent" && (
            <div className="mb-2 flex gap-3.5">
              <Avatar who="agent" label="AI" />
              <Meta name={agentName} at={"at" in it ? (it.at ?? 0) : 0} />
            </div>
          )}
          {renderItem(it)}
        </div>
      ))}
      {retry && (
        <div className="ml-[42px] phone:ml-0 phone:ml-0">
          <Button size="sm" onClick={() => onResend!(retry.text, attachments(retry))} title="Puts your last message back in the message box">
            <RotateCcw className="size-4" /> {session.status === "ended" ? (session.task ? "Send it in a new task" : "Send it in a new chat") : "Try again"}
          </Button>
        </div>
      )}
      {session.status === "working" && !waiting && !session.live.some((i) => i.kind === "agent" && !i.parent) && <Working />}
    </>
  );

  function renderStep(it: Item): React.ReactNode {
    switch (it.kind) {
      case "agent":
        return it.text.trim() ? <Markdown text={it.text} className="prose-chat prose-tool px-1" /> : null;
      case "thought":
        return <Thought it={it} nested />;
      case "tool":
        return steps.has(it.toolCallId) || isSubagent(it, false) ? <Subagent it={it} steps={steps.get(it.toolCallId) ?? []} renderStep={renderStep} /> : <Tool it={it} nested />;
      default:
        return renderItem(it);
    }
  }

  function renderItem(it: Item) {
    switch (it.kind) {
      case "user":
        return <UserMessage key={it.id} it={it} session={session.id} ended={session.status === "ended"} />;
      case "agent":
        return <AgentMessage key={it.id} it={it} agentName={starts.has(it.id) ? agentName : null} />;
      case "thought":
        return <Thought key={it.id} it={it} />;
      case "tool":
        return isSubagent(it, steps.has(it.toolCallId)) ? (
          <Subagent key={it.id} it={it} steps={steps.get(it.toolCallId) ?? []} renderStep={renderStep} />
        ) : (
          <Tool key={it.id} it={it} />
        );
      case "plan":
        return <Plan key={it.id} it={it} />;
      case "permission":
        return <PermissionCard key={it.id} it={it} session={session} />;
      case "note":
        return (
          <p key={it.id} className={clsx("ml-[42px] phone:ml-0 text-[13.5px]", it.tone === "error" ? "text-danger" : "text-muted")}>
            {it.text}
          </p>
        );
    }
  }
}

export type Controls = {
  modes: { currentModeId?: string; availableModes?: { id: string; name: string; description?: string }[] } | null;
  configOptions: ConfigOption[] | null;
  commands: { name: string; description?: string; input?: { hint?: string } }[] | null;
};
type SelectChoice = { value: string; name: string; description?: string };
type ConfigOption = {
  id: string;
  name: string;
  category?: string;
  type: "select" | "boolean";
  currentValue: string | boolean;
  options?: (SelectChoice | { group: string; name: string; options: SelectChoice[] })[];
};

const MAX_IMAGES = 4;
const MAX_IMAGE_BYTES = 2.5 * 1024 * 1024;

function LabelledSelect({ label, value, onChange, children }: { label: string; value: string; onChange: (v: string) => void; children: React.ReactNode }) {
  return (
    <label className="flex h-7 items-center gap-1 rounded-md border border-border bg-surface-2 pl-2 text-[12px] text-muted hover:border-border-strong phone:h-11 phone:justify-between">
      {label}
      <select
        className="h-full min-w-0 max-w-[12rem] flex-1 truncate bg-transparent pr-1 text-[12.5px] text-fg-soft outline-none"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      >
        {children}
      </select>
    </label>
  );
}

function choices(o: ConfigOption): SelectChoice[] {
  return (o.options ?? []).flatMap((c) => ("options" in c ? c.options : [c]));
}

/** Photos from a phone are usually over the size limit: scale them down to a JPEG that fits. */
async function shrinkPhoto(f: File): Promise<File> {
  if (f.size <= MAX_IMAGE_BYTES || f.type === "image/gif") return f;
  // Decoded without a blob: URL, which the app's content security policy blocks for images.
  let img: ImageBitmap | null = null;
  try {
    img = await createImageBitmap(f);
    for (const side of [2048, 1600, 1200]) {
      const scale = Math.min(1, side / Math.max(img.width, img.height));
      const canvas = document.createElement("canvas");
      canvas.width = Math.round(img.width * scale);
      canvas.height = Math.round(img.height * scale);
      const ctx = canvas.getContext("2d");
      if (!ctx) return f;
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
      const blob = await new Promise<Blob | null>((res) => canvas.toBlob(res, "image/jpeg", 0.85));
      if (blob && blob.size <= MAX_IMAGE_BYTES) return new File([blob], f.name.replace(/\.[^.]*$/, "") + ".jpg", { type: "image/jpeg" });
    }
    return f;
  } catch {
    return f;
  } finally {
    img?.close();
  }
}

/** What was typed but not sent, per chat, so opening another page doesn't lose it. */
const drafts = new Map<string, string>();

export function savedDraft(key: string) {
  return drafts.get(key) ?? "";
}

/** For text that was carried somewhere else: it isn't this page's draft any more. */
export function clearDraft(key: string) {
  drafts.delete(key);
}

async function toAttachment(f: File): Promise<Attachment> {
  const buf = new Uint8Array(await f.arrayBuffer());
  let bin = "";
  for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000));
  return { mime_type: f.type || "image/png", data: btoa(bin), name: f.name || null };
}

/** Thrown from `onSend` to keep the draft in the box without an error message
 * (the caller has already said what to do, e.g. opened the sign-in dialog). */
export class KeepDraft extends Error {}

export function Composer({
  onSend,
  draftKey,
  disabled,
  placeholder,
  working,
  onStop,
  autoFocus,
  controls,
  onSetMode,
  onSetConfig,
  allowImages,
  agent,
  fill,
  onDraft,
}: {
  onSend: (text: string, images: Attachment[]) => Promise<void> | void;
  disabled?: boolean;
  placeholder: string;
  working?: boolean;
  onStop?: () => void;
  autoFocus?: boolean;
  controls?: Controls | null;
  onSetMode?: (id: string) => void;
  onSetConfig?: (id: string, value: string | boolean) => void;
  allowImages?: boolean;
  /** What the device knows about this agent (its defaults). */
  agent?: AgentInfo;
  /** Puts this into the box (to retry or resend a message); a new `n` fills it again. */
  fill?: { text: string; images?: Attachment[]; n: number } | null;
  /** Told what's in the box as it changes (to carry it elsewhere). */
  onDraft?: (text: string) => void;
  /** Keeps unsent text under this key until the page is closed. */
  draftKey?: string;
}) {
  const [text, setText] = useState(fill?.text || (draftKey ? drafts.get(draftKey) : "") || "");
  useEffect(() => {
    if (!draftKey) return;
    if (text) drafts.set(draftKey, text);
    else drafts.delete(draftKey);
  }, [draftKey, text]);
  const [images, setImages] = useState<Attachment[]>(fill?.images ?? []);
  const [slashSel, setSlashSel] = useState(0);
  const [slashClosed, setSlashClosed] = useState(false);
  const ref = useRef<HTMLTextAreaElement>(null);
  const file = useRef<HTMLInputElement>(null);

  // Typing anywhere on the page (nothing else being typed into) goes to the message box.
  useEffect(() => {
    if (disabled) return;
    const onKey = (e: KeyboardEvent) => {
      const ta = ref.current;
      if (!ta || e.defaultPrevented || e.isComposing || e.ctrlKey || e.metaKey || e.altKey || e.key.length !== 1) return;
      const a = document.activeElement as HTMLElement | null;
      if (a && (a.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(a.tagName))) return;
      if (e.key === " " && a && /^(BUTTON|A|SUMMARY)$/.test(a.tagName)) return; // space presses the focused button
      if (document.querySelector("[role=dialog]") || !ta.offsetParent) return; // a dialog is open, or the box isn't showing
      ta.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [disabled]);

  const fillN = fill?.n;
  useEffect(() => {
    if (fillN === undefined || !fill) return;
    setText(fill.text);
    // A fill without images (a suggestion) leaves attached ones alone.
    if (fill.images) setImages(fill.images);
    ref.current?.focus();
    // Only when asked again (a new n), not when the parent re-renders.
  }, [fillN]);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "0px";
    el.style.height = `${Math.min(el.scrollHeight, 260)}px`;
  }, [text]);

  // Slash commands the agent offers, while typing the command name.
  const slash = useMemo(() => {
    const m = /^\/(\S*)$/.exec(text);
    if (!m || slashClosed || !controls?.commands?.length) return [];
    return controls.commands.filter((c) => c.name.toLowerCase().startsWith(m[1].toLowerCase())).slice(0, 8);
  }, [text, slashClosed, controls?.commands]);

  const addFiles = async (files: Iterable<File>) => {
    const list = [...files].filter((f) => f.type.startsWith("image/"));
    if (!list.length) return;
    if (!allowImages) {
      toast("Images can't be attached here.", "error");
      return;
    }
    const next = [...images];
    for (let f of list) {
      f = await shrinkPhoto(f);
      if (next.length >= MAX_IMAGES) {
        toast(`Up to ${MAX_IMAGES} images per message.`, "error");
        break;
      }
      if (f.size > MAX_IMAGE_BYTES) {
        toast(`${f.name || "That image"} is too big. Images can be up to 2.5 MB.`, "error");
        continue;
      }
      next.push(await toAttachment(f));
    }
    setImages(next);
  };

  const send = async (steer = false) => {
    const t = text.trim();
    if ((!t && !images.length) || disabled) return;
    const imgs = images;
    setText("");
    setImages([]);
    try {
      // Steer: stop the current turn, then send (the device keeps the order).
      if (steer && onStop) onStop();
      await onSend(t, imgs);
    } catch (e) {
      setText(t);
      setImages(imgs);
      if (!(e instanceof KeepDraft)) toast(e instanceof Error ? e.message : String(e), "error");
    }
  };

  const pickSlash = (name: string) => {
    setText(`/${name} `);
    setSlashSel(0);
    ref.current?.focus();
  };

  const modes = controls?.modes?.availableModes ?? [];
  const selects = (controls?.configOptions ?? [])
    .filter((o) => o.type === "select" && choices(o).length > 1)
    // The mode has its own picker.
    .filter((o) => !(modes.length > 1 && o.category === "mode"))
    .sort((a, b) => rank(a) - rank(b));
  const mainSelects = selects.filter((o) => rank(o) < 3);
  const moreSelects = selects.filter((o) => rank(o) >= 3);
  const optSelect = (o: ConfigOption) => {
    const def = agent?.options.find((x) => x.id === o.id)?.default;
    return (
      <LabelledSelect key={o.id} label={optionName(o.id, o.name, agent?.id)} value={String(o.currentValue)} onChange={(v) => onSetConfig?.(o.id, v)}>
        {labelChoices(
          choices(o).map((c) => ({ id: c.value, name: c.name, description: c.description })),
          def,
          String(o.currentValue),
        ).map((c) => (
          <option key={c.id} value={c.id} title={c.description ?? undefined}>
            {c.label}
          </option>
        ))}
      </LabelledSelect>
    );
  };
  const hasText = !!text.trim() || images.length > 0;

  return (
    <div className="relative rounded-2xl border border-border bg-surface p-2 shadow-card focus-within:border-border-strong">
      {slash.length > 0 && (
        <ul className="absolute inset-x-2 bottom-full mb-2 overflow-hidden rounded-xl border border-border bg-surface p-1 shadow-card" role="listbox" aria-label="Commands">
          {slash.map((c, i) => (
            <li key={c.name}>
              <button
                type="button"
                onMouseDown={(e) => {
                  e.preventDefault();
                  pickSlash(c.name);
                }}
                className={clsx("flex w-full items-baseline gap-3 rounded-lg px-3 py-2 text-left", i === slashSel ? "bg-surface-3" : "hover:bg-surface-2")}
              >
                <code className="shrink-0 text-[13.5px] text-fg">/{c.name}</code>
                <span className="truncate text-[13px] text-muted">{c.description}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {images.length > 0 && (
        <div className="flex flex-wrap gap-2 px-2 pt-1.5">
          {images.map((im, i) => (
            <div key={i} className="relative">
              <img src={`data:${im.mime_type};base64,${im.data}`} alt={im.name ?? "attachment"} className="size-16 rounded-lg border border-border object-cover" />
              <button
                type="button"
                onClick={() => setImages(images.filter((_, j) => j !== i))}
                className="absolute -right-1.5 -top-1.5 grid size-5 place-items-center rounded-full border border-border bg-surface text-muted hover:text-fg"
                aria-label="Remove image"
              >
                <X className="size-3" />
              </button>
            </div>
          ))}
        </div>
      )}
      <textarea
        ref={ref}
        value={text}
        disabled={disabled}
        autoFocus={autoFocus}
        onChange={(e) => {
          setText(e.target.value);
          onDraft?.(e.target.value);
          setSlashSel(0);
          setSlashClosed(false);
        }}
        onPaste={(e) => {
          const files = [...e.clipboardData.files];
          if (files.some((f) => f.type.startsWith("image/"))) {
            e.preventDefault();
            void addFiles(files);
          }
        }}
        onKeyDown={(e) => {
          // Enter that confirms an input-method candidate (Safari reports it with keyCode 229).
          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
          if (slash.length) {
            if (e.key === "Escape") {
              e.preventDefault();
              setSlashClosed(true);
              return;
            }
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              setSlashSel((i) => (e.key === "ArrowDown" ? Math.min(i + 1, slash.length - 1) : Math.max(i - 1, 0)));
              return;
            }
            // Enter on a command typed in full sends it; otherwise it completes the highlighted one.
            const typed = text.slice(1).toLowerCase();
            const complete = slash.some((c) => c.name.toLowerCase() === typed);
            if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey && !complete)) {
              e.preventDefault();
              pickSlash(slash[slashSel].name);
              return;
            }
          }
          // On a touch screen, Return is a new line; the button sends.
          if (e.key === "Enter" && !e.shiftKey && !isTouch) {
            e.preventDefault();
            void send(e.altKey);
          }
        }}
        rows={1}
        placeholder={placeholder}
        className="block w-full resize-none bg-transparent px-2.5 py-2 text-[15.5px] leading-[1.6] text-fg outline-none placeholder:text-muted disabled:cursor-not-allowed"
      />
      <div className="flex items-center gap-2 px-1 pt-1">
        {allowImages && (
          <>
            <input ref={file} type="file" accept="image/*" multiple hidden onChange={(e) => e.target.files && void addFiles(e.target.files).then(() => (e.target.value = ""))} />
            <Button size="icon" variant="ghost" onClick={() => file.current?.click()} disabled={disabled} title="Attach images" aria-label="Attach images">
              <ImagePlus className="size-[18px]" />
            </Button>
          </>
        )}
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
          {/* Wider screens: every setting in the row. */}
          <div className="hidden sm:contents">
            {modes.length > 1 && onSetMode && (
              <LabelledSelect label="Mode" value={controls?.modes?.currentModeId ?? ""} onChange={onSetMode}>
                {labelChoices(modes, agent?.default_mode, controls?.modes?.currentModeId).map((m) => (
                  <option key={m.id} value={m.id} title={m.description ?? undefined}>
                    {m.label}
                  </option>
                ))}
              </LabelledSelect>
            )}
            {onSetConfig && mainSelects.map(optSelect)}
            {onSetConfig && moreSelects.length > 0 && (
              <details className="relative">
                <summary
                  className="flex h-7 cursor-pointer list-none items-center gap-1 rounded-md px-2 text-[12.5px] text-muted hover:bg-surface-2 hover:text-fg"
                  title="More settings"
                >
                  <MoreHorizontal className="size-4" /> More
                </summary>
                <div className="absolute bottom-full left-0 z-20 mb-2 flex flex-col gap-1.5 rounded-xl border border-border bg-surface p-2 shadow-card">
                  {moreSelects.map(optSelect)}
                </div>
              </details>
            )}
          </div>
          {/* Phones: one button, so the box stays one line tall. */}
          {(modes.length > 1 || selects.length > 0) && (onSetMode || onSetConfig) && (
            <details className="relative sm:hidden">
              <summary
                className="flex h-7 cursor-pointer list-none items-center gap-1.5 rounded-md border border-border bg-surface-2 px-2 text-[12.5px] text-fg-soft phone:h-10 phone:px-3 phone:text-[14px]"
                title="Chat settings"
              >
                <SlidersHorizontal className="size-3.5" /> <span className={clsx(working && hasText && isPhone() && "sr-only")}>Settings</span>
              </summary>
              <div className="absolute bottom-full left-0 z-20 mb-2 flex w-64 flex-col gap-1.5 rounded-xl border border-border bg-surface p-2 shadow-card">
                {modes.length > 1 && onSetMode && (
                  <LabelledSelect label="Mode" value={controls?.modes?.currentModeId ?? ""} onChange={onSetMode}>
                    {labelChoices(modes, agent?.default_mode, controls?.modes?.currentModeId).map((m) => (
                      <option key={m.id} value={m.id} title={m.description ?? undefined}>
                        {m.label}
                      </option>
                    ))}
                  </LabelledSelect>
                )}
                {onSetConfig && selects.map(optSelect)}
              </div>
            </details>
          )}
        </div>
        {working && hasText && !isTouch && <span className="hidden shrink-0 text-[12px] text-muted md:inline">Enter: send when it's done · Alt+Enter: stop it and send</span>}
        {/* Alt+Enter, for a keyboard that doesn't have it. */}
        {working && hasText && onStop && isTouch && (
          <Button size="sm" className="shrink-0 whitespace-nowrap" onClick={() => void send(true)}>
            Stop and send
          </Button>
        )}
        {working && onStop && (
          <Button size="icon" onClick={onStop} aria-label="Stop the agent" title="Stop the agent">
            <Square className="size-4 fill-current" />
          </Button>
        )}
        {(!working || hasText) && (
          <Button
            variant="primary"
            size="icon"
            onClick={() => void send()}
            disabled={disabled || !hasText}
            aria-label="Send"
            title={working ? "Send when the agent is done" : "Send"}
          >
            <ArrowUp className="size-[18px]" strokeWidth={2.4} />
          </Button>
        )}
      </div>
    </div>
  );
}

/** What a chat changed on the device: files edited, deleted or moved, and commands run (once it's not working). */
export function ChatChanges({ session }: { session: SessionState }) {
  const [open, setOpen] = useState(false);
  if (session.status === "working") return null;
  const done = session.items.filter((i): i is Extract<Item, { kind: "tool" }> => i.kind === "tool" && i.status === "completed");
  const files = new Map<string, string>();
  const commands: string[] = [];
  for (const t of done) {
    const input = (t.input ?? {}) as Record<string, unknown>;
    if (t.toolKind === "execute") {
      const c = input.command;
      commands.push(typeof c === "string" ? c : Array.isArray(c) ? c.join(" ") : t.title);
    } else if (t.toolKind === "edit" || t.toolKind === "delete" || t.toolKind === "move") {
      const verb = t.toolKind === "edit" ? "edited" : t.toolKind === "delete" ? "deleted" : "moved";
      const paths = t.diffs.length ? t.diffs.map((d) => d.path) : [String(input.path ?? input.file_path ?? input.abs_path ?? t.title)];
      for (const p of paths) files.set(p, verb);
    }
  }
  if (!files.size && !commands.length) return null;
  const count = (verb: string) => [...files.values()].filter((v) => v === verb).length;
  const parts = [
    (session.oldest ?? 0) > 0 && "in the messages loaded so far",
    count("edited") && `${count("edited")} file${count("edited") === 1 ? "" : "s"} edited`,
    count("deleted") && `${count("deleted")} deleted`,
    count("moved") && `${count("moved")} moved`,
    commands.length && `${commands.length} command${commands.length === 1 ? "" : "s"} run`,
  ].filter(Boolean);
  return (
    <div className="ml-[42px] rounded-xl border border-border bg-surface phone:ml-0">
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex w-full items-center gap-2 px-4 py-3 text-left text-[13.5px]">
        <ClipboardList className="size-4 shrink-0 text-muted" />
        <span className="font-medium text-fg">What this chat changed</span>
        <span className="min-w-0 flex-1 truncate text-muted">{parts.join(" · ")}</span>
        <ChevronDown className={clsx("size-4 shrink-0 text-muted transition-transform", open && "rotate-180")} />
      </button>
      {open && (
        <div className="flex flex-col gap-3 border-t border-border px-4 py-3">
          {files.size > 0 && (
            <ul className="flex flex-col gap-1">
              {[...files].map(([p, verb]) => (
                <li key={p} className="flex items-baseline gap-2 text-[13px]">
                  <span className={clsx("w-14 shrink-0 text-[12px]", verb === "deleted" ? "text-danger" : "text-muted")}>{verb}</span>
                  <code className="min-w-0 break-all text-fg">{p}</code>
                </li>
              ))}
            </ul>
          )}
          {commands.length > 0 && (
            <ul className="flex flex-col gap-1">
              {commands.map((c, i) => (
                <li key={i} className="flex items-baseline gap-2 text-[13px]">
                  <span className="w-14 shrink-0 text-[12px] text-muted">ran</span>
                  <code className="min-w-0 break-all text-fg">{c}</code>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

/** Text a person approves, with characters that can reorder or hide it spelled out. */
function visibleText(text: string): string {
  return text.replace(
    /[\u00ad\u061c\u180e\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g,
    (c) => `\u27e8U+${c.charCodeAt(0).toString(16).toUpperCase().padStart(4, "0")}\u27e9`,
  );
}

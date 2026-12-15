import clsx from "clsx";
import { ArrowUp, Brain, Check, ChevronRight, FileDiff, ListChecks, LoaderCircle, Lock, ShieldAlert, Square, Terminal, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { lineDiff } from "../lib/diff";
import { core } from "../core";
import { type Item, type SessionState, toast } from "../lib/store";
import { Markdown } from "./Markdown";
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

function UserMessage({ it }: { it: Extract<Item, { kind: "user" }> }) {
  const orch = it.author === "Orchestrator";
  return (
    <div className="flex gap-3.5">
      <Avatar who={orch ? "orchestrator" : "user"} label={orch ? "◆" : it.author.slice(0, 1).toUpperCase()} />
      <div className="min-w-0 flex-1">
        <Meta name={it.author} at={it.at} />
        <div className="prose-chat whitespace-pre-wrap">{it.text}</div>
      </div>
    </div>
  );
}

function AgentMessage({ it, agentName }: { it: Extract<Item, { kind: "agent" }>; agentName: string }) {
  return (
    <div className="flex gap-3.5">
      <Avatar who="agent" label="AI" />
      <div className="min-w-0 flex-1">
        <Meta name={agentName} at={it.at} />
        <Markdown text={it.text} />
      </div>
    </div>
  );
}

function Thought({ it }: { it: Extract<Item, { kind: "thought" }> }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="ml-[42px] max-w-[72ch]">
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
  for (const k of ["path", "file_path", "pattern", "query", "url"]) if (typeof i[k] === "string") return i[k] as string;
  return null;
}

function Tool({ it }: { it: Extract<Item, { kind: "tool" }> }) {
  const [open, setOpen] = useState(false);
  const summary = inputSummary(it.input);
  const hasBody = !!it.output || it.diffs.length > 0;
  const Icon = it.diffs.length ? FileDiff : Terminal;
  return (
    <div className="ml-[42px] max-w-[72ch] overflow-hidden rounded-lg border border-border bg-surface">
      <button onClick={() => setOpen((o) => !o)} className="flex w-full items-center gap-2.5 px-3 py-2 text-left hover:bg-surface-2" aria-expanded={open} disabled={!hasBody}>
        <ChevronRight className={clsx("size-4 shrink-0 text-muted transition-transform", open && "rotate-90", !hasBody && "opacity-0")} />
        <Icon className="size-4 shrink-0 text-muted" />
        <span className="shrink-0 text-[13.5px] text-fg">{it.title}</span>
        {summary && summary !== it.title && <code className="min-w-0 flex-1 truncate text-[12.5px] text-muted">{summary}</code>}
        <span className="flex-1" />
        {(it.status === "pending" || it.status === "in_progress") && <LoaderCircle className="size-4 shrink-0 animate-spin text-accent" />}
        {it.status === "completed" && <Check className="size-4 shrink-0 text-ok" />}
        {it.status === "failed" && <X className="size-4 shrink-0 text-danger" />}
      </button>
      {open && (
        <div className="border-t border-border bg-bg">
          {it.diffs.map((d) => (
            <Diff key={d.path} path={d.path} oldText={d.oldText} newText={d.newText} />
          ))}
          {it.output && <pre className="max-h-80 overflow-auto px-4 py-3 text-[13px] leading-[1.6] text-fg-soft">{it.output}</pre>}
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
        <span className="min-w-0 flex-1 truncate text-muted">{path}</span>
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
              <span className="whitespace-pre pr-4">{l.text}</span>
            </div>
          ),
        )}
      </pre>
    </div>
  );
}

function Plan({ it }: { it: Extract<Item, { kind: "plan" }> }) {
  return (
    <div className="ml-[42px] max-w-[72ch] rounded-lg border border-border bg-surface px-4 py-3">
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

export function PermissionCard({ it, session, compact }: { it: Extract<Item, { kind: "permission" }>; session: Pick<SessionState, "id">; compact?: boolean }) {
  const [busy, setBusy] = useState(false);
  const riskTone = { low: "text-ok", medium: "text-warn", high: "text-danger" }[it.risk];

  if (it.state !== "pending") {
    const allowed = it.state === "allowed";
    return (
      <div className={clsx("flex max-w-[72ch] items-center gap-2.5 rounded-lg border border-border bg-surface px-3 py-2 text-[13.5px]", !compact && "ml-[42px]")}>
        {allowed ? <Check className="size-4 shrink-0 text-ok" /> : <X className="size-4 shrink-0 text-danger" />}
        <code className="min-w-0 flex-1 truncate text-[12.5px] text-fg-soft">{it.summary}</code>
        <span className="shrink-0 text-muted">{it.reason ?? (allowed ? "Allowed" : "Denied")}</span>
      </div>
    );
  }

  const answer = async (decision: "allow" | "deny", scope: "once" | "session") => {
    setBusy(true);
    try {
      await core.sendInSession(session.id, { type: "permission_response", request_id: it.requestId, decision, scope });
    } catch (e) {
      toast(String(e instanceof Error ? e.message : e), "error");
      setBusy(false);
    }
  };

  return (
    <div className={clsx("max-w-[72ch] rounded-xl border border-warn/40 bg-warn-soft p-4", !compact && "ml-[42px]")} role="alert">
      <div className="flex items-center gap-2 text-[14px] font-semibold text-fg">
        <ShieldAlert className="size-[18px] text-warn" />
        {it.orchestrated ? "The orchestrator's agent wants to run this" : "Approval needed"}
        <span className={clsx("ml-auto text-[12px] font-medium uppercase tracking-[0.05em]", riskTone)}>{it.risk} risk</span>
      </div>
      <p className="mt-1 text-[13px] text-muted">{it.tool}</p>
      <pre className="mt-2.5 overflow-x-auto whitespace-pre-wrap break-all rounded-lg border border-border bg-surface px-3.5 py-2.5 text-[13.5px] text-fg">{it.summary}</pre>
      <div className="mt-4 flex flex-wrap gap-2">
        <Button variant="primary" disabled={busy} onClick={() => void answer("allow", "once")}>
          Allow once
        </Button>
        <Button disabled={busy} onClick={() => void answer("allow", "session")} title="Approves this exact command again for the rest of this chat. Anything different still asks.">
          Allow this exact command for the session
        </Button>
        <Button variant="danger" disabled={busy} onClick={() => void answer("deny", "once")}>
          Deny
        </Button>
      </div>
    </div>
  );
}

function Working() {
  return (
    <div className="ml-[42px] flex items-center gap-1.5 py-1" aria-label="Agent is working">
      {[0, 1, 2].map((i) => (
        <span key={i} className="size-1.5 animate-pulse-dot rounded-full bg-muted" style={{ animationDelay: `${i * 0.2}s` }} />
      ))}
    </div>
  );
}

/** Auto-approved by policy: the tool card already shows it ran. */
function isQuietResolution(it: Item) {
  return it.kind === "permission" && it.state === "allowed" && !!it.reason && /^allowed (by device policy|for this session)/.test(it.reason);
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
        {busy ? "Loading…" : `Show earlier messages (${session.oldest})`}
      </Button>
    </div>
  );
}

export function ChatItems({ session, agentName }: { session: SessionState; agentName: string }) {
  const waiting = session.items.some((i) => i.kind === "permission" && i.state === "pending");
  // Durable records, then what's streaming in for the current turn.
  const shown = session.live.length ? [...session.items, ...session.live] : session.items;
  return (
    <>
      <LoadEarlier session={session} />
      {shown.filter((it) => !isQuietResolution(it)).map((it) => (
        // Off-screen items skip layout and paint: long chats stay fast.
        <div key={it.id} className="cv-auto">
          {renderItem(it)}
        </div>
      ))}
      {session.status === "working" && !waiting && !session.live.some((i) => i.kind === "agent") && <Working />}
    </>
  );

  function renderItem(it: Item) {
        switch (it.kind) {
          case "user":
            return <UserMessage key={it.id} it={it} />;
          case "agent":
            return <AgentMessage key={it.id} it={it} agentName={agentName} />;
          case "thought":
            return <Thought key={it.id} it={it} />;
          case "tool":
            return <Tool key={it.id} it={it} />;
          case "plan":
            return <Plan key={it.id} it={it} />;
          case "permission":
            return <PermissionCard key={it.id} it={it} session={session} />;
          case "note":
            return (
              <p key={it.id} className={clsx("ml-[42px] text-[13.5px]", it.tone === "error" ? "text-danger" : "text-muted")}>
                {it.text}
              </p>
            );
        }
  }
}

export function Composer({
  onSend,
  disabled,
  placeholder,
  working,
  onStop,
  autoFocus,
}: {
  onSend: (text: string) => Promise<void> | void;
  disabled?: boolean;
  placeholder: string;
  working?: boolean;
  onStop?: () => void;
  autoFocus?: boolean;
}) {
  const [text, setText] = useState("");
  const ref = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "0px";
    el.style.height = `${Math.min(el.scrollHeight, 260)}px`;
  }, [text]);

  const send = async () => {
    const t = text.trim();
    if (!t || disabled) return;
    setText("");
    try {
      await onSend(t);
    } catch (e) {
      setText(t);
      toast(e instanceof Error ? e.message : String(e), "error");
    }
  };

  return (
    <div className="rounded-2xl border border-border bg-surface p-2 shadow-card focus-within:border-border-strong">
      <textarea
        ref={ref}
        value={text}
        disabled={disabled}
        autoFocus={autoFocus}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            void send();
          }
        }}
        rows={1}
        placeholder={placeholder}
        className="block w-full resize-none bg-transparent px-2.5 py-2 text-[15.5px] leading-[1.6] text-fg outline-none placeholder:text-muted disabled:cursor-not-allowed"
      />
      <div className="flex items-center gap-2 px-1 pt-1">
        <span className="flex items-center gap-1.5 text-[12px] text-muted">
          <Lock className="size-3.5" /> End-to-end encrypted
        </span>
        <span className="flex-1" />
        <span className="hidden text-[12px] text-muted sm:inline">Enter to send · Shift+Enter for a new line</span>
        {working && onStop ? (
          <Button size="sm" onClick={onStop} aria-label="Stop" className="size-8 px-0" title="Stop">
            <Square className="size-3.5 fill-current" />
          </Button>
        ) : (
          <Button variant="primary" size="sm" onClick={() => void send()} disabled={disabled || !text.trim()} aria-label="Send" className="size-8 px-0">
            <ArrowUp className="size-4" strokeWidth={2.4} />
          </Button>
        )}
      </div>
    </div>
  );
}

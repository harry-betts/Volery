import clsx from "clsx";
import { ArrowUp, Brain, Check, ChevronRight, FileDiff, ListChecks, LoaderCircle, Lock, ShieldAlert, Square, Terminal, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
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

function UserMessage({ it }: { it: Extract<Item, { kind: "user" }> }) {
  const orch = it.author === "Orchestrator";
  return (
    <div className="flex gap-3.5">
      <Avatar who={orch ? "orchestrator" : "user"} label={orch ? "◆" : it.author.slice(0, 1).toUpperCase()} />
      <div className="min-w-0 flex-1">
        <div className="mb-1 text-[13px] font-semibold text-fg">{it.author}</div>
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
        <div className="mb-1 text-[13px] font-semibold text-fg">{agentName}</div>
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
            <div key={d.path} className="border-b border-border last:border-b-0">
              <div className="px-4 pt-2 text-[12px] text-muted">{d.path}</div>
              <pre className="max-h-80 overflow-auto px-4 py-2 text-[12.5px] leading-[1.6]">
                {(d.oldText ?? "").split("\n").filter(Boolean).slice(0, 200).map((l, i) => (
                  <div key={`o${i}`} className="text-danger">- {l}</div>
                ))}
                {d.newText.split("\n").slice(0, 400).map((l, i) => (
                  <div key={`n${i}`} className="text-ok">+ {l}</div>
                ))}
              </pre>
            </div>
          ))}
          {it.output && <pre className="max-h-80 overflow-auto px-4 py-3 text-[13px] leading-[1.6] text-fg-soft">{it.output}</pre>}
        </div>
      )}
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

export function PermissionCard({ it, session, compact }: { it: Extract<Item, { kind: "permission" }>; session: SessionState; compact?: boolean }) {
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
        <Button disabled={busy} onClick={() => void answer("allow", "session")}>
          Allow this kind for the session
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

export function ChatItems({ session, agentName }: { session: SessionState; agentName: string }) {
  const waiting = session.items.some((i) => i.kind === "permission" && i.state === "pending");
  return (
    <>
      {session.items.filter((it) => !isQuietResolution(it)).map((it) => {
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
      })}
      {session.status === "working" && !waiting && <Working />}
    </>
  );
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

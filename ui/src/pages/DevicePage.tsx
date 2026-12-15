import type { AgentOption } from "../generated/AgentOption";
import { labelChoices, optionName, rank } from "../lib/agentOptions";
import clsx from "clsx";
import { FileDiff, FolderOpen, GitBranch, Lock, MessageSquarePlus, PanelRight, Settings2, Sparkles, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { ChatItems, Composer } from "../components/Chat";
import { ChangesPanel, FolderPicker } from "../components/DeviceTools";
import { SignIn } from "../components/SignIn";
import { WorkspacePanel, useSessionWorkspace } from "../components/Workspace";
import { Badge, Button, Field, Modal, StatusDot, inputClass } from "../components/ui";
import { core } from "../core";
import { type SessionState, forgetSession, markSeen, toast, useStore } from "../lib/store";
import { DeviceSettings } from "./DeviceSettings";

function agentName(info: { agents: { id: string; name: string }[] } | undefined, id: string) {
  return info?.agents.find((a) => a.id === id)?.name ?? (id === "mock" ? "Mock agent" : id || "Agent");
}

function SessionList({ device, active }: { device: string; active?: string }) {
  const sessions = useStore((s) =>
    Object.values(s.sessions)
      .filter((x) => x.device === device && x.agent !== "terminal")
      .sort((a, b) => b.lastActivity - a.lastActivity),
  );
  const more = useStore((s) => s.moreSessions);
  return (
    <div className="hidden w-64 shrink-0 flex-col border-r border-border lg:flex">
      <div className="p-3">
        <Link
          to={`/device/${device}`}
          className="flex h-9 w-full items-center justify-center gap-2 rounded-lg border border-border bg-surface-2 text-[14px] font-medium text-fg hover:border-border-strong"
        >
          <MessageSquarePlus className="size-4" /> New chat
        </Link>
      </div>
      <div className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto px-2 pb-3">
        {sessions.length === 0 && <p className="px-2 py-1 text-[13px] text-muted">No chats yet.</p>}
        {sessions.map((x) => (
          <Link
            key={x.id}
            to={`/device/${device}/s/${x.id}`}
            className={clsx("rounded-lg px-2.5 py-2 text-[13.5px] transition-colors", x.id === active ? "bg-surface-3 text-fg" : "text-fg-soft hover:bg-surface-2")}
          >
            <div className="flex items-center gap-2">
              <StatusDot online={x.status !== "ended"} busy={x.status === "working"} />
              <span className="min-w-0 flex-1 truncate">{x.title || "Untitled"}</span>
            </div>
            {(x.openedBy === "orchestrator" || x.task) && (
              <div className="mt-0.5 flex items-center gap-1 pl-[18px] text-[12px] text-muted">
                <Sparkles className="size-3" /> {x.task ? "Task orchestrator" : "Started by orchestrator"}
              </div>
            )}
          </Link>
        ))}
        {more && (
          <Button size="sm" variant="ghost" onClick={() => void core.moreSessions().catch((e) => toast(String(e), "error"))}>
            Load older chats
          </Button>
        )}
      </div>
    </div>
  );
}

function NewChat({ device }: { device: string }) {
  const info = useStore((s) => s.info[device]);
  const online = useStore((s) => s.online.has(device));
  const name = useStore((s) => s.roster?.endpoints.find((e) => e.id === device)?.name ?? "this device");
  const [agent, setAgent] = useState("");
  const [cwd, setCwd] = useState("");
  const [branch, setBranch] = useState("");
  const [picking, setPicking] = useState(false);
  const navigate = useNavigate();
  const agents = info?.agents ?? [];
  const chosen = agent || agents[0]?.id || "";
  const current = agents.find((a) => a.id === chosen);
  // Only what the person changed; everything else stays at the agent's default.
  const [picked, setPicked] = useState<Record<string, string>>({});
  const [mode, setMode] = useState("");
  const [signingIn, setSigningIn] = useState(false);
  const probed = useRef(new Set<string>());
  // The device learns an agent's models the first time (no prompt, nothing spent).
  useEffect(() => {
    if (
      !online ||
      !current ||
      (current.options.length && current.options.every((o) => o.default)) ||
      (!current.options.length && current.default_mode) ||
      current.signed_in === false ||
      current.id === "volery-orchestrator"
    )
      return;
    if (probed.current.has(current.id)) return;
    probed.current.add(current.id);
    void core.rpc(device, "agents.probe", { agent: current.id }).catch(() => {});
  }, [online, current, device]);
  const settings: AgentOption[] = current?.options.length
    ? // Mode has its own picker below.
      current.options.filter((o) => o.category !== "mode").sort((a, b) => rank(a) - rank(b))
    : current?.models.length && current.model_option
      ? [{ id: current.model_option, name: "Model", category: "model", choices: current.models, default: current.default_model }]
      : [];
  const hasModel = settings.some((o) => o.category === "model" || o.id === "model");
  const primary = settings.filter((o) => rank(o) < 3);
  const extra = settings.filter((o) => rank(o) >= 3);
  const [more, setMore] = useState(false);
  const optionField = (o: AgentOption) => (
    <Field key={o.id} label={optionName(o.id, o.name, current?.id)}>
      <select className={inputClass} value={picked[o.id] ?? o.default ?? ""} onChange={(e) => setPicked((p) => ({ ...p, [o.id]: e.target.value }))}>
        {!o.default && <option value="">Agent decides</option>}
        {labelChoices(o.choices, o.default, picked[o.id] ?? o.default).map((c) => (
          <option key={c.id} value={c.id} title={c.description ?? undefined}>
            {c.label}
          </option>
        ))}
      </select>
    </Field>
  );

  return (
    <div className="flex h-full min-w-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-3xl px-6 pb-6 pt-14 text-center xl:max-w-4xl 2xl:pt-24">
          <h2 className="text-[22px] font-semibold tracking-[-0.01em]">Start a chat with {name}</h2>
          <p className="mx-auto mt-2 max-w-lg text-[15px] leading-relaxed text-muted">
            {!online
              ? "This device is offline. Your message will wait for it."
              : agents.length
                ? "The agent runs on that machine with its own tools. Anything risky asks you first."
                : "No agents were found on this device. Install Claude Code, Hermes, Codex or another ACP agent there."}
          </p>
          {current?.signed_in === false && (
            <div className="mt-6 flex items-center gap-3 rounded-xl border border-warn/40 bg-warn-soft px-4 py-3 text-left text-[14px]">
              <span className="flex-1 text-fg-soft">
                {current.name} isn't signed in on {name}.
              </span>
              {current.can_sign_in && online && (
                <Button size="sm" variant="primary" onClick={() => setSigningIn(true)}>
                  Sign in
                </Button>
              )}
            </div>
          )}
          {signingIn && current && <SignIn device={device} agent={current.id} onClose={() => setSigningIn(false)} />}
          {agents.length > 0 && (
            <div className="mt-8 flex flex-col gap-4 text-left">
              <section className="rounded-xl border border-border bg-surface p-5">
                <h3 className="mb-4 text-[12px] font-medium uppercase tracking-[0.06em] text-muted">Agent</h3>
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3">
                  <Field label="Agent">
                    <select
                      className={inputClass}
                      value={chosen}
                      onChange={(e) => {
                        setAgent(e.target.value);
                        setPicked({});
                        setMode("");
                      }}
                    >
                      {agents.map((a) => (
                        <option key={a.id} value={a.id}>
                          {a.name}
                        </option>
                      ))}
                    </select>
                  </Field>
                  {!hasModel && (
                    <Field label="Model">
                      <select className={inputClass} disabled>
                        <option>{current?.signed_in === false ? "Sign in first" : current?.id === "volery-orchestrator" ? "Set in device settings" : "Loading models…"}</option>
                      </select>
                    </Field>
                  )}
                  {primary.filter((o) => rank(o) < 2).map(optionField)}
                  {current && current.modes.length > 1 && (
                    <Field label="Mode">
                      <select className={inputClass} value={mode || current.default_mode || ""} onChange={(e) => setMode(e.target.value)}>
                        {!current.default_mode && <option value="">Agent decides</option>}
                        {labelChoices(current.modes, current.default_mode, mode || current.default_mode).map((m) => (
                          <option key={m.id} value={m.id} title={m.description ?? undefined}>
                            {m.label}
                          </option>
                        ))}
                      </select>
                    </Field>
                  )}
                  {primary.filter((o) => rank(o) >= 2).map(optionField)}
                  {more && extra.map(optionField)}
                </div>
                {extra.length > 0 && !more && (
                  <button type="button" className="mt-4 text-[13.5px] text-muted hover:text-fg" onClick={() => setMore(true)}>
                    More options ({extra.map((o) => optionName(o.id, o.name, current?.id)).join(", ")})
                  </button>
                )}
              </section>
              <section className="rounded-xl border border-border bg-surface p-5">
                <h3 className="mb-4 text-[12px] font-medium uppercase tracking-[0.06em] text-muted">Where it works</h3>
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <Field label="Folder" hint="Empty means the home folder.">
                    <div className="flex gap-2">
                      <input className={inputClass} value={cwd} onChange={(e) => setCwd(e.target.value)} placeholder="~" spellCheck={false} />
                      <Button disabled={!online} onClick={() => setPicking(true)} title={online ? "Browse folders on the device" : "The device is offline"}>
                        <FolderOpen className="size-4" />
                      </Button>
                    </div>
                  </Field>
                  <Field label="Branch (optional)" hint="Works in its own git worktree of that folder.">
                    <div className="relative">
                      <GitBranch className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted" />
                      <input
                        className={clsx(inputClass, "pl-9")}
                        value={branch}
                        onChange={(e) => setBranch(e.target.value)}
                        placeholder="e.g. fix/login-timeout"
                        spellCheck={false}
                      />
                    </div>
                  </Field>
                </div>
              </section>
            </div>
          )}
          {picking && (
            <FolderPicker
              device={device}
              start={cwd}
              onClose={() => setPicking(false)}
              onPick={(p) => {
                setCwd(p);
                setPicking(false);
              }}
            />
          )}
        </div>
      </div>
      <div className="shrink-0 px-6 pb-6">
        <div className="mx-auto max-w-3xl xl:max-w-4xl">
          <Composer
            autoFocus
            disabled={!chosen}
            placeholder={chosen ? `Ask ${agentName(info, chosen)} on ${name}…` : "No agent available"}
            onSend={async (text) => {
              const b = branch.trim();
              const { session } = await core.openSession({
                device,
                agent: chosen,
                cwd: cwd.trim(),
                title: null,
                prompt: text,
                workspace: b ? { id: "", branch: b } : null,
                start: (() => {
                  const config = settings.filter((o) => picked[o.id] && picked[o.id] !== o.default).map((o): [string, string] => [o.id, picked[o.id]]);
                  const m = mode && mode !== current?.default_mode ? mode : null;
                  return m || config.length ? { mode: m, config } : null;
                })(),
              });
              navigate(`/device/${device}/s/${session}`);
            }}
          />
        </div>
      </div>
    </div>
  );
}

export function SessionView({ session, compactHeader, embedded }: { session: SessionState; compactHeader?: boolean; embedded?: boolean }) {
  const info = useStore((s) => s.info[session.device]);
  const deviceName = useStore((s) => s.roster?.endpoints.find((e) => e.id === session.device)?.name ?? "device");
  const bottom = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const scroller = useRef<HTMLDivElement>(null);
  const agentInfo = useStore((st) => st.info[session.device]?.agents.find((a) => a.id === session.agent));
  const name = agentName(info, session.agent);
  const online = useStore((s) => s.online.has(session.device));
  const [changes, setChanges] = useState(false);
  const [deleting, setDeleting] = useState(false);
  // Coding sessions work in a workspace: review, run and git live in a side panel.
  const [ws, refreshWs] = useSessionWorkspace(session.device, session.id, online && !embedded, session.items.length);
  const [panel, setPanel] = useState(() => window.matchMedia("(min-width: 1280px)").matches);
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const navigate = useNavigate();

  // History is fetched when a chat is first opened, not at sign-in.
  useEffect(() => {
    if (!session.loaded) void core.loadHistory(session.id).catch((e) => toast(String(e instanceof Error ? e.message : e), "error"));
  }, [session.id, session.loaded]);

  useEffect(() => {
    if (stick.current) void bottom.current?.scrollIntoView({ block: "end" });
  }, [session.items, session.live]);

  // Viewing a chat reads it.
  useEffect(() => {
    if (document.visibilityState === "visible") markSeen(session.id, session.lastActivity);
  }, [session.id, session.lastActivity]);

  const ended = session.status === "ended";
  return (
    <div className="flex h-full min-w-0 flex-1">
      <div className="flex h-full min-w-0 flex-1 flex-col">
        {!compactHeader && (
          <header className="flex h-14 shrink-0 items-center gap-3 border-b border-border px-6">
            <StatusDot online={!ended} busy={session.status === "working"} />
            <div className="min-w-0">
              <h1 className="truncate text-[15px] font-semibold">{session.title || "Chat"}</h1>
              <p className="truncate text-[12.5px] text-muted">
                {deviceName} · {name}
                {session.cwd && (
                  <>
                    {" · "}
                    <FolderOpen className="mb-px inline size-3.5" /> {session.cwd}
                  </>
                )}
              </p>
            </div>
            <span className="flex-1" />
            {ws ? (
              <Button size="sm" variant="ghost" onClick={() => setPanel(!panel)} title="Review, run commands, commit and open a PR">
                <PanelRight className="size-4" /> Workspace
              </Button>
            ) : (
              session.cwd && (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={!online}
                  onClick={() => setChanges(true)}
                  title={online ? "Uncommitted changes in this folder" : "The device is offline"}
                >
                  <FileDiff className="size-4" /> Changes
                </Button>
              )
            )}
            {changes && <ChangesPanel device={session.device} cwd={session.cwd} onClose={() => setChanges(false)} />}
            <span className="hidden xl:inline-flex">
              <Badge tone="ok">
                <Lock className="size-3" /> Post-quantum E2EE
              </Badge>
            </span>
            {ended && admin && (
              <Button size="sm" variant="ghost" onClick={() => setDeleting(true)} title="Delete this chat's history from the server">
                <Trash2 className="size-4" /> Delete
              </Button>
            )}
            {deleting && (
              <Modal title="Delete this chat?" onClose={() => setDeleting(false)}>
                <p className="text-[14.5px] leading-relaxed text-fg-soft">Its history is removed from the server for all your browsers. This can't be undone.</p>
                <div className="mt-6 flex justify-end gap-2">
                  <Button onClick={() => setDeleting(false)}>Cancel</Button>
                  <Button
                    variant="danger"
                    onClick={() => {
                      setDeleting(false);
                      void core.deleteSession(session.id).then(
                        () => {
                          navigate(`/device/${session.device}`);
                          forgetSession(session.id);
                          toast("Chat deleted.");
                        },
                        (e) => toast(String(e instanceof Error ? e.message : e), "error"),
                      );
                    }}
                  >
                    Delete chat
                  </Button>
                </div>
              </Modal>
            )}
            {!ended && (
              <Button
                size="sm"
                variant="ghost"
                onClick={() => void core.sendInSession(session.id, { type: "session_close" }).catch((e) => toast(String(e), "error"))}
                title="End this chat and stop the agent process"
              >
                <X className="size-4" /> End
              </Button>
            )}
          </header>
        )}
        <div
          ref={scroller}
          className="min-h-0 flex-1 overflow-y-auto"
          onScroll={(e) => {
            const el = e.currentTarget;
            stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          }}
        >
          <div className={clsx("mx-auto flex max-w-3xl flex-col gap-5 xl:max-w-4xl", embedded ? "px-4 py-4" : "px-6 py-8")}>
            <ChatItems session={session} agentName={name} />
            <div ref={bottom} />
          </div>
        </div>
        {embedded ? (
          <div className="shrink-0 border-t border-border px-4 py-2.5 text-right">
            <Link to={`/device/${session.device}/s/${session.id}`} className="text-[13px] font-medium text-accent hover:underline">
              Open full chat →
            </Link>
          </div>
        ) : (
          <div className="shrink-0 px-6 pb-6">
            <div className="mx-auto max-w-3xl xl:max-w-4xl">
              <Composer
                disabled={ended}
                working={session.status === "working"}
                onStop={() => void core.sendInSession(session.id, { type: "cancel" }).catch((e) => toast(String(e), "error"))}
                placeholder={ended ? "This chat has ended. Start a new one." : `Message ${name} on ${deviceName}…`}
                controls={session.controls}
                agent={agentInfo}
                allowImages
                onSetMode={(mode_id) => void core.sendInSession(session.id, { type: "set_mode", mode_id }).catch((e) => toast(String(e), "error"))}
                onSetConfig={(config_id, value) =>
                  void core
                    .sendInSession(session.id, {
                      type: "set_config_option",
                      config_id,
                      value,
                    })
                    .catch((e) => toast(String(e), "error"))
                }
                onSend={async (text, images) => {
                  // Omit `images` when empty: an `undefined` field isn't "missing" to the core.
                  await core.sendInSession(session.id, images.length ? { type: "prompt", text, images } : { type: "prompt", text });
                }}
              />
            </div>
          </div>
        )}
      </div>
      {ws && panel && (
        <WorkspacePanel
          device={session.device}
          session={session.id}
          title={session.title}
          row={ws}
          onClose={() => setPanel(false)}
          onArchived={() => {
            setPanel(false);
            refreshWs();
          }}
        />
      )}
    </div>
  );
}

export function DevicePage() {
  const { id, sid, tab } = useParams();
  const device = useStore((s) => s.roster?.endpoints.find((e) => e.id === id));
  const online = useStore((s) => (id ? s.online.has(id) : false));
  const session = useStore((s) => (sid ? s.sessions[sid] : undefined));
  if (!device || !id) return <div className="p-8 text-muted">This device isn't part of your account.</div>;

  return (
    <div className="flex h-full flex-col">
      <div className="flex h-12 shrink-0 items-center gap-3 border-b border-border px-4">
        <StatusDot online={online} />
        <span className="text-[14.5px] font-semibold">{device.name}</span>
        {device.orchestratorHost && (
          <Badge tone="accent">
            <Sparkles className="size-3" /> Orchestrator host
          </Badge>
        )}
        <span className="flex-1" />
        <Link to={`/device/${id}`} className="flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px] text-fg-soft hover:bg-surface-2 lg:hidden">
          <MessageSquarePlus className="size-4" /> New chat
        </Link>
        <Link
          to={tab === "settings" ? `/device/${id}` : `/device/${id}/settings`}
          className={clsx("flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-[13.5px]", tab === "settings" ? "bg-surface-3 text-fg" : "text-fg-soft hover:bg-surface-2")}
        >
          <Settings2 className="size-4" /> Device settings
        </Link>
      </div>
      {tab === "settings" ? (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <DeviceSettings id={id} />
        </div>
      ) : (
        <div className="flex min-h-0 flex-1">
          <SessionList device={id} active={sid} />
          {session ? <SessionView key={session.id} session={session} /> : <NewChat device={id} />}
        </div>
      )}
    </div>
  );
}

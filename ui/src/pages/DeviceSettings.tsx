import clsx from "clsx";
import { CheckCircle2, ShieldCheck, ChevronDown, ChevronRight, ExternalLink, FolderOpen, Plus, RefreshCw, Sparkles, Trash2, X } from "lucide-react";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router";
import { FolderPicker } from "../components/DeviceTools";
import { NumberInput } from "../components/NumberInput";
import { Button, CodeBox, Field, Modal, Spinner, inputClass } from "../components/ui";
import { SignIn } from "../components/SignIn";
import { ScheduledChecks } from "../components/ScheduledChecks";
import { POLICY_GRACE_MS, type SentPolicy, listNames, newAgents, policyStatus, samePolicy } from "../components/uiLogic";
import { core } from "../core";
import type { DevicePolicy } from "../generated/DevicePolicy";
import type { PermissionDefault } from "../generated/PermissionDefault";
import { type CatalogAgent, missingAgents } from "../lib/agentCatalog";
import { serverOrigin } from "../lib/desktop";
import { INSTALL_PS1_URL, INSTALL_SCRIPT_URL } from "../lib/project";
import { setNote, toast, useStore } from "../lib/store";

const KINDS: [string, string][] = [
  ["read", "Read files"],
  ["search", "Search"],
  ["think", "Think"],
  ["fetch", "Fetch from the web"],
  ["edit", "Edit files"],
  ["execute", "Run commands"],
  ["delete", "Delete files"],
  ["move", "Move files"],
];

/** Starting points for a device's permissions; the settings below fine-tune them. */
const PRESETS = [
  {
    id: "careful",
    label: "Careful",
    hint: "Asks before anything that changes the machine, in chats and in tasks.",
    policy: { default_permission: "ask", orchestrated_permission: "ask", orchestrated_ask_all: true, auto_allow_kinds: ["read", "search", "think"] },
  },
  {
    id: "balanced",
    label: "Balanced",
    hint: "Chats ask before changes; tasks only ask about dangerous actions.",
    policy: { default_permission: "ask", orchestrated_permission: "ask", orchestrated_ask_all: false, auto_allow_kinds: ["read", "search", "think"] },
  },
  {
    id: "trusting",
    label: "Trusting",
    hint: "Edits and everyday commands run without asking. Deleting files, moving them and commands that look dangerous (like rm -rf or sudo) still ask.",
    policy: { default_permission: "ask", orchestrated_permission: "ask", orchestrated_ask_all: false, auto_allow_kinds: ["read", "search", "think", "fetch", "edit", "execute"] },
  },
] as const satisfies {
  id: string;
  label: string;
  hint: string;
  policy: Pick<DevicePolicy, "default_permission" | "orchestrated_permission" | "orchestrated_ask_all" | "auto_allow_kinds">;
}[];

function presetOf(p: DevicePolicy) {
  const same = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((x) => b.includes(x));
  return PRESETS.find(
    (x) =>
      x.policy.default_permission === p.default_permission &&
      x.policy.orchestrated_permission === p.orchestrated_permission &&
      x.policy.orchestrated_ask_all === p.orchestrated_ask_all &&
      same(x.policy.auto_allow_kinds, p.auto_allow_kinds),
  )?.id;
}

const PERMISSION_LABEL: Record<PermissionDefault, string> = { ask: "Ask me", allow: "Allow without asking", deny: "Deny without asking" };

const MEMBER_NOTE = "Only admin browsers can change this.";

function errText(e: unknown) {
  return e instanceof Error ? e.message : String(e);
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="rounded-xl border border-border bg-surface p-5 shadow-card">
      <h2 className="text-[16px] font-semibold">{title}</h2>
      <div className="mt-4">{children}</div>
    </section>
  );
}

type UpdateMode = "patch" | "server" | "never";

type UpdateStatus = {
  version: string;
  latest: string | null;
  available: boolean;
  /** Missing from a 0.1.2 voleryd, which only knows `auto`. */
  mode?: UpdateMode;
  auto?: boolean;
  server?: string | null;
  rolledBack?: string | null;
  phase: "idle" | "checking" | "installing" | "restart_needed";
  error: string | null;
  chatsOutdated: boolean;
  /** The fingerprint of the key updates must be signed by; null: none (updates come from GitHub). Missing before 0.1.16. */
  releaseKey?: string | null;
};

/** A release key's short fingerprint, as `volery-release` prints it: the first 8 bytes of its SHA-256. */
async function fingerprint(keyHex: string): Promise<string> {
  const bytes = new Uint8Array((keyHex.trim().match(/../g) ?? []).map((b) => parseInt(b, 16)));
  const h = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)).slice(0, 8);
  const hex = [...h].map((b) => b.toString(16).padStart(2, "0").toUpperCase()).join("");
  return hex.match(/.{4}/g)!.join("-");
}

/** Whether updates must be signed with your own release key, and switching to the one your server publishes. */
function SignedReleases({ st, admin, busy, onPin }: { st: UpdateStatus; admin: boolean; busy: boolean; onPin: (key: string | null) => void }) {
  const [server, setServer] = useState<{ key: string; fpr: string } | null>(null);
  useEffect(() => {
    void core.serverReleaseKey().then(async (key) => setServer(key ? { key, fpr: await fingerprint(key) } : null));
  }, []);
  // A voleryd from before this could be changed, or a server without a key and a device without one: nothing to say.
  if (st.releaseKey === undefined || (!st.releaseKey && !server)) return null;
  const pinned = st.releaseKey;
  const matches = !!pinned && pinned === server?.fpr;
  return (
    <div className="flex flex-col gap-2 rounded-lg bg-surface-2 px-3.5 py-3 text-[13.5px] leading-relaxed">
      {pinned ? (
        <p className="flex flex-wrap items-center gap-x-1.5 text-fg-soft">
          <ShieldCheck className="size-4 shrink-0 text-ok" /> Only installs releases signed with your key <code className="text-fg">{pinned}</code>
          {!matches && server && <span className="text-warn">· your server now publishes {server.fpr}</span>}
        </p>
      ) : (
        <p className="text-fg-soft">
          Updates come from GitHub. Your server publishes a release key, <code className="text-fg">{server!.fpr}</code>. If that's the fingerprint <code>volery-release</code>{" "}
          showed you, this device can install your own signed releases instead.
        </p>
      )}
      {admin && server && !matches && (
        <div>
          <Button size="sm" disabled={busy} onClick={() => onPin(server.key)}>
            <ShieldCheck className="size-4" /> {pinned ? `Switch to ${server.fpr}` : "Use my signed releases"}
          </Button>
        </div>
      )}
    </div>
  );
}

const UPDATE_MODES: [UpdateMode, string][] = [
  ["patch", "Automatically (default)"],
  ["server", "When I update my server"],
  ["never", "Never"],
];

/** Which voleryd the device runs, and whether it keeps itself up to date. */
function Updates({ id, os, version, online, admin }: { id: string; os: string; version: string | undefined; online: boolean; admin: boolean }) {
  const [st, setSt] = useState<UpdateStatus | null>(null);
  // A voleryd from before it could update itself: one update by hand first.
  const [tooOld, setTooOld] = useState(false);
  const [busy, setBusy] = useState(false);
  const working = st?.phase === "checking" || st?.phase === "installing";
  useEffect(() => {
    if (!online) return;
    let gone = false;
    const load = () =>
      core.rpc(id, "update.status").then(
        (r) => {
          if (gone) return;
          setSt(r as UpdateStatus);
          setTooOld(false);
        },
        (e) => !gone && errText(e).includes("doesn't support") && setTooOld(true),
      );
    void load();
    const t = window.setInterval(() => void load(), working ? 2500 : 15_000);
    return () => {
      gone = true;
      clearInterval(t);
    };
  }, [id, online, working, version]);

  const call = async (method: string, params?: Record<string, unknown>) => {
    setBusy(true);
    try {
      setSt((await core.rpc(id, method, params)) as UpdateStatus);
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  if (!online) return <p className="text-[14px] text-muted">{version ? `Version ${version}. ` : ""}The device is offline.</p>;
  if (tooOld) {
    const windows = /windows/i.test(os);
    return (
      <div className="flex flex-col gap-3">
        <p className="text-[14px] leading-relaxed text-fg-soft">
          This device's voleryd{version ? ` (${version})` : ""} is too old to update itself. Update your server, then run this on the device once.
        </p>
        <CodeBox
          label={windows ? "Run in PowerShell on the device" : "Run in a terminal on the device"}
          text={windows ? `& ([scriptblock]::Create((irm ${INSTALL_PS1_URL}))) -Upgrade` : `curl -fsSL ${INSTALL_SCRIPT_URL} | VOLERY_SERVER=${serverOrigin()} sh -s -- --upgrade`}
        />
      </div>
    );
  }
  if (!st)
    return (
      <div className="flex items-center gap-2 text-[14px] text-muted">
        <Spinner /> Asking the device…
      </div>
    );

  // A 0.1.2 voleryd only has "on" (follow the server) and "off".
  const old = !st.mode;
  const mode: UpdateMode = st.mode ?? (st.auto === false ? "never" : "server");
  const modes = UPDATE_MODES.filter(([m]) => !old || m !== "patch").map(([m, label]) => [m, old && m === "server" ? "When I update my server (default)" : label] as const);
  const server = old ? st.latest : st.server;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-3">
        <div className="min-w-0 flex-1 text-[14.5px]" aria-live="polite">
          {st.phase === "installing" ? (
            <span className="flex items-center gap-2">
              <Spinner className="text-accent" /> Updating to {st.latest}…
            </span>
          ) : st.phase === "restart_needed" ? (
            `Version ${st.latest} is installed. Restart voleryd on the device to start using it.`
          ) : st.available ? (
            `Version ${st.version}. Version ${st.latest} is available.`
          ) : (
            <span className="flex items-center gap-2">
              <CheckCircle2 className="size-4 text-ok" /> Version {st.version}
              {server && server !== st.version ? `. Your server is on ${server}.` : ""}
            </span>
          )}
        </div>
        {admin && st.phase !== "restart_needed" && (
          <Button disabled={busy || working} onClick={() => void call("update.now")}>
            {st.available ? "Update now" : <>{st.phase === "checking" ? <Spinner /> : <RefreshCw className="size-4" />} Check now</>}
          </Button>
        )}
      </div>
      {st.error && <p className="text-[13.5px] leading-relaxed text-danger">{st.error}</p>}
      {st.rolledBack && (
        <p className="rounded-lg bg-surface-2 px-3.5 py-3 text-[13.5px] leading-relaxed text-fg-soft">
          Version {st.rolledBack} didn't work on this device, so it went back to {st.version}.
        </p>
      )}
      <Field label="Install updates">
        <select
          className={`${inputClass} sm:max-w-xs`}
          value={mode}
          disabled={!admin || busy}
          onChange={(e) => void call("update.set", old ? { auto: e.target.value !== "never" } : { mode: e.target.value })}
        >
          {modes.map(([m, label]) => (
            <option key={m} value={m}>
              {label}
            </option>
          ))}
        </select>
      </Field>
      <SignedReleases st={st} admin={admin} busy={busy} onPin={(key) => void call("update.set_release_key", { key })} />
      {/* Restarts by itself once nothing is running (a busy chat or a command in a terminal holds it back). */}
      {st.chatsOutdated && (
        <div className="flex flex-wrap items-center gap-3 rounded-lg bg-surface-2 px-3.5 py-3">
          <p className="min-w-[14rem] flex-1 text-[13.5px] leading-relaxed text-fg-soft">
            Open chats and terminals are still on the previous version. They switch over by themselves once nothing is running in them.
          </p>
          {admin && (
            <Button disabled={busy} onClick={() => void call("update.restart_chats")} title="This closes open terminals.">
              Restart them now
            </Button>
          )}
        </div>
      )}
      {!admin && <p className="text-[13px] text-muted">{MEMBER_NOTE}</p>}
    </div>
  );
}

type OrchConfig = { configured: boolean; provider?: string; model?: string; baseUrl?: string | null; effort?: string | null; tokenBudget?: number; hasKey?: boolean };

const PROVIDERS = [
  { id: "anthropic", label: "Anthropic (Claude)", model: "claude-opus-5-5", base: "" },
  { id: "openai", label: "OpenAI", model: "", base: "" },
  { id: "openrouter", label: "OpenRouter", model: "", base: "https://openrouter.ai/api/v1" },
  { id: "ollama", label: "Ollama on this device", model: "llama3.3", base: "http://localhost:11434/v1" },
];

const EFFORTS: [string, string][] = [
  ["low", "Low"],
  ["medium", "Medium"],
  ["high", "High (default)"],
  ["xhigh", "Extra high"],
  ["max", "Max"],
];

function providerOf(c: OrchConfig) {
  const b = c.baseUrl ?? "";
  return c.provider === "anthropic" ? "anthropic" : b.includes("openrouter") ? "openrouter" : b.includes("11434") ? "ollama" : "openai";
}

/** The built-in orchestrator's model: your own key, stored only on the device. */
function OrchestratorModel({ id, online, admin }: { id: string; online: boolean; admin: boolean }) {
  const [cfg, setCfg] = useState<OrchConfig | null>(null);
  const [open, setOpen] = useState(false);
  const [kind, setKind] = useState("anthropic");
  const [model, setModel] = useState("claude-opus-5-5");
  const [base, setBase] = useState("");
  const [key, setKey] = useState("");
  const [effort, setEffort] = useState("high");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!online) return;
    core.rpc(id, "orchestrator.get").then(
      (r) => {
        const c = r as OrchConfig;
        setCfg(c);
        if (c.configured) {
          setKind(providerOf(c));
          setModel(c.model ?? "");
          setBase(c.baseUrl ?? "");
          setEffort(c.effort ?? "high");
        }
      },
      (e) => setError(errText(e)),
    );
  }, [id, online]);

  const save = async (remove = false) => {
    setBusy(true);
    setError(null);
    try {
      const params = remove
        ? { remove: true }
        : {
            provider: kind === "anthropic" ? "anthropic" : "openai",
            model: model.trim(),
            baseUrl: base.trim() || undefined,
            apiKey: key.trim() || undefined,
            effort: kind === "anthropic" ? effort : undefined,
          };
      const r = (await core.rpc(id, "orchestrator.set", params)) as OrchConfig;
      setCfg(r);
      setKey("");
      if (remove) setOpen(false);
      toast(remove ? "Built-in orchestrator removed." : "Built-in orchestrator saved on the device.");
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(false);
    }
  };

  if (!online) return <p className="text-[14px] text-muted">The device is offline.</p>;
  if (!cfg && !error) return <Spinner />;
  const providerLabel = PROVIDERS.find((x) => x.id === kind)!.label;

  // Members see what is set up; changing it (and its key) is for admins.
  if (!admin) {
    return (
      <p className="text-[14px] leading-relaxed text-muted">
        {cfg?.configured ? `Built-in orchestrator: ${cfg.model} via ${providerLabel}.` : "The built-in orchestrator isn't set up."} {MEMBER_NOTE}
      </p>
    );
  }

  if (!cfg?.configured && !open) {
    return (
      <div className="flex flex-col items-start gap-2">
        {error && <p className="text-[13.5px] text-danger">{error}</p>}
        <Button size="sm" onClick={() => setOpen(true)}>
          <ChevronDown className="size-4" /> Use the built-in orchestrator (needs an API key)
        </Button>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="text-[13.5px] font-medium">Built-in orchestrator</div>
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Field label="Provider">
          <select
            className={inputClass}
            value={kind}
            onChange={(e) => {
              const n = PROVIDERS.find((x) => x.id === e.target.value)!;
              setKind(n.id);
              setModel(n.model);
              setBase(n.base);
            }}
          >
            {PROVIDERS.map((x) => (
              <option key={x.id} value={x.id}>
                {x.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Model">
          <input
            className={inputClass}
            value={model}
            onChange={(e) => setModel(e.target.value)}
            placeholder={kind === "openai" ? "e.g. gpt-5" : "Model name from the provider"}
            spellCheck={false}
          />
        </Field>
        {kind !== "anthropic" && (
          <Field label="API address" hint={kind === "openai" ? "Leave empty for api.openai.com." : undefined}>
            <input className={inputClass} value={base} onChange={(e) => setBase(e.target.value)} placeholder="https://…/v1" spellCheck={false} />
          </Field>
        )}
        {kind === "anthropic" && (
          <Field label="Effort">
            <select className={inputClass} value={effort} onChange={(e) => setEffort(e.target.value)}>
              {EFFORTS.map(([v, label]) => (
                <option key={v} value={v}>
                  {label}
                </option>
              ))}
            </select>
          </Field>
        )}
        {kind !== "ollama" && (
          <Field label="API key" hint={cfg?.hasKey ? "Leave empty to keep the saved key." : undefined}>
            <input
              className={inputClass}
              type="password"
              autoComplete="off"
              value={key}
              onChange={(e) => setKey(e.target.value)}
              placeholder={cfg?.hasKey ? "••••••••" : "Paste your key"}
            />
          </Field>
        )}
      </div>
      {error && <p className="text-[13.5px] text-danger">{error}</p>}
      <div className="flex gap-2">
        <Button variant="primary" disabled={busy || !model.trim()} onClick={() => void save()}>
          {cfg?.configured ? "Save" : "Set up orchestrator"}
        </Button>
        {cfg?.configured ? (
          <Button variant="ghost" disabled={busy} onClick={() => void save(true)}>
            Remove orchestrator
          </Button>
        ) : (
          <Button variant="ghost" disabled={busy} onClick={() => setOpen(false)}>
            Cancel
          </Button>
        )}
      </div>
    </div>
  );
}

function CatalogRow({ a }: { a: CatalogAgent }) {
  return (
    <div className="flex flex-col gap-2 py-3">
      <div className="flex items-baseline gap-2">
        <span className="text-[14.5px] font-medium">{a.name}</span>
        {a.vendor && <span className="text-[12.5px] text-muted">{a.vendor}</span>}
        <span className="flex-1" />
        <a href={a.docs} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 text-[13px] text-accent hover:underline">
          Docs <ExternalLink className="size-3.5" />
        </a>
      </div>
      {a.install && <CodeBox text={a.install} />}
      {a.note && <p className="text-[12.5px] leading-relaxed text-muted">{a.note}</p>}
    </div>
  );
}

/** Agents Volery knows how to run that aren't on this device yet. */
function AgentCatalog({ id, name, online, installed }: { id: string; name: string; online: boolean; installed: string[] }) {
  const [open, setOpen] = useState(false);
  const [all, setAll] = useState(false);
  const [checking, setChecking] = useState(false);
  const { popular, more } = missingAgents(installed);
  if (popular.length + more.length === 0) return null;
  const shown = all ? [...popular, ...more] : popular.length ? popular : more;
  const hidden = all ? 0 : popular.length ? more.length : 0;

  const check = async () => {
    setChecking(true);
    try {
      // The device looks for agents before it answers, so the reply is up to date.
      const r = (await core.rpc(id, "agents.refresh")) as { agents?: { id: string; name: string }[] } | null;
      const found = newAgents(installed, r?.agents ?? []);
      toast(found.length ? `Found ${listNames(found)}.` : `No new agents found on ${name}. If you just installed one, restart voleryd on the device.`);
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setChecking(false);
    }
  };

  return (
    <div className="mt-3 border-t border-border pt-3">
      <div className="flex items-center gap-2">
        <button
          type="button"
          className="flex flex-1 items-center gap-1.5 text-left text-[14px] font-medium text-fg-soft hover:text-fg"
          onClick={() => setOpen(!open)}
          aria-expanded={open}
        >
          <ChevronDown className={`size-4 transition-transform ${open ? "" : "-rotate-90"}`} /> Add another agent
        </button>
        <Button
          size="sm"
          variant="ghost"
          disabled={!online || checking}
          onClick={() => void check()}
          title={online ? `Look for newly installed agents on ${name}` : "The device is offline"}
        >
          {checking ? <Spinner /> : <RefreshCw className="size-4" />} Check again
        </Button>
      </div>
      {open && (
        <div className="mt-2">
          <div className="divide-y divide-border">
            {shown.map((a) => (
              <CatalogRow key={a.id} a={a} />
            ))}
          </div>
          {hidden > 0 && (
            <Button size="sm" variant="ghost" className="mt-2" onClick={() => setAll(true)}>
              Show all ({hidden} more)
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

function AgentsList({ id, online, admin }: { id: string; online: boolean; admin: boolean }) {
  const agents = useStore((s) => s.info[id]?.agents ?? []);
  const reported = useStore((s) => !!s.info[id]);
  const name = useStore((s) => s.roster?.endpoints.find((e) => e.id === id)?.name ?? "the device");
  const [signing, setSigning] = useState<string | null>(null);
  return (
    <div>
      {!reported ? (
        <p className="text-[14px] text-muted">No agents reported yet.</p>
      ) : agents.length === 0 ? (
        <p className="text-[14px] text-muted">No agents found.</p>
      ) : (
        <div className="divide-y divide-border">
          {agents.map((a) => (
            <div key={a.id} className="flex items-center gap-3 py-2.5">
              <div className="min-w-0 flex-1">
                <div className="text-[14.5px]">{a.name}</div>
                <div className="text-[12.5px] text-muted">
                  {[
                    a.signed_in === false ? "Not signed in" : a.signed_in == null && a.can_sign_in ? "Sign-in unknown" : null,
                    a.version,
                    a.models.length > 0 ? `${a.models.length} model${a.models.length === 1 ? "" : "s"}` : null,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </div>
              </div>
              {a.signed_in === true ? (
                <span className="flex items-center gap-1.5 text-[13px] text-ok">
                  <CheckCircle2 className="size-4" /> Signed in
                </span>
              ) : a.can_sign_in && admin ? (
                <Button
                  size="sm"
                  variant={a.signed_in === false ? "primary" : "ghost"}
                  disabled={!online}
                  onClick={() => setSigning(a.id)}
                  title={online ? undefined : "The device is offline"}
                >
                  Sign in
                </Button>
              ) : (
                a.signed_in === false && <span className="text-[13px] text-muted">Ask an admin to sign it in</span>
              )}
            </div>
          ))}
        </div>
      )}
      {reported && <AgentCatalog id={id} name={name} online={online} installed={agents.map((a) => a.id)} />}
      {signing && <SignIn device={id} agent={signing} onClose={() => setSigning(null)} />}
    </div>
  );
}

function PermissionSelect({ value, onChange }: { value: PermissionDefault; onChange: (v: PermissionDefault) => void }) {
  return (
    <select className={inputClass} value={value} onChange={(e) => onChange(e.target.value as PermissionDefault)}>
      {(Object.keys(PERMISSION_LABEL) as PermissionDefault[]).map((k) => (
        <option key={k} value={k}>
          {PERMISSION_LABEL[k]}
        </option>
      ))}
    </select>
  );
}

type TaskAsk = PermissionDefault | "ask_all";
const TASK_ASK_LABEL: Record<TaskAsk, string> = {
  ask: "Ask me about dangerous actions",
  ask_all: "Ask me about everything",
  allow: PERMISSION_LABEL.allow,
  deny: PERMISSION_LABEL.deny,
};
const taskAsk = (p: DevicePolicy): TaskAsk => (p.orchestrated_permission === "ask" && p.orchestrated_ask_all ? "ask_all" : p.orchestrated_permission);

/** Folders agents may work in: a list, not comma syntax. */
function FolderList({ device, online, value, onChange }: { device: string; online: boolean; value: string[]; onChange: (v: string[]) => void }) {
  const [text, setText] = useState("");
  const [picking, setPicking] = useState(false);
  const add = (path: string) => {
    const p = path.trim();
    if (p && !value.includes(p)) onChange([...value, p]);
    setText("");
  };
  return (
    <div className="flex flex-col gap-2">
      <div className="text-[13.5px] font-medium">Folders agents may work in</div>
      {value.length === 0 ? (
        <p className="text-[13.5px] text-muted">Only the home folder and its subfolders.</p>
      ) : (
        <ul className="flex flex-col gap-1.5">
          {value.map((f) => (
            <li key={f} className="flex items-center gap-2 rounded-lg border border-border bg-surface-2 py-1 pl-3 pr-1">
              <code className="min-w-0 flex-1 truncate text-[13px]">{f}</code>
              <Button size="sm" variant="ghost" onClick={() => onChange(value.filter((x) => x !== f))} aria-label={`Remove ${f}`} title="Remove">
                <X className="size-4" />
              </Button>
            </li>
          ))}
        </ul>
      )}
      <div className="flex gap-2">
        <input
          className={inputClass}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              add(text);
            }
          }}
          placeholder="~/code or /srv/data"
          aria-label="Folder to add"
          spellCheck={false}
        />
        <Button onClick={() => add(text)} disabled={!text.trim()}>
          <Plus className="size-4" /> Add
        </Button>
        <Button
          onClick={() => setPicking(true)}
          disabled={!online}
          title={online ? "Browse folders on the device" : "The device is offline"}
          aria-label="Browse folders on the device"
        >
          <FolderOpen className="size-4" />
        </Button>
      </div>
      {picking && (
        <FolderPicker
          device={device}
          start={text}
          onClose={() => setPicking(false)}
          onPick={(p) => {
            add(p);
            setPicking(false);
          }}
        />
      )}
    </div>
  );
}

/** Read-only view of a policy, for member browsers. */
function PolicySummary({ p, agentNames, dangerousOnly }: { p: DevicePolicy; agentNames: Record<string, string>; dangerousOnly: boolean }) {
  const kinds = KINDS.filter(([k]) => p.auto_allow_kinds.includes(k)).map(([, l]) => l);
  return (
    <dl className="grid grid-cols-1 gap-x-6 gap-y-2 text-[14px] sm:grid-cols-[220px_1fr]">
      <dt className="text-muted">Risky actions in your chats</dt>
      <dd>{PERMISSION_LABEL[p.default_permission]}</dd>
      <dt className="text-muted">In chats a task starts</dt>
      <dd>{p.orchestrator_may_start ? (dangerousOnly ? TASK_ASK_LABEL[taskAsk(p)] : PERMISSION_LABEL[p.orchestrated_permission]) : "Not allowed"}</dd>
      <dt className="text-muted">Always allowed</dt>
      <dd>{kinds.length ? kinds.join(", ") : "Nothing"}</dd>
      <dt className="text-muted">Folders</dt>
      <dd className="min-w-0 break-words">{p.allowed_cwds.length ? p.allowed_cwds.join(", ") : "Only the home folder and its subfolders"}</dd>
      <dt className="text-muted">Agents</dt>
      <dd>{p.allowed_agents.length ? p.allowed_agents.map((a) => agentNames[a] ?? a).join(", ") : "All installed agents"}</dd>
      <dt className="text-muted">Chats at once</dt>
      <dd>Up to {p.max_sessions}</dd>
      <dt className="text-muted">Unanswered requests</dt>
      <dd>Denied after {Math.round(p.approval_timeout_secs / 60)} min</dd>
    </dl>
  );
}

function PolicyEditor({ id, name, online, admin }: { id: string; name: string; online: boolean; admin: boolean }) {
  const current = useStore((s) => s.info[id]?.policy);
  const agents = useStore((s) => s.info[id]?.agents ?? []);
  // voleryd 0.1.6 and later can ask only about dangerous actions in tasks.
  const dangerousOnly = useStore((s) => versionAtLeast(s.info[id]?.version, [0, 1, 6]));
  // The policy the form started from, and the edits on top of it.
  const [base, setBase] = useState<DevicePolicy | null>(current ?? null);
  const [p, setP] = useState<DevicePolicy | null>(current ?? null);
  // What was last saved, what the device reported at that moment, and its reports since.
  const [sent, setSent] = useState<SentPolicy | null>(null);
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const [moreOpen, setMoreOpen] = useState(false);
  const dirty = !!(p && base && !samePolicy(p, base));
  // Applied: the device reports it. Different: a file on the device keeps some of it stricter.
  const status = policyStatus(sent, current, now);

  // Each report from the device after saving counts towards its answer.
  useEffect(() => {
    setSent((x) => (x ? { ...x, reports: x.reports + 1 } : x));
  }, [current]);
  // Look again once the grace after saving is over.
  useEffect(() => {
    if (!sent) return;
    const t = window.setTimeout(() => setNow(Date.now()), Math.max(0, sent.at + POLICY_GRACE_MS - Date.now()) + 50);
    return () => clearTimeout(t);
  }, [sent?.at, sent?.reports]);

  // Show what the device reports, unless you're in the middle of editing or it's
  // still applying what was saved (then keep showing that).
  useEffect(() => {
    if (!current || status === "waiting") return;
    if (!p || !base || !dirty) {
      setBase(current);
      setP(current);
    }
  }, [current, status]);

  if (!p) return <p className="text-[14px] text-muted">No permissions reported yet.</p>;
  if (!admin) {
    return (
      <div className="flex flex-col gap-3">
        <PolicySummary dangerousOnly={dangerousOnly} p={p} agentNames={Object.fromEntries(agents.map((a) => [a.id, a.name]))} />
        <p className="text-[13px] text-muted">{MEMBER_NOTE}</p>
      </div>
    );
  }

  const save = async () => {
    setBusy(true);
    try {
      await core.sendPolicy(id, p);
      const at = Date.now();
      setNow(at);
      setSent({ policy: p, before: current ?? null, at, reports: 0 });
      setBase(p);
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const edit = (patch: Partial<DevicePolicy>) => {
    setP({ ...p, ...patch });
    setSent(null);
  };
  const toggleKind = (k: string) => edit({ auto_allow_kinds: p.auto_allow_kinds.includes(k) ? p.auto_allow_kinds.filter((x) => x !== k) : [...p.auto_allow_kinds, k] });

  const preset = presetOf(p);
  return (
    <div className="flex flex-col gap-5">
      <div>
        <div role="radiogroup" aria-label="How careful" className="flex rounded-lg border border-border bg-surface-2 p-0.5 sm:inline-flex">
          {PRESETS.map((x) => (
            <button
              key={x.id}
              type="button"
              role="radio"
              aria-checked={preset === x.id}
              onClick={() => edit({ ...x.policy, auto_allow_kinds: [...x.policy.auto_allow_kinds] })}
              className={clsx(
                "h-8 flex-1 rounded-md px-3.5 text-[13.5px] font-medium transition-colors phone:h-10",
                preset === x.id ? "bg-surface text-fg shadow-card" : "text-muted hover:text-fg",
              )}
            >
              {x.label}
            </button>
          ))}
        </div>
        <p className="mt-2 text-[13px] text-muted">{PRESETS.find((x) => x.id === preset)?.hint ?? "Custom: your own mix of the settings below."}</p>
      </div>
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Field label="When you start a chat, risky actions…">
          <PermissionSelect value={p.default_permission} onChange={(v) => edit({ default_permission: v })} />
        </Field>
        {dangerousOnly ? (
          <Field
            label="When a task starts one…"
            hint={taskAsk(p) === "ask" ? "Asks before deleting, sudo, stopping services, pushing code, or touching keys or system files." : undefined}
          >
            <select
              className={inputClass}
              value={taskAsk(p)}
              onChange={(e) =>
                edit(
                  e.target.value === "ask_all"
                    ? { orchestrated_permission: "ask", orchestrated_ask_all: true }
                    : { orchestrated_permission: e.target.value as PermissionDefault, orchestrated_ask_all: false },
                )
              }
            >
              {(Object.keys(TASK_ASK_LABEL) as TaskAsk[]).map((k) => (
                <option key={k} value={k}>
                  {TASK_ASK_LABEL[k]}
                </option>
              ))}
            </select>
          </Field>
        ) : (
          <Field label="When the orchestrator starts one…">
            <PermissionSelect value={p.orchestrated_permission} onChange={(v) => edit({ orchestrated_permission: v })} />
          </Field>
        )}
      </div>
      <div>
        <div className="text-[13.5px] font-medium">Always allow</div>
        <div className="mt-2 flex flex-wrap gap-2">
          {KINDS.map(([k, label]) => (
            <label key={k} className="flex cursor-pointer items-center gap-2 rounded-lg border border-border bg-surface-2 px-3 py-1.5 text-[13.5px]">
              <input type="checkbox" className="accent-[var(--accent)]" checked={p.auto_allow_kinds.includes(k)} onChange={() => toggleKind(k)} />
              {label}
            </label>
          ))}
        </div>
      </div>
      <details className="group" open={moreOpen} onToggle={(e) => setMoreOpen(e.currentTarget.open)}>
        <summary className="flex cursor-pointer list-none items-center gap-1 text-[13.5px] text-muted hover:text-fg">
          <ChevronRight className="size-4 transition-transform group-open:rotate-90" /> Folders, limits and agents
        </summary>
        <div className="mt-4 flex flex-col gap-5">
          <FolderList device={id} online={online} value={p.allowed_cwds} onChange={(v) => edit({ allowed_cwds: v })} />
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <Field label="Max chats at once">
              <NumberInput min={1} max={1000} value={p.max_sessions} onChange={(n) => edit({ max_sessions: n })} />
            </Field>
            <Field label="Deny unanswered requests after (minutes)">
              <NumberInput min={1} max={1440} value={Math.max(1, Math.round(p.approval_timeout_secs / 60))} onChange={(n) => edit({ approval_timeout_secs: n * 60 })} />
            </Field>
          </div>
          <label className="flex items-center gap-2 text-[14px]">
            <input type="checkbox" className="accent-[var(--accent)]" checked={p.orchestrator_may_start} onChange={(e) => edit({ orchestrator_may_start: e.target.checked })} />
            Tasks may start chats here
          </label>
          {agents.length > 1 && (
            <div className="flex flex-col gap-1.5">
              <div className="text-[13.5px] font-medium">Agents that may run here</div>
              <div className="flex flex-wrap gap-2">
                {agents.map((a) => {
                  // An empty list means every agent (also ones installed later).
                  const all = p.allowed_agents.length === 0;
                  const on = all || p.allowed_agents.includes(a.id);
                  const ticked = all ? agents.map((x) => x.id) : p.allowed_agents;
                  return (
                    <label key={a.id} className="flex cursor-pointer items-center gap-2 rounded-lg border border-border bg-surface-2 px-3 py-1.5 text-[13.5px]">
                      <input
                        type="checkbox"
                        className="accent-[var(--accent)]"
                        checked={on}
                        // At least one agent stays allowed.
                        disabled={on && ticked.length === 1}
                        onChange={() => {
                          const next = on ? ticked.filter((x) => x !== a.id) : [...ticked, a.id];
                          edit({ allowed_agents: agents.every((x) => next.includes(x.id)) ? [] : next });
                        }}
                      />
                      {a.name}
                    </label>
                  );
                })}
              </div>
            </div>
          )}
        </div>
      </details>
      <div className="flex flex-wrap items-center gap-3">
        <Button variant="primary" disabled={busy || !dirty} onClick={() => void save()}>
          {busy ? <Spinner /> : "Save policy"}
        </Button>
        {dirty && (
          <Button variant="ghost" onClick={() => base && setP(base)}>
            Discard changes
          </Button>
        )}
        {!dirty && status && (
          <span className="flex items-center gap-1.5 text-[13.5px] text-muted">
            {status === "applied" ? (
              <>
                <CheckCircle2 className="size-4 text-ok" /> Applied on {name}
              </>
            ) : status === "stricter" ? (
              <>
                <CheckCircle2 className="size-4 text-ok" /> Applied on {name}. policy.local.json there keeps some settings stricter.
              </>
            ) : (
              <>
                <Spinner /> Waiting for {name} to apply it{online ? "" : " (it's offline)"}
              </>
            )}
          </span>
        )}
      </div>
    </div>
  );
}

type AlwaysEntry = { kind: string; summary: string };

/** Commands and files someone answered "Always allow" for, with a way to take that back. */
function AlwaysAllowed({ id, online, admin }: { id: string; online: boolean; admin: boolean }) {
  const [entries, setEntries] = useState<AlwaysEntry[]>([]);
  useEffect(() => {
    if (!online) return;
    let gone = false;
    core.rpc(id, "always_allow.list").then(
      (r) => !gone && setEntries((r as { entries?: AlwaysEntry[] }).entries ?? []),
      () => {}, // a voleryd from before this existed
    );
    return () => {
      gone = true;
    };
  }, [id, online]);
  if (!entries.length) return null;
  const remove = async (e: AlwaysEntry) => {
    try {
      const r = (await core.rpc(id, "always_allow.remove", { kind: e.kind, summary: e.summary })) as { entries: AlwaysEntry[] };
      setEntries(r.entries);
    } catch (err) {
      toast(errText(err), "error");
    }
  };
  return (
    <div className="mt-6 border-t border-border pt-5">
      <div className="text-[13.5px] font-medium">Always allowed without asking</div>
      <ul className="mt-2 flex flex-col gap-2">
        {entries.map((e) => (
          <li key={`${e.kind}\0${e.summary}`} className="flex items-center gap-2 rounded-lg border border-border bg-surface-2 py-1.5 pl-3 pr-1.5">
            <code className="min-w-0 flex-1 break-all text-[12.5px]">{e.summary}</code>
            {admin && (
              <Button variant="ghost" size="sm" onClick={() => void remove(e)}>
                Remove
              </Button>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** "Tasks across devices": may this device host tasks, and with which orchestrator. */
function TaskHosting({ id, host, online, admin, busy, setHost }: { id: string; host: boolean; online: boolean; admin: boolean; busy: boolean; setHost: (on: boolean) => void }) {
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-3">
        {host && <Sparkles className="size-5 text-accent" />}
        <span className="flex-1 text-[14.5px]">{host ? "This device can host tasks." : "This device doesn't host tasks."}</span>
        {admin && (
          <Button disabled={busy} onClick={() => setHost(!host)}>
            {host ? (
              "Stop hosting tasks"
            ) : (
              <>
                <Sparkles className="size-4" /> Let this device host tasks
              </>
            )}
          </Button>
        )}
      </div>
      {!admin && <p className="text-[13px] text-muted">{MEMBER_NOTE}</p>}
      {host && (
        <div className="border-t border-border pt-4">
          <OrchestratorModel id={id} online={online} admin={admin} />
        </div>
      )}
    </div>
  );
}

function DeviceSettingsFor({ id }: { id: string }) {
  const d = useStore((s) => s.roster?.endpoints.find((e) => e.id === id));
  const info = useStore((s) => s.info[id]);
  const note = useStore((s) => s.notes[id] ?? "");
  const online = useStore((s) => s.online.has(id));
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const [name, setName] = useState(d?.name ?? "");
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const navigate = useNavigate();
  if (!d) return null;

  const edit = async (op: "rename" | "revoke" | "orchestrator", arg?: string) => {
    setBusy(true);
    try {
      await core.rosterEdit(op, id, arg);
      if (op === "revoke") navigate("/devices");
      else if (op === "rename") toast(`Renamed to ${arg}.`);
    } catch (e) {
      toast(errText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-5 px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
      <Section title="Device">
        <div className="flex flex-col gap-4">
          {admin && (
            <form
              className="flex gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                if (name.trim() && name.trim() !== d.name) void edit("rename", name.trim());
              }}
            >
              <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} aria-label="Name" />
              <Button type="submit" disabled={busy || !name.trim() || name.trim() === d.name}>
                Rename
              </Button>
            </form>
          )}
          <dl className="grid grid-cols-[120px_1fr] gap-y-2 text-[14px] sm:grid-cols-[140px_1fr]">
            {!admin && (
              <>
                <dt className="text-muted">Name</dt>
                <dd>{d.name}</dd>
              </>
            )}
            <dt className="text-muted">Hostname</dt>
            <dd className="min-w-0 break-words">{info?.hostname ?? "—"}</dd>
            <dt className="text-muted">System</dt>
            <dd className="min-w-0 break-words">{info?.os ?? "—"}</dd>
            <dt className="text-muted">Safety code</dt>
            <dd>
              <code>{d.safetyCode}</code>
            </dd>
          </dl>
        </div>
      </Section>

      <Section title="Updates">
        <Updates id={id} os={info?.os ?? ""} version={info?.version} online={online} admin={admin} />
      </Section>

      <Section title="Agents">
        <AgentsList id={id} online={online} admin={admin} />
      </Section>

      <Section title="Scheduled checks">
        <ScheduledChecks id={id} online={online} admin={admin} />
      </Section>

      <Section title="Permissions">
        <PolicyEditor id={id} name={d.name} online={online} admin={admin} />
        <AlwaysAllowed id={id} online={online} admin={admin} />
      </Section>

      <Section title="Tasks across devices">
        <div className="flex flex-col gap-5">
          <TaskHosting id={id} host={d.orchestratorHost} online={online} admin={admin} busy={busy} setHost={(on) => void edit("orchestrator", on ? "on" : "off")} />
          <Field label="What tasks should know about this device" hint="Tasks read this when they plan work across your devices.">
            <textarea
              className={`${inputClass} h-20 resize-y py-2`}
              value={note}
              onChange={(e) => setNote(id, e.target.value)}
              placeholder="e.g. Media + backups. ZFS pool at /mnt/tank."
            />
          </Field>
        </div>
      </Section>

      {admin && (
        <Section title="Remove device">
          <Button variant="danger" onClick={() => setConfirm(true)}>
            <Trash2 className="size-4" /> Remove {d.name}
          </Button>
        </Section>
      )}

      {confirm && (
        <Modal title={`Remove ${d.name}?`} onClose={() => setConfirm(false)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">It will be disconnected at once. Its chat history is kept.</p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setConfirm(false)}>Cancel</Button>
            <Button variant="danger" disabled={busy} onClick={() => void edit("revoke")}>
              Remove
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

/** Settings for one device. Keyed by id, so moving to another device's settings
 * never carries over a half-edited policy or name. */
export function DeviceSettings({ id }: { id: string }) {
  return <DeviceSettingsFor key={id} id={id} />;
}

function versionAtLeast(v: string | undefined, min: [number, number, number]) {
  const n = (v ?? "").split(".").map((x) => parseInt(x, 10) || 0);
  for (let i = 0; i < 3; i++) if ((n[i] ?? 0) !== min[i]) return (n[i] ?? 0) > min[i];
  return true;
}

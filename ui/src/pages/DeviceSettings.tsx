import { CheckCircle2, ShieldCheck, Sparkles, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router";
import { Button, Field, Modal, Spinner, inputClass } from "../components/ui";
import { SignIn } from "../components/SignIn";
import { core } from "../core";
import type { DevicePolicy } from "../generated/DevicePolicy";
import type { PermissionDefault } from "../generated/PermissionDefault";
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

function Section({ title, children, hint }: { title: string; hint?: string; children: React.ReactNode }) {
  return (
    <section className="rounded-xl border border-border bg-surface p-5 shadow-card">
      <h2 className="text-[16px] font-semibold">{title}</h2>
      {hint && <p className="mt-1 text-[14px] leading-relaxed text-muted">{hint}</p>}
      <div className="mt-4">{children}</div>
    </section>
  );
}

type OrchConfig = { configured: boolean; provider?: string; model?: string; baseUrl?: string | null; effort?: string | null; tokenBudget?: number; hasKey?: boolean };

const PROVIDERS = [
  { id: "anthropic", label: "Anthropic (Claude)", model: "claude-opus-5-5", base: "" },
  { id: "openai", label: "OpenAI", model: "", base: "" },
  { id: "openrouter", label: "OpenRouter", model: "", base: "https://openrouter.ai/api/v1" },
  { id: "ollama", label: "Ollama on this device", model: "llama3.3", base: "http://localhost:11434/v1" },
];

/** The built-in orchestrator's model: your own key, stored only on the device. */
function OrchestratorModel({ id, online, admin }: { id: string; online: boolean; admin: boolean }) {
  const [cfg, setCfg] = useState<OrchConfig | null>(null);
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
          const b = c.baseUrl ?? "";
          setKind(c.provider === "anthropic" ? "anthropic" : b.includes("openrouter") ? "openrouter" : b.includes("11434") ? "ollama" : "openai");
          setModel(c.model ?? "");
          setBase(b);
          setEffort(c.effort ?? "high");
        }
      },
      (e) => setError(e instanceof Error ? e.message : String(e)),
    );
  }, [id, online]);

  const save = async (remove = false) => {
    setBusy(true);
    setError(null);
    try {
      const params = remove
        ? { remove: true }
        : { provider: kind === "anthropic" ? "anthropic" : "openai", model: model.trim(), baseUrl: base.trim() || undefined, apiKey: key.trim() || undefined, effort: kind === "anthropic" ? effort : undefined };
      const r = (await core.rpc(id, "orchestrator.set", params)) as OrchConfig;
      setCfg(r);
      setKey("");
      toast(remove ? "Orchestrator model removed." : "Orchestrator model saved on the device.");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  if (!online) return <p className="text-[14px] text-muted">The device is offline.</p>;
  if (!cfg && !error) return <Spinner />;
  const p = PROVIDERS.find((x) => x.id === kind)!;
  return (
    <div className="flex flex-col gap-4">
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Field label="Provider">
          <select
            className={inputClass}
            disabled={!admin}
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
          <input className={inputClass} disabled={!admin} value={model} onChange={(e) => setModel(e.target.value)} placeholder={kind === "openai" ? "e.g. gpt-5" : "model id"} spellCheck={false} />
        </Field>
        {kind !== "anthropic" && (
          <Field label="Endpoint" hint={kind === "openai" ? "Leave empty for api.openai.com." : undefined}>
            <input className={inputClass} disabled={!admin} value={base} onChange={(e) => setBase(e.target.value)} placeholder="https://…/v1" spellCheck={false} />
          </Field>
        )}
        {kind === "anthropic" && (
          <Field label="Effort" hint="Higher thinks harder and costs more.">
            <select className={inputClass} disabled={!admin} value={effort} onChange={(e) => setEffort(e.target.value)}>
              {["low", "medium", "high", "xhigh", "max"].map((x) => (
                <option key={x} value={x}>
                  {x}
                </option>
              ))}
            </select>
          </Field>
        )}
        {kind !== "ollama" && (
          <Field label="API key" hint={cfg?.hasKey ? "A key is saved. Leave empty to keep it." : "Sent encrypted to the device and stored only there."}>
            <input className={inputClass} disabled={!admin} type="password" autoComplete="off" value={key} onChange={(e) => setKey(e.target.value)} placeholder={cfg?.hasKey ? "••••••••" : "Paste your key"} />
          </Field>
        )}
      </div>
      {error && <p className="text-[13.5px] text-danger">{error}</p>}
      {admin ? (
        <div className="flex gap-2">
          <Button variant="primary" disabled={busy || !model.trim()} onClick={() => void save()}>
            {cfg?.configured ? "Save" : "Set up orchestrator"}
          </Button>
          {cfg?.configured && (
            <Button variant="ghost" disabled={busy} onClick={() => void save(true)}>
              Remove
            </Button>
          )}
        </div>
      ) : (
        <p className="text-[13px] text-muted">Only admin browsers can change this.</p>
      )}
      <p className="text-[13px] leading-relaxed text-muted">
        {p.label === "Ollama on this device" ? "Runs on this device; nothing leaves it." : "Calls go from this device to the provider with your key; you pay the provider directly."} The orchestrator only gets the fleet tools for a task's granted devices, and can't approve anything.
      </p>
    </div>
  );
}

function AgentsList({ id, online }: { id: string; online: boolean }) {
  const agents = useStore((s) => s.info[id]?.agents ?? []);
  const [signing, setSigning] = useState<string | null>(null);
  if (!agents.length) return <p className="text-[14px] text-muted">No agents found on this device.</p>;
  return (
    <div className="divide-y divide-border">
      {agents.map((a) => (
        <div key={a.id} className="flex items-center gap-3 py-2.5">
          <div className="min-w-0 flex-1">
            <div className="text-[14.5px]">{a.name}</div>
            <div className="text-[12.5px] text-muted">
              {[a.signed_in === false ? "Not signed in" : a.signed_in == null ? "Volery can't check its sign-in" : null, a.models.length > 0 ? `${a.models.length} model${a.models.length === 1 ? "" : "s"}` : null]
                .filter(Boolean)
                .join(" · ")}
            </div>
          </div>
          {a.signed_in === true ? (
            <span className="flex items-center gap-1.5 text-[13px] text-ok">
              <CheckCircle2 className="size-4" /> Signed in
            </span>
          ) : (
            a.can_sign_in && (
              <Button size="sm" variant={a.signed_in === false ? "primary" : "ghost"} disabled={!online} onClick={() => setSigning(a.id)}>
                Sign in
              </Button>
            )
          )}
        </div>
      ))}
      {signing && <SignIn device={id} agent={signing} onClose={() => setSigning(null)} />}
    </div>
  );
}

function PermissionSelect({ value, onChange }: { value: PermissionDefault; onChange: (v: PermissionDefault) => void }) {
  return (
    <select className={inputClass} value={value} onChange={(e) => onChange(e.target.value as PermissionDefault)}>
      <option value="ask">Ask me</option>
      <option value="allow">Allow without asking</option>
      <option value="deny">Deny without asking</option>
    </select>
  );
}

function PolicyEditor({ id }: { id: string }) {
  const current = useStore((s) => s.info[id]?.policy);
  const agents = useStore((s) => s.info[id]?.agents ?? []);
  const [p, setP] = useState<DevicePolicy | null>(current ?? null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (current && !p) setP(current);
  }, [current, p]);
  if (!p) return <p className="text-[14px] text-muted">The device hasn't reported its policy yet (it needs to be online once).</p>;

  const save = async () => {
    setBusy(true);
    try {
      await core.sendPolicy(id, p);
      toast("Policy sent. The device confirms when it's applied.");
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };
  const toggleKind = (k: string) =>
    setP({ ...p, auto_allow_kinds: p.auto_allow_kinds.includes(k) ? p.auto_allow_kinds.filter((x) => x !== k) : [...p.auto_allow_kinds, k] });

  return (
    <div className="flex flex-col gap-5">
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Field label="When you start a chat, risky actions…">
          <PermissionSelect value={p.default_permission} onChange={(v) => setP({ ...p, default_permission: v })} />
        </Field>
        <Field label="When the orchestrator starts one…" hint="Stricter by default: these come from an AI, not you.">
          <PermissionSelect value={p.orchestrated_permission} onChange={(v) => setP({ ...p, orchestrated_permission: v })} />
        </Field>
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
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
        <Field label="Allowed folders" hint="Comma-separated. Empty = home folder only.">
          <input
            className={inputClass}
            value={p.allowed_cwds.join(", ")}
            onChange={(e) => setP({ ...p, allowed_cwds: e.target.value.split(",").map((x) => x.trim()).filter(Boolean) })}
            placeholder="~"
          />
        </Field>
        <Field label="Max chats at once">
          <input className={inputClass} type="number" min={1} max={32} value={p.max_sessions} onChange={(e) => setP({ ...p, max_sessions: Number(e.target.value) || 1 })} />
        </Field>
        <Field label="Ask timeout (minutes)" hint="Unanswered requests are denied.">
          <input
            className={inputClass}
            type="number"
            min={1}
            value={Math.round(p.approval_timeout_secs / 60)}
            onChange={(e) => setP({ ...p, approval_timeout_secs: Math.max(1, Number(e.target.value) || 1) * 60 })}
          />
        </Field>
      </div>
      <div className="flex flex-wrap gap-4">
        <label className="flex items-center gap-2 text-[14px]">
          <input type="checkbox" className="accent-[var(--accent)]" checked={p.orchestrator_may_start} onChange={(e) => setP({ ...p, orchestrator_may_start: e.target.checked })} />
          The orchestrator may start chats here
        </label>
      </div>
      {agents.length > 1 && (
        <Field label="Allowed agents" hint="None ticked = all installed agents.">
          <div className="flex flex-wrap gap-2">
            {agents.map((a) => (
              <label key={a.id} className="flex items-center gap-2 rounded-lg border border-border bg-surface-2 px-3 py-1.5 text-[13.5px]">
                <input
                  type="checkbox"
                  className="accent-[var(--accent)]"
                  checked={p.allowed_agents.includes(a.id)}
                  onChange={() => setP({ ...p, allowed_agents: p.allowed_agents.includes(a.id) ? p.allowed_agents.filter((x) => x !== a.id) : [...p.allowed_agents, a.id] })}
                />
                {a.name}
              </label>
            ))}
          </div>
        </Field>
      )}
      <p className="flex items-start gap-2 text-[13px] leading-relaxed text-muted">
        <ShieldCheck className="mt-0.5 size-4 shrink-0 text-ok" />
        Signed by your account key; the device checks the signature. A local file on the device (policy.local.json) can only make this stricter.
      </p>
      <div>
        <Button variant="primary" disabled={busy} onClick={() => void save()}>
          {busy ? <Spinner /> : "Save policy"}
        </Button>
      </div>
    </div>
  );
}

export function DeviceSettings({ id }: { id: string }) {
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
      if (op === "revoke") navigate("/");
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-5 px-8 py-8">
      <Section title="Device">
        <div className="flex flex-col gap-4">
          <div className="flex gap-2">
            <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} aria-label="Name" />
            <Button disabled={busy || !name.trim() || name === d.name} onClick={() => void edit("rename", name.trim())}>
              Rename
            </Button>
          </div>
          <dl className="grid grid-cols-[140px_1fr] gap-y-2 text-[14px]">
            <dt className="text-muted">Hostname</dt>
            <dd>{info?.hostname ?? "—"}</dd>
            <dt className="text-muted">System</dt>
            <dd>{info?.os ?? "—"}</dd>
            <dt className="text-muted">voleryd</dt>
            <dd>{info?.version ?? "—"}</dd>
            <dt className="text-muted">Safety code</dt>
            <dd>
              <code>{d.safetyCode}</code>
            </dd>
          </dl>
          <Field label="Notes for the orchestrator" hint="What this machine is for, where things live. Shown to the orchestrator in tasks. Synced, encrypted, between your browsers.">
            <textarea className={`${inputClass} h-20 resize-y py-2`} value={note} onChange={(e) => setNote(id, e.target.value)} placeholder="e.g. Media + backups. ZFS pool at /mnt/tank." />
          </Field>
        </div>
      </Section>

      <Section title="Agents" hint="AI agents installed on this device. Sign them in to their providers from here; the credentials stay on the device.">
        <AgentsList id={id} online={online} />
      </Section>

      <Section title="Permissions" hint="What the agents on this device may do without asking.">
        <PolicyEditor id={id} />
      </Section>

      <Section title="Orchestration" hint="Devices that may host tasks: run the orchestrator that coordinates other devices. Each task picks one.">
        {d.orchestratorHost ? (
          <div className="flex items-center gap-3">
            <Sparkles className="size-5 text-accent" />
            <span className="flex-1 text-[14.5px]">This device can host tasks.</span>
            <Button disabled={busy} onClick={() => void edit("orchestrator", "off")}>
              Stop hosting
            </Button>
          </div>
        ) : (
          <Button disabled={busy} onClick={() => void edit("orchestrator", "on")}>
            <Sparkles className="size-4" /> Let this device host tasks
          </Button>
        )}
      </Section>

      <Section title="Orchestrator model" hint="The built-in orchestrator uses a model of your choice with your own key. It then shows up as an agent for tasks on this device.">
        <OrchestratorModel id={id} online={online} admin={admin} />
      </Section>

      <Section title="Remove device">
        <p className="text-[14px] leading-relaxed text-muted">Its keys stop working immediately. The server disconnects it and every other device ignores it.</p>
        <Button variant="danger" className="mt-3" onClick={() => setConfirm(true)}>
          <Trash2 className="size-4" /> Remove {d.name}
        </Button>
      </Section>

      {confirm && (
        <Modal title={`Remove ${d.name}?`} onClose={() => setConfirm(false)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">You can add it again later with a new install code. Its chat history stays readable here.</p>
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

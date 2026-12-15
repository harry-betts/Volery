import { Bell, CheckCircle2, History, KeyRound, Link2, LoaderCircle, LogOut, Monitor, RefreshCw, ShieldCheck, Trash2, XCircle } from "lucide-react";
import { useEffect, useState } from "react";
import clsx from "clsx";
import { Badge, Button, Field, Modal, PageHeader, Spinner, inputClass } from "../components/ui";
import { type SelfTestResult, core } from "../core";
import { disablePush, enablePush } from "../lib/notifications";
import { ISSUES_URL, REPO_URL } from "../lib/project";
import { toast, useStore } from "../lib/store";

function Row({ label, value }: { label: string; value: React.ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-6 py-2.5 text-[14px]">
      <span className="text-muted">{label}</span>
      <span className="text-right text-fg">{value}</span>
    </div>
  );
}

const RETENTION = [
  { days: 0, label: "Keep forever" },
  { days: 30, label: "30 days" },
  { days: 90, label: "90 days" },
  { days: 365, label: "1 year" },
];

function NotificationsCard() {
  const supported = "serviceWorker" in navigator && "PushManager" in window && "Notification" in window;
  const [on, setOn] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [serverKey, setServerKey] = useState<string | null | undefined>(undefined);

  useEffect(() => {
    core.pushKey().then(setServerKey, () => setServerKey(null));
    if (!supported) return;
    void navigator.serviceWorker.getRegistration("/sw.js").then(async (r) => setOn(!!(r && (await r.pushManager.getSubscription()))));
  }, [supported]);

  const run = async (on: boolean) => {
    setBusy(true);
    try {
      if (on) await enablePush(serverKey!);
      else await disablePush();
      setOn(on);
      if (on) toast("Notifications on. Your devices encrypt them for this browser only.");
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card title="Notifications" icon={Bell}>
      <p className="mb-3 text-[14px] leading-relaxed text-muted">
        Get notified when an agent needs your approval or finishes, even with Volery closed. Your devices encrypt each notification for this browser; neither the server nor your
        browser's push service can read it.
      </p>
      {!supported ? (
        <p className="text-[14px] text-muted">This browser doesn't support web notifications.</p>
      ) : serverKey === null ? (
        <p className="text-[14px] text-muted">This server doesn't offer notifications.</p>
      ) : on === null || serverKey === undefined ? (
        <Spinner />
      ) : on ? (
        <div className="flex items-center gap-3">
          <CheckCircle2 className="size-[18px] text-ok" />
          <span className="flex-1 text-[14.5px]">On for this browser.</span>
          <Button disabled={busy} onClick={() => void run(false)}>
            Turn off
          </Button>
        </div>
      ) : (
        <Button variant="primary" disabled={busy} onClick={() => void run(true)}>
          {busy ? <Spinner /> : <Bell className="size-4" />} {busy ? "Turning on…" : "Turn on notifications"}
        </Button>
      )}
    </Card>
  );
}

function HistoryCard({ admin }: { admin: boolean }) {
  const [days, setDays] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    core.getSettings().then(
      (s) => setDays(s.retentionDays),
      () => setDays(null),
    );
  }, []);
  const options = days !== null && !RETENTION.some((o) => o.days === days) ? [...RETENTION, { days, label: `${days} days` }] : RETENTION;
  return (
    <Card title="History" icon={History}>
      <p className="mb-3 text-[14px] leading-relaxed text-muted">Chats with no activity for this long are deleted from the server, for every browser.</p>
      <Field label="Keep chat history">
        <select
          className={inputClass}
          disabled={!admin || days === null || busy}
          value={days ?? 0}
          onChange={(e) => {
            const d = Number(e.target.value);
            setBusy(true);
            core
              .setRetention(d)
              .then(
                () => {
                  setDays(d);
                  toast(d ? `Chats idle for ${d} days will be deleted.` : "History is kept forever.");
                },
                (err) => toast(String(err instanceof Error ? err.message : err), "error"),
              )
              .finally(() => setBusy(false));
          }}
        >
          {options.map((o) => (
            <option key={o.days} value={o.days}>
              {o.label}
            </option>
          ))}
        </select>
      </Field>
      {!admin && <p className="mt-2 text-[12.5px] text-muted">Only admin browsers can change this.</p>}
    </Card>
  );
}

/** Recovery keys are 56 characters in 14 groups; dashes, spaces and case don't matter (the core normalises them). */
const KIT_CHARS = 56;
function kitLength(kit: string): number {
  return kit.replace(/[\s-]/g, "").length;
}

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function RecoveryKeyInput({ value, onChange, disabled, autoFocus }: { value: string; onChange: (v: string) => void; disabled?: boolean; autoFocus?: boolean }) {
  const n = kitLength(value);
  return (
    <Field label="Recovery key" hint={n > 0 && n !== KIT_CHARS ? `${n} of ${KIT_CHARS} characters` : "The 14 groups of 4 from your recovery kit. Dashes and spaces are optional."}>
      <textarea
        className={`${inputClass} h-20 resize-none py-2 font-mono text-[14px] tracking-[0.04em]`}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder="XXXX-XXXX-…"
        disabled={disabled}
        autoFocus={autoFocus}
        spellCheck={false}
        autoComplete="off"
      />
    </Field>
  );
}

/** What the recovery key is for, how many ways back in there are, and (accounts from
 * before the backup was sealed to the key) the one-time step that finishes its setup. */
function RecoveryCard({
  admin,
  browsers,
  upgradeNeeded,
  busy,
  setBusy,
  onLink,
}: {
  admin: boolean;
  browsers: number;
  upgradeNeeded: boolean;
  busy: boolean;
  setBusy: (b: boolean) => void;
  onLink: () => void;
}) {
  const [entering, setEntering] = useState(false);
  const [kit, setKit] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  return (
    <Card title="Recovery key" icon={KeyRound}>
      <p className="text-[14px] leading-relaxed text-fg-soft">
        Your recovery key is the code of 14 groups of 4 characters in the recovery kit you saved when you created this account. It gets you back in if you lose every browser linked
        here: open Volery on a new browser and choose <span className="font-medium text-fg">Use a recovery key</span>.
      </p>
      <p className="mt-2 text-[13.5px] leading-relaxed text-muted">
        Volery doesn't store it and can't reset it. Keep it offline, such as in a password manager or printed. Without the key and without a linked browser, your history can't be
        recovered.
      </p>
      <div className="mt-3 flex items-center gap-2.5 rounded-lg bg-surface-2 px-3 py-2.5 text-[13.5px]">
        {browsers > 1 ? <CheckCircle2 className="size-4 shrink-0 text-ok" /> : <KeyRound className="size-4 shrink-0 text-warn" />}
        <span className="flex-1">
          {browsers > 1
            ? `You also have ${browsers - 1} other linked browser${browsers > 2 ? "s" : ""}, another way back in.`
            : "This is your only linked browser. Linking a second one gives you another way back in."}
        </span>
        {admin && browsers <= 1 && (
          <Button size="sm" onClick={onLink}>
            <Link2 className="size-4" /> Link a browser
          </Button>
        )}
      </div>

      {admin && upgradeNeeded && (
        <div className="mt-4 rounded-lg border border-warn/40 bg-warn-soft px-3 py-3">
          <div className="text-[14px] font-medium">One step left: confirm your recovery key</div>
          <p className="mt-1 text-[13.5px] leading-relaxed text-fg-soft">
            This account was created with an older version of Volery, where every linked browser can open the backup of your account keys, not just the recovery key. Enter the key
            once to lock the backup to it, so a browser you remove can't use the backup to get back in. Nothing else changes, and the key isn't stored or sent.
          </p>
          {!entering ? (
            <Button className="mt-3" onClick={() => setEntering(true)}>
              Enter recovery key
            </Button>
          ) : (
            <form
              className="mt-3 flex flex-col gap-3"
              onSubmit={(e) => {
                e.preventDefault();
                setError(null);
                setWorking(true);
                setBusy(true);
                core
                  .upgradeRecovery(kit.trim())
                  .then(
                    () => {
                      setKit("");
                      setEntering(false);
                      toast("Recovery key confirmed. Removed browsers are now locked out for good.");
                    },
                    (err) => setError(errText(err)),
                  )
                  .finally(() => {
                    setWorking(false);
                    setBusy(false);
                  });
              }}
            >
              <RecoveryKeyInput value={kit} onChange={setKit} disabled={working} autoFocus />
              {error && <p className="text-[14px] text-danger">{error}</p>}
              <div className="flex justify-end gap-2">
                <Button type="button" disabled={working} onClick={() => (setEntering(false), setKit(""), setError(null))}>
                  Cancel
                </Button>
                <Button variant="primary" type="submit" disabled={busy || kitLength(kit) !== KIT_CHARS}>
                  {working ? (
                    <>
                      <Spinner /> Confirming…
                    </>
                  ) : (
                    "Confirm recovery key"
                  )}
                </Button>
              </div>
            </form>
          )}
        </div>
      )}
    </Card>
  );
}

const ROLE_HELP = {
  admin: "Can add and remove devices and browsers, change who is an admin, change settings and delete history.",
  member: "Can chat, approve agent requests and work in workspaces, but can't change devices, browsers or settings.",
};

/** Admin or member, shown as two choices with the current one selected. */
function RoleSwitch({ name, admin, disabled, onPick }: { name: string; admin: boolean; disabled: boolean; onPick: (admin: boolean) => void }) {
  return (
    <div role="radiogroup" aria-label={`Role of ${name}`} className="inline-flex shrink-0 rounded-lg border border-border bg-surface-2 p-0.5">
      {([true, false] as const).map((a) => {
        const on = a === admin;
        return (
          <button
            key={String(a)}
            type="button"
            role="radio"
            aria-checked={on}
            disabled={disabled}
            onClick={() => !on && onPick(a)}
            title={on ? `${name} is ${a ? "an admin" : "a member"}` : `Make ${name} ${a ? "an admin" : "a member"}`}
            className={clsx(
              "h-7 rounded-md px-2.5 text-[13px] transition-colors disabled:opacity-60",
              on ? "bg-surface font-medium text-fg shadow-card" : "text-muted hover:text-fg",
              on && "cursor-default",
            )}
          >
            {a ? "Admin" : "Member"}
          </button>
        );
      })}
    </div>
  );
}

function RemoveBrowser({
  target,
  upgradeNeeded,
  onClose,
  setBusy,
}: {
  target: { id: string; name: string };
  upgradeNeeded: boolean;
  onClose: () => void;
  setBusy: (b: boolean) => void;
}) {
  const [kit, setKit] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [working, setWorking] = useState<null | "upgrading" | "removing">(null);

  const remove = async (withKit: boolean) => {
    setError(null);
    setBusy(true);
    try {
      if (withKit) {
        setWorking("upgrading");
        await core.upgradeRecovery(kit.trim());
      }
      setWorking("removing");
      await core.rosterEdit("revoke", target.id);
      toast(`${target.name} removed. Account keys replaced.`);
      onClose();
    } catch (e) {
      setError(errText(e));
      setWorking(null);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={`Remove ${target.name}?`} onClose={() => !working && onClose()}>
      <p className="text-[14.5px] leading-relaxed text-fg-soft">
        That browser loses access straight away. The account keys are replaced too, so it can't read anything new even if it kept a copy of the old ones. Your other browsers get
        the new keys automatically.
      </p>
      {upgradeNeeded && (
        <div className="mt-4 flex flex-col gap-3">
          <p className="rounded-lg border border-warn/40 bg-warn-soft px-3 py-2 text-[13.5px] leading-relaxed text-fg-soft">
            {target.name} can only be fully locked out after you enter your recovery key. Without it, that browser could still open the backup of your account keys.
          </p>
          <RecoveryKeyInput value={kit} onChange={setKit} disabled={!!working} autoFocus />
        </div>
      )}
      {error && <p className="mt-3 text-[14px] text-danger">{error}</p>}
      <div className="mt-6 flex flex-wrap justify-end gap-2">
        <Button onClick={onClose} disabled={!!working}>
          Cancel
        </Button>
        {upgradeNeeded ? (
          <>
            <Button variant="ghost" disabled={!!working} onClick={() => void remove(false)}>
              Remove anyway
            </Button>
            <Button variant="danger" disabled={!!working || kitLength(kit) !== KIT_CHARS} onClick={() => void remove(true)}>
              {working ? (
                <>
                  <Spinner /> {working === "upgrading" ? "Confirming key…" : "Removing…"}
                </>
              ) : (
                "Enter key and remove"
              )}
            </Button>
          </>
        ) : (
          <Button variant="danger" disabled={!!working} onClick={() => void remove(false)}>
            {working ? (
              <>
                <Spinner /> Removing…
              </>
            ) : (
              "Remove browser"
            )}
          </Button>
        )}
      </div>
    </Modal>
  );
}

function Card({ title, icon: Icon, children, action }: { title: string; icon: typeof KeyRound; children: React.ReactNode; action?: React.ReactNode }) {
  return (
    <section className="rounded-xl border border-border bg-surface p-5 shadow-card">
      <div className="flex items-center gap-2">
        <Icon className="size-[18px] text-muted" />
        <h2 className="flex-1 text-[16px] font-semibold">{title}</h2>
        {action}
      </div>
      <div className="mt-3">{children}</div>
    </section>
  );
}

function LinkBrowser({ onClose }: { onClose: () => void }) {
  const [code, setCode] = useState("");
  // Links don't carry the new browser's name (it shows a suggestion to type here).
  const [name, setName] = useState(() => `Browser linked ${new Date().toLocaleDateString(undefined, { day: "numeric", month: "short" })}`);
  const [admin, setAdmin] = useState(true);
  const [busy, setBusy] = useState(false);
  // Step two: the safety code of the browser that asked with this code, to compare before linking.
  const [checked, setChecked] = useState<string | null>(null);
  const fail = (err: unknown) => {
    toast(err instanceof Error ? err.message : String(err), "error");
    setBusy(false);
  };
  return (
    <Modal title="Link a browser" onClose={onClose}>
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          if (checked === null) {
            core.linkInspect(code.trim()).then((r) => {
              setChecked(r.safetyCode);
              setBusy(false);
            }, fail);
            return;
          }
          core.linkApprove(code.trim(), name.trim() || "Browser", admin).then(() => {
            toast("Browser linked.");
            onClose();
          }, fail);
        }}
      >
        {checked === null ? (
          <>
            <p className="text-[14.5px] leading-relaxed text-fg-soft">On the new browser, open Volery and choose “Link this browser”. Paste the code it shows here.</p>
            <Field label="Link code">
              <input className={`${inputClass} font-mono text-[13px]`} value={code} onChange={(e) => setCode(e.target.value)} autoFocus spellCheck={false} />
            </Field>
          </>
        ) : (
          <>
            <div className="rounded-lg border border-border bg-surface-2 px-4 py-3">
              <div className="text-[13px] text-muted">Safety code of the browser asking to join</div>
              <code className="mt-1 block text-[18px] font-semibold tracking-[0.06em] text-fg">{checked}</code>
              <p className="mt-2 text-[13.5px] leading-relaxed text-fg-soft">
                Check that the new browser shows the same code. If it doesn't, cancel: someone else may be trying to join.
              </p>
            </div>
            <Field label="Name it" hint="The new browser suggests one, such as “Firefox on Mac”.">
              <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} onFocus={(e) => e.target.select()} autoFocus />
            </Field>
            <label className="flex items-start gap-3 rounded-lg border border-border p-3">
              <input type="checkbox" checked={admin} onChange={(e) => setAdmin(e.target.checked)} className="mt-1 accent-[var(--accent)]" />
              <span className="text-[14px] leading-relaxed">
                <span className="font-medium">Admin</span>
                <span className="block text-[13px] text-muted">
                  Can add and remove devices and browsers, change settings and delete history. Untick for a teammate who should only chat, approve agent requests and work in
                  workspaces.
                </span>
              </span>
            </label>
            <p className="text-[13px] leading-relaxed text-muted">
              The new browser gets a copy of your account keys, encrypted so only it can open them: it can read your history.
            </p>
          </>
        )}
        <div className="flex justify-end gap-2">
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          {checked === null ? (
            <Button variant="primary" type="submit" disabled={busy || code.trim().length < 40}>
              {busy ? <Spinner /> : "Continue"}
            </Button>
          ) : (
            <Button variant="primary" type="submit" disabled={busy}>
              {busy ? <Spinner /> : "Codes match, link browser"}
            </Button>
          )}
        </div>
      </form>
    </Modal>
  );
}

export function Settings() {
  const me = useStore((s) => s.me);
  const clients = useStore((s) => (s.roster?.endpoints ?? []).filter((e) => e.role === "client" && !e.revoked));
  const version = useStore((s) => s.roster?.version);
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const keysCurrent = useStore((s) => s.roster?.keysCurrent ?? true);
  const upgradeNeeded = useStore((s) => s.roster?.recoveryUpgradeNeeded ?? false);
  // A roster change is in flight: the worker runs them one at a time.
  const [rosterBusy, setRosterBusy] = useState(false);
  const [test, setTest] = useState<{ value: SelfTestResult; ms: number } | null>(null);
  const [linking, setLinking] = useState(false);
  const [forget, setForget] = useState(false);
  const [removing, setRemoving] = useState<{ id: string; name: string } | null>(null);
  const [roleChange, setRoleChange] = useState<{ id: string; name: string; admin: boolean } | null>(null);

  const run = () => {
    setTest(null);
    core.selfTest().then(setTest, (e) => toast(String(e), "error"));
  };
  useEffect(() => {
    run();
  }, []);

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-5 px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
      <PageHeader title="Settings" />

      <Card
        title="Browsers"
        icon={Monitor}
        action={
          admin && (
            <Button size="sm" onClick={() => setLinking(true)}>
              <Link2 className="size-4" /> Link a browser
            </Button>
          )
        }
      >
        {!keysCurrent && (
          <p className="mb-3 rounded-lg border border-warn/40 bg-warn-soft px-3 py-2 text-[13.5px] leading-relaxed text-fg-soft">
            Another browser replaced the account keys after removing a browser, and this one is waiting for them. Open Volery on that browser (or any other up-to-date browser of
            yours) and this one gets the new keys within a minute. If none of your other browsers is available, sign out here and recover with your recovery key.
          </p>
        )}
        <dl className="mb-2 grid gap-1 text-[13px] leading-relaxed text-muted sm:grid-cols-[5.5rem_1fr]">
          <dt className="font-medium text-fg-soft">Admin</dt>
          <dd>{ROLE_HELP.admin}</dd>
          <dt className="font-medium text-fg-soft">Member</dt>
          <dd>{ROLE_HELP.member}</dd>
        </dl>
        <div className="divide-y divide-border">
          {clients.map((c) => (
            <div key={c.id} className="flex items-center gap-3 py-2.5">
              <div className="min-w-0 flex-1">
                <div className="text-[14.5px]">
                  {c.name} {c.isMe && <span className="text-[12.5px] text-accent">· this browser</span>}
                </div>
                <div className="text-[12.5px] text-muted" title="A short fingerprint of this browser's keys. It should match the code under Encryption on that browser.">
                  Safety code <code>{c.safetyCode}</code>
                </div>
              </div>
              {!c.isMe && admin ? (
                <RoleSwitch name={c.name} admin={c.admin} disabled={rosterBusy} onPick={(a) => setRoleChange({ id: c.id, name: c.name, admin: a })} />
              ) : (
                <Badge tone={c.admin ? "accent" : "neutral"}>{c.admin ? "Admin" : "Member"}</Badge>
              )}
              {!c.isMe && admin && (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={rosterBusy}
                  onClick={() => setRemoving({ id: c.id, name: c.name })}
                  title="Remove this browser and replace the account keys"
                  aria-label={`Remove ${c.name}`}
                >
                  <Trash2 className="size-4" />
                </Button>
              )}
            </div>
          ))}
        </div>
      </Card>

      <RecoveryCard admin={admin} browsers={clients.length} upgradeNeeded={upgradeNeeded} busy={rosterBusy} setBusy={setRosterBusy} onLink={() => setLinking(true)} />

      <NotificationsCard />

      <HistoryCard admin={admin} />

      <Card
        title="Encryption"
        icon={ShieldCheck}
        action={
          <Button size="sm" onClick={run}>
            <RefreshCw className="size-4" /> Run self-test
          </Button>
        }
      >
        {!test ? (
          <p className="flex items-center gap-2 text-[14px] text-muted">
            <LoaderCircle className="size-4 animate-spin" /> Running…
          </p>
        ) : (
          <>
            <ul className="flex flex-col gap-2">
              {test.value.checks.map(([name, ok]) => (
                <li key={name} className="flex items-center gap-2.5 text-[14.5px]">
                  {ok ? <CheckCircle2 className="size-[18px] text-ok" /> : <XCircle className="size-[18px] text-danger" />}
                  {name}
                </li>
              ))}
            </ul>
            <div className="mt-3 divide-y divide-border border-t border-border">
              <Row label="Key exchange" value={test.value.kem} />
              <Row label="Signatures" value={test.value.signature} />
              <Row label="Encryption" value={test.value.aead} />
              <Row label="This browser's safety code" value={<code>{me?.safetyCode}</code>} />
              <Row label="Account ID" value={<code className="text-[12.5px]">{me?.accountId}</code>} />
              <Row label="Device list version" value={version ?? "—"} />
            </div>
            <p className="mt-3 text-[13px] leading-relaxed text-muted">
              Everything runs in this browser, using the same Rust code as your devices. The server stores only encrypted data and signed public keys.
            </p>
          </>
        )}
      </Card>

      <Card title="Sign out of this browser" icon={LogOut}>
        <p className="text-[14px] leading-relaxed text-muted">
          Deletes this browser's keys, so it can no longer open your account. It stays listed under Browsers until you remove it there from another browser.
        </p>
        <p className="mt-2 text-[13.5px] leading-relaxed text-muted">
          On a shared, lost or sold computer, remove it from another browser as well: that also replaces the account keys, so a copy of the old ones made before signing out is
          useless.
        </p>
        <Button variant="danger" className="mt-3" onClick={() => setForget(true)}>
          Sign out and delete keys
        </Button>
      </Card>

      <p className="pb-2 text-center text-[13px] text-muted">
        Volery is open source.{" "}
        <a href={REPO_URL} target="_blank" rel="noreferrer" className="text-accent hover:underline">
          Source code
        </a>
        {" · "}
        <a href={ISSUES_URL} target="_blank" rel="noreferrer" className="text-accent hover:underline">
          Report a problem
        </a>
      </p>

      {linking && <LinkBrowser onClose={() => setLinking(false)} />}
      {removing && <RemoveBrowser target={removing} upgradeNeeded={upgradeNeeded} onClose={() => setRemoving(null)} setBusy={setRosterBusy} />}
      {roleChange && (
        <Modal title={`Make ${roleChange.name} ${roleChange.admin ? "an admin" : "a member"}?`} onClose={() => !rosterBusy && setRoleChange(null)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">
            {roleChange.admin ? "As an admin it " : "As a member it "}
            {(roleChange.admin ? ROLE_HELP.admin : ROLE_HELP.member).replace(/^Can/, "can")}
          </p>
          <div className="mt-6 flex justify-end gap-2">
            <Button disabled={rosterBusy} onClick={() => setRoleChange(null)}>
              Cancel
            </Button>
            <Button
              variant="primary"
              disabled={rosterBusy}
              onClick={() => {
                const rc = roleChange;
                setRosterBusy(true);
                void core
                  .rosterEdit("admin", rc.id, rc.admin ? "on" : "off")
                  .then(
                    () => {
                      toast(rc.admin ? `${rc.name} is now an admin.` : `${rc.name} is now a member.`);
                      setRoleChange(null);
                    },
                    (e) => toast(errText(e), "error"),
                  )
                  .finally(() => setRosterBusy(false));
              }}
            >
              {rosterBusy ? <Spinner /> : roleChange.admin ? "Make admin" : "Make member"}
            </Button>
          </div>
        </Modal>
      )}
      {forget && (
        <Modal title="Sign out of this browser?" onClose={() => setForget(false)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">
            {clients.length > 1
              ? "You can get back in later by linking this browser again from another one, or with your recovery key."
              : "This is your only linked browser. Without your recovery key you won't be able to get back into your account."}
          </p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setForget(false)}>Cancel</Button>
            <Button variant="danger" onClick={() => void core.forgetBrowser().then(() => location.reload())}>
              Sign out and delete keys
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

import { Bell, CheckCircle2, History, KeyRound, Link2, LoaderCircle, LogOut, Monitor, RefreshCw, ShieldCheck, Trash2, XCircle } from "lucide-react";
import { useEffect, useState } from "react";
import { Button, Field, Modal, PageHeader, Spinner, inputClass } from "../components/ui";
import { type SelfTestResult, core } from "../core";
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

function b64ToBytes(s: string): Uint8Array {
  const b = atob(
    s
      .replace(/-/g, "+")
      .replace(/_/g, "/")
      .padEnd(Math.ceil(s.length / 4) * 4, "="),
  );
  return Uint8Array.from(b, (c) => c.charCodeAt(0));
}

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

  const enable = async () => {
    setBusy(true);
    try {
      if ((await Notification.requestPermission()) !== "granted") throw new Error("Notifications are blocked for this site in your browser settings.");
      const reg = await navigator.serviceWorker.register("/sw.js");
      await navigator.serviceWorker.ready;
      const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: b64ToBytes(serverKey!) as BufferSource });
      const j = sub.toJSON();
      await core.pushSubscribed({ endpoint: sub.endpoint, p256dh: j.keys!.p256dh, auth: j.keys!.auth });
      setOn(true);
      toast("Notifications on. Your devices encrypt them for this browser only.");
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  const disable = async () => {
    setBusy(true);
    try {
      const reg = await navigator.serviceWorker.getRegistration("/sw.js");
      await (await reg?.pushManager.getSubscription())?.unsubscribe();
      await core.pushSubscribed(null);
      setOn(false);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card title="Notifications" icon={Bell}>
      <p className="mb-3 text-[14px] leading-relaxed text-muted">
        Get notified when an agent needs your approval or finishes, even with Volery closed. Your devices encrypt each notification for this browser; the server and the push
        service can't read it.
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
          <Button disabled={busy} onClick={() => void disable()}>
            Turn off
          </Button>
        </div>
      ) : (
        <Button variant="primary" disabled={busy} onClick={() => void enable()}>
          <Bell className="size-4" /> Turn on notifications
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
      <p className="mb-3 text-[14px] leading-relaxed text-muted">
        Chats with no activity for this long are deleted from the server, for every browser. Running chats are never cut short while active.
      </p>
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
  return (
    <Modal title="Link a browser" onClose={onClose}>
      <p className="text-[14.5px] leading-relaxed text-fg-soft">On the new browser, open Volery and choose “Link this browser”. Paste the code it shows here.</p>
      <form
        className="mt-4 flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          core.linkApprove(code.trim(), name.trim() || "Browser", admin).then(
            () => {
              toast("Browser linked.");
              onClose();
            },
            (err) => {
              toast(err instanceof Error ? err.message : String(err), "error");
              setBusy(false);
            },
          );
        }}
      >
        <Field label="Link code">
          <input className={`${inputClass} font-mono text-[13px]`} value={code} onChange={(e) => setCode(e.target.value)} autoFocus spellCheck={false} />
        </Field>
        <Field label="Name it" hint="The new browser suggests one, such as “Firefox on Mac”.">
          <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} onFocus={(e) => e.target.select()} />
        </Field>
        <label className="flex items-start gap-3 rounded-lg border border-border p-3">
          <input type="checkbox" checked={admin} onChange={(e) => setAdmin(e.target.checked)} className="mt-1 accent-[var(--accent)]" />
          <span className="text-[14px] leading-relaxed">
            <span className="font-medium">Admin</span>
            <span className="block text-[13px] text-muted">
              Can add and remove devices and browsers, change policies and delete history. Untick for a teammate who should only chat, approve and work in workspaces.
            </span>
          </span>
        </label>
        <p className="text-[13px] leading-relaxed text-muted">The new browser gets a copy of your account keys, encrypted so only it can open them: it can read your history.</p>
        <div className="flex justify-end gap-2">
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" disabled={busy || code.trim().length < 40}>
            {busy ? <Spinner /> : "Link"}
          </Button>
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
  const [test, setTest] = useState<{ value: SelfTestResult; ms: number } | null>(null);
  const [linking, setLinking] = useState(false);
  const [forget, setForget] = useState(false);
  const [removing, setRemoving] = useState<{ id: string; name: string } | null>(null);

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
          <p className="mb-3 rounded-lg border border-warn/40 bg-warn-soft px-3 py-2 text-[13.5px] text-fg-soft">
            Another browser replaced the account keys after removing a browser. This browser will receive the new keys the next time that browser is online.
          </p>
        )}
        <div className="divide-y divide-border">
          {clients.map((c) => (
            <div key={c.id} className="flex items-center gap-3 py-2.5">
              <div className="min-w-0 flex-1">
                <div className="text-[14.5px]">
                  {c.name} {c.isMe && <span className="text-[12.5px] text-accent">· this browser</span>}
                </div>
                <div className="text-[12.5px] text-muted">
                  Safety code <code>{c.safetyCode}</code>
                  {c.admin ? " · admin" : " · member"}
                </div>
              </div>
              {!c.isMe && admin && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() =>
                    void core.rosterEdit("admin", c.id, c.admin ? "off" : "on").then(
                      () => toast(c.admin ? `${c.name} is now a member.` : `${c.name} is now an admin.`),
                      (e) => toast(String(e), "error"),
                    )
                  }
                >
                  {c.admin ? "Make member" : "Make admin"}
                </Button>
              )}
              {!c.isMe && admin && (
                <Button size="sm" variant="ghost" onClick={() => setRemoving({ id: c.id, name: c.name })} title="Remove this browser and replace the account keys">
                  <Trash2 className="size-4" />
                </Button>
              )}
            </div>
          ))}
        </div>
      </Card>

      <NotificationsCard />

      <HistoryCard admin={admin} />

      <Card
        title="Encryption"
        icon={ShieldCheck}
        action={
          <Button size="sm" onClick={run}>
            <RefreshCw className="size-4" /> Self-test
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
              <Row label="Account" value={<code className="text-[12.5px]">{me?.accountId}</code>} />
              <Row label="Device list version" value={version ?? "—"} />
            </div>
            <p className="mt-3 text-[13px] leading-relaxed text-muted">
              Everything runs in this browser, using the same Rust code as your devices. The server stores only ciphertext and signed public keys.
            </p>
          </>
        )}
      </Card>

      <Card title="Recovery" icon={KeyRound}>
        <p className="text-[14px] leading-relaxed text-muted">
          Your recovery key was shown once when you created the account. If you lose it and every linked browser, your history can't be recovered.
          {clients.length > 1 ? " You have more than one browser linked, which is a second way back in." : " Link a second browser now so you always have a way back in."}
        </p>
        {admin ? (
          clients.length <= 1 && (
            <Button className="mt-3" onClick={() => setLinking(true)}>
              <Link2 className="size-4" /> Link a browser
            </Button>
          )
        ) : (
          <p className="mt-2 text-[13px] text-muted">An admin browser can link another browser for you.</p>
        )}
      </Card>

      <Card title="Sign out of this browser" icon={LogOut}>
        <p className="text-[14px] leading-relaxed text-muted">Deletes this browser's keys. Remove it from another browser too, so it can't reconnect.</p>
        <Button variant="danger" className="mt-3" onClick={() => setForget(true)}>
          Sign out and delete keys
        </Button>
      </Card>

      {linking && <LinkBrowser onClose={() => setLinking(false)} />}
      {removing && (
        <Modal title={`Remove ${removing.name}?`} onClose={() => setRemoving(null)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">
            That browser loses access straight away. The account keys are replaced too, so it can't read anything new even if it kept a copy of the old ones. Your other browsers
            get the new keys automatically.
          </p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setRemoving(null)}>Cancel</Button>
            <Button
              variant="danger"
              onClick={() => {
                const r = removing;
                setRemoving(null);
                void core.rosterEdit("revoke", r.id).then(
                  () => toast(`${r.name} removed. Account keys replaced.`),
                  (e) => toast(String(e), "error"),
                );
              }}
            >
              Remove browser
            </Button>
          </div>
        </Modal>
      )}
      {forget && (
        <Modal title="Delete this browser's keys?" onClose={() => setForget(false)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">Make sure another browser is linked or you have your recovery key. Otherwise you lose access.</p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setForget(false)}>Cancel</Button>
            <Button variant="danger" onClick={() => void core.forgetBrowser().then(() => location.reload())}>
              Delete keys
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

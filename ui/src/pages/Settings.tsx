import { RefreshCw, Bell, Check, CheckCircle2, Copy, Download, History, Info, KeyRound, Link2, LogOut, Monitor, Palette, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import clsx from "clsx";
import { Badge, Button, Field, Modal, PageHeader, Spinner, inputClass } from "../components/ui";
import { isIOS, isTouch, shareTextFile } from "../lib/ios";
import { appVersion, isApp, isDesktop, newerThan, saveRecoveryKit, serverOrigin, thisClient } from "../lib/desktop";
import { NOTIFICATION_KINDS, desktopNotificationsOn, notificationKindOn, setDesktopNotifications, setNotificationKind } from "../lib/desktopNotifications";
import { core } from "../core";
import { installUpdate, useDesktopUpdate } from "../lib/desktopUpdate";
import { checkForUpdates, checkIfStale, useAppUpdate } from "../lib/appUpdate";
import { versionStatus } from "../components/uiLogic";
import { disablePush, enablePush } from "../lib/notifications";
import { NumberInput } from "../components/NumberInput";
import { ISSUES_URL, RELEASES_URL, REPO_URL } from "../lib/project";
import { liveDevices, toast, useStore } from "../lib/store";
import { setTheme, useTheme } from "../lib/theme";

const RETENTION = [
  { days: 0, label: "Keep forever" },
  { days: 30, label: "30 days" },
  { days: 90, label: "90 days" },
  { days: 365, label: "1 year" },
];

/** Which kinds of notification to get. */
function NotificationChoices() {
  const [kinds, setKinds] = useState(() => Object.fromEntries(NOTIFICATION_KINDS.map((k) => [k.id, notificationKindOn(k.id)])));
  return (
    <details className="text-[14px]">
      <summary className="cursor-pointer text-muted hover:text-fg">Choose which</summary>
      <div className="mt-2 flex flex-col gap-2">
        {NOTIFICATION_KINDS.map((k) => (
          <label key={k.id} className="flex items-center gap-2">
            <input
              type="checkbox"
              className="accent-[var(--accent)]"
              checked={kinds[k.id]}
              onChange={(e) => {
                setNotificationKind(k.id, e.target.checked);
                setKinds({ ...kinds, [k.id]: e.target.checked });
              }}
            />
            {k.label}
          </label>
        ))}
      </div>
    </details>
  );
}

function DesktopNotificationsCard() {
  const [on, setOn] = useState(desktopNotificationsOn);
  const run = (next: boolean) => {
    setDesktopNotifications(next);
    setOn(next);
  };
  return (
    <Card title="Notifications" icon={Bell}>
      <p className="mb-3 text-[14px] leading-relaxed text-muted">Get notified while Volery is open in the background.</p>
      {on ? (
        <div className="flex flex-col gap-3">
          <div className="flex items-center gap-3">
            <CheckCircle2 className="size-[18px] text-ok" />
            <span className="flex-1 text-[14.5px]">On for this app.</span>
            <Button onClick={() => run(false)}>Turn off</Button>
          </div>
          <NotificationChoices />
        </div>
      ) : (
        <Button variant="primary" onClick={() => run(true)}>
          Turn on notifications
        </Button>
      )}
    </Card>
  );
}

function AppearanceCard() {
  const [theme, , followsSystem] = useTheme();
  const value = followsSystem ? "system" : theme;
  const choices = [
    { id: "system", label: "System" },
    { id: "light", label: "Light" },
    { id: "dark", label: "Dark" },
  ] as const;
  return (
    <Card title="Appearance" icon={Palette}>
      <div className="inline-flex rounded-lg border border-border bg-surface-2 p-0.5 phone:flex" role="radiogroup" aria-label="Theme">
        {choices.map((c) => (
          <button
            key={c.id}
            type="button"
            role="radio"
            aria-checked={value === c.id}
            onClick={() => setTheme(c.id === "system" ? null : c.id)}
            className={clsx(
              "h-8 rounded-md px-3.5 text-[13.5px] font-medium transition-colors phone:h-10 phone:flex-1 phone:text-[14.5px]",
              value === c.id ? "bg-surface text-fg shadow-card" : "text-muted hover:text-fg",
            )}
          >
            {c.label}
          </button>
        ))}
      </div>
    </Card>
  );
}

/** Which version this is, whether it's the newest, and (desktop) installing the newer one. */
function useVersionStatus() {
  const online = useStore((s) => s.connection === "online");
  const [server, setServer] = useState<string | null>(null);
  useEffect(() => {
    // A browser runs the server's own interface: only the apps can be behind it.
    if (online && isApp) void core.serverVersion().then(setServer);
  }, [online]);
  useEffect(() => {
    if (isApp) checkIfStale();
  }, []);
  const check = useAppUpdate();
  const desktop = useDesktopUpdate();
  return versionStatus(appVersion, [check.latest, desktop.version, server], check.checking, check.failed);
}

function VersionCard({ status }: { status: ReturnType<typeof versionStatus> }) {
  const check = useAppUpdate();
  const desktop = useDesktopUpdate();
  const newer = status.kind === "newer" ? status.version : null;
  // The app's updater has the new version ready to install.
  const installable = !!newer && desktop.enabled && !!desktop.version && !newerThan(newer, desktop.version);
  return (
    <Card
      title="Version"
      icon={Info}
      action={
        isApp && (
          <Button size="sm" variant="ghost" disabled={check.checking || desktop.installing} onClick={() => void checkForUpdates()}>
            <RefreshCw className={clsx("size-4", check.checking && "animate-spin")} /> Check for updates
          </Button>
        )
      }
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[14.5px]">
        <span>Volery {appVersion}</span>
        {isApp && (
          <span className={clsx("flex items-center gap-1.5 text-[13.5px]", newer ? "font-medium text-accent" : "text-muted")}>
            {status.kind === "checking" ? (
              <>
                <Spinner /> Checking for updates…
              </>
            ) : status.kind === "latest" ? (
              <>
                <CheckCircle2 className="size-4 text-ok" /> Latest version
              </>
            ) : status.kind === "unknown" ? (
              "Couldn't check for updates"
            ) : (
              <>
                <Download className="size-4" /> Version {newer} is available
              </>
            )}
          </span>
        )}
      </div>
      {!isApp && <p className="mt-1 text-[13.5px] text-muted">This browser updates with your Volery server.</p>}
      {newer &&
        (installable ? (
          <Button variant="primary" className="mt-3" disabled={desktop.installing} onClick={installUpdate}>
            {desktop.installing ? (
              <>
                <Spinner /> Updating…
              </>
            ) : (
              `Update to ${newer} and restart`
            )}
          </Button>
        ) : isDesktop && desktop.enabled ? (
          <p className="mt-2 text-[13.5px] text-muted">Its download isn't ready yet. Check again in a few minutes.</p>
        ) : isIOS ? (
          <p className="mt-2 text-[13.5px] text-muted">Install it the same way you installed this app.</p>
        ) : isDesktop ? (
          <p className="mt-2 text-[13.5px] leading-relaxed text-muted">
            This copy can't update itself: it was built from source or installed from a package (on Linux, only the AppImage updates itself). To switch, run{" "}
            <code className="text-fg-soft">scripts/install-desktop.sh --release</code> from the Volery folder, or{" "}
            <a href={RELEASES_URL} target="_blank" rel="noreferrer" className="text-accent hover:underline">
              download {newer}
            </a>
            .
          </p>
        ) : (
          <a
            href={RELEASES_URL}
            target="_blank"
            rel="noreferrer"
            className="mt-3 inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-3.5 text-[14px] font-medium text-accent-fg hover:brightness-110 phone:h-11"
          >
            <Download className="size-4" /> Download {newer}
          </a>
        ))}
    </Card>
  );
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

  const run = async (on: boolean) => {
    setBusy(true);
    try {
      if (on) await enablePush(serverKey!);
      else await disablePush();
      setOn(on);
      if (on) toast("Notifications on.");
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card title="Notifications" icon={Bell}>
      <p className="mb-3 text-[14px] leading-relaxed text-muted">Get notified when an agent finishes or needs your approval.</p>
      {!supported ? (
        <p className="text-[14px] text-muted">This browser doesn't support web notifications.</p>
      ) : serverKey === null ? (
        <p className="text-[14px] text-muted">This server doesn't offer notifications.</p>
      ) : on === null || serverKey === undefined ? (
        <Spinner />
      ) : on ? (
        <div className="flex flex-col gap-3">
          <div className="flex items-center gap-3">
            <CheckCircle2 className="size-[18px] text-ok" />
            <span className="flex-1 text-[14.5px]">On for this browser.</span>
            <Button disabled={busy} onClick={() => void run(false)}>
              Turn off
            </Button>
          </div>
          <NotificationChoices />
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
      <p className="mb-3 text-[14px] leading-relaxed text-muted">Chats idle for longer than this are permanently deleted.</p>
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

/** One limit on chats at once for every device (each device can still be set on its own page). */
function ChatLimitCard({ admin }: { admin: boolean }) {
  const devices = useStore((s) => liveDevices(s).map((d) => ({ id: d.id, name: d.name, policy: s.info[d.id]?.policy })));
  const known = devices.filter((d) => d.policy);
  const limits = [...new Set(known.map((d) => d.policy!.max_sessions))];
  const [value, setValue] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const shown = value ?? (limits.length === 1 ? limits[0] : 4);
  const pending = known.filter((d) => d.policy!.max_sessions !== shown);
  const apply = async () => {
    setBusy(true);
    const failed: string[] = [];
    for (const d of pending) {
      try {
        await core.sendPolicy(d.id, { ...d.policy!, max_sessions: shown });
      } catch {
        failed.push(d.name);
      }
    }
    setBusy(false);
    if (failed.length) toast(`Couldn't reach ${failed.join(", ")}. Try again.`, "error");
    else toast(`Every device now runs up to ${shown} ${shown === 1 ? "chat" : "chats"} at once.`);
    setValue(null);
  };
  return (
    <Card title="Chats at once" icon={Info}>
      <p className="mb-3 text-[14px] leading-relaxed text-muted">
        How many chats may run at the same time on each device. A device's own page can still set a different number for it.
      </p>
      <Field label="On every device">
        <NumberInput min={1} max={1000} value={shown} onChange={setValue} disabled={!admin || known.length === 0 || busy} />
      </Field>
      {known.length > 0 && (
        <div className="mt-2 flex flex-wrap items-center gap-3 text-[12.5px] text-muted">
          {limits.length > 1 ? `Devices differ now (${limits.sort((a, b) => a - b).join(", ")}).` : pending.length ? "" : "All devices use this."}
          {admin && pending.length > 0 && (
            <Button size="sm" disabled={busy} onClick={() => void apply()}>
              {busy
                ? "Applying…"
                : pending.length === known.length
                  ? known.length === 1
                    ? "Apply"
                    : "Apply to all devices"
                  : `Apply to ${pending.length} ${pending.length === 1 ? "device" : "devices"}`}
            </Button>
          )}
        </div>
      )}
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
    <Field label="Recovery key" hint={n > 0 && n !== KIT_CHARS ? `${n} of ${KIT_CHARS} characters` : undefined}>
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
  const [checking, setChecking] = useState(false);
  const [replacing, setReplacing] = useState(false);
  return (
    <Card title="Recovery key" icon={KeyRound}>
      <p className="text-[14px] leading-relaxed text-fg-soft">
        If you lose your recovery key and every browser and app you've linked, you lose your account. If it might have leaked, replace it.
      </p>
      <div className="mt-3 flex items-center gap-2.5 rounded-lg bg-surface-2 px-3 py-2.5 text-[13.5px]">
        {browsers > 1 ? <CheckCircle2 className="size-4 shrink-0 text-ok" /> : <KeyRound className="size-4 shrink-0 text-warn" />}
        <span className="flex-1">
          {browsers > 1
            ? `You have ${browsers - 1} other linked browser${browsers > 2 ? "s or apps" : " or app"}.`
            : `You're only signed in on ${thisClient}. Link another in case you lose it.`}
        </span>
        {admin && browsers <= 1 && (
          <Button size="sm" onClick={onLink}>
            <Link2 className="size-4" /> Link
          </Button>
        )}
      </div>

      {!upgradeNeeded && (
        <div className="mt-3 flex flex-wrap gap-x-5 gap-y-1">
          <button type="button" className="text-[13.5px] text-muted underline-offset-2 hover:text-fg hover:underline" onClick={() => setChecking(true)}>
            Check that the key you saved works
          </button>
          {admin && (
            <button type="button" className="text-[13.5px] text-muted underline-offset-2 hover:text-fg hover:underline" onClick={() => setReplacing(true)}>
              Replace the recovery key
            </button>
          )}
        </div>
      )}
      {checking && <CheckRecoveryKey onClose={() => setChecking(false)} />}
      {replacing && <ReplaceRecoveryKey onClose={() => setReplacing(false)} />}

      {admin && upgradeNeeded && (
        <div className="mt-4 rounded-lg border border-warn/40 bg-warn-soft px-3 py-3">
          <div className="text-[14px] font-medium">One step left: confirm your recovery key</div>
          <p className="mt-1 text-[13.5px] leading-relaxed text-fg-soft">
            Your account is from an older version of Volery. Enter your recovery key once, or browsers you remove could get back in.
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
                      toast("Recovery key confirmed.");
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

/** Replaces the recovery key: the current one retires itself, and the account keys change so a copy
 * of the old backup opens nothing current. The new key is shown and must be saved before anything is sent. */
function ReplaceRecoveryKey({ onClose }: { onClose: () => void }) {
  const [old, setOld] = useState("");
  const [fresh, setFresh] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [copied, setCopied] = useState(false);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const accountId = useStore((s) => s.me?.accountId ?? "");
  const close = () => {
    if (fresh) void core.cancelNewRecoveryKey().catch(() => {});
    onClose();
  };
  const download = () => {
    const text = `Volery recovery kit\n\nAccount: ${accountId}\nServer: ${serverOrigin()}\n\nRecovery key:\n${fresh}\n\nAnyone with this key can read your Volery history. Keep it offline.\n`;
    if (isIOS) return void shareTextFile("volery-recovery-kit.txt", text).catch((e) => toast(`Couldn't share the file: ${String(e)}`, "error"));
    if (isDesktop) return void saveRecoveryKit(text).catch((e) => toast(`Couldn't save the file: ${String(e)}`, "error"));
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
    a.download = "volery-recovery-kit.txt";
    a.click();
  };
  if (!fresh) {
    return (
      <Modal title="Replace your recovery key" onClose={close}>
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            setError(null);
            setWorking(true);
            core
              .prepareNewRecoveryKey(old.trim())
              .then(
                (r) => setFresh(r.kit),
                (err) => setError(errText(err)),
              )
              .finally(() => setWorking(false));
          }}
        >
          <p className="text-[14.5px] leading-relaxed text-fg-soft">
            Enter the key you have now. It stops working, and you get a new one to save. Your account's keys change too, so anyone who copied the old key learns nothing new.
          </p>
          <p className="text-[13.5px] leading-relaxed text-muted">Update your devices first: ones running Volery older than 0.1.18 won't accept the change.</p>
          <RecoveryKeyInput value={old} onChange={setOld} disabled={working} autoFocus />
          {error && <p className="text-[14px] text-danger">{error}</p>}
          <div className="flex justify-end gap-2">
            <Button type="button" onClick={close}>
              Cancel
            </Button>
            <Button variant="primary" type="submit" disabled={working || kitLength(old) !== KIT_CHARS}>
              {working ? <Spinner /> : "Continue"}
            </Button>
          </div>
        </form>
      </Modal>
    );
  }
  return (
    <Modal title="Save your new recovery key" onClose={close}>
      <div className="flex flex-col gap-3">
        <p className="text-[14.5px] leading-relaxed text-fg-soft">Nothing has changed yet. Your old key keeps working until you press Replace, so save this one first.</p>
        <div className="rounded-xl border border-border bg-surface p-4">
          <code className="block select-all text-center text-[16px] leading-[1.9] tracking-[0.05em] text-fg">{fresh}</code>
        </div>
        <div className="flex gap-2">
          <Button
            onClick={() =>
              void navigator.clipboard.writeText(fresh).then(() => {
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              })
            }
          >
            {copied ? <Check className="size-4" /> : <Copy className="size-4" />} {copied ? "Copied" : "Copy"}
          </Button>
          <Button onClick={download}>
            <Download className="size-4" /> {isIOS ? "Save to Files" : "Download as a file"}
          </Button>
        </div>
        <label className="flex cursor-pointer items-start gap-3 text-[14.5px]">
          <input type="checkbox" className="mt-1 size-4 shrink-0 accent-[var(--accent)]" checked={saved} onChange={(e) => setSaved(e.target.checked)} />
          <span>I've stored this key somewhere safe.</span>
        </label>
        {error && <p className="text-[14px] text-danger">{error}</p>}
        <div className="flex justify-end gap-2">
          <Button type="button" disabled={working} onClick={close}>
            Cancel
          </Button>
          <Button
            variant="primary"
            disabled={!saved || working}
            onClick={() => {
              setError(null);
              setWorking(true);
              core.publishNewRecoveryKey().then(
                () => {
                  toast("Recovery key replaced. The old one no longer works.");
                  onClose();
                },
                (err) => {
                  setError(errText(err));
                  setWorking(false);
                },
              );
            }}
          >
            {working ? (
              <>
                <Spinner /> Replacing…
              </>
            ) : (
              "Replace the recovery key"
            )}
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function CheckRecoveryKey({ onClose }: { onClose: () => void }) {
  const [kit, setKit] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <Modal title="Check your recovery key" onClose={onClose}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          setError(null);
          core.checkRecoveryKit(kit.trim()).then(
            () => {
              toast("That's the recovery key for this account.");
              onClose();
            },
            (err) => setError(errText(err)),
          );
        }}
      >
        <p className="text-[14.5px] leading-relaxed text-fg-soft">Type the key you saved. It's checked here and isn't sent anywhere.</p>
        <RecoveryKeyInput value={kit} onChange={setKit} autoFocus />
        {error && <p className="text-[14px] text-danger">{error}</p>}
        <div className="flex justify-end gap-2">
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" disabled={kitLength(kit) !== KIT_CHARS}>
            Check
          </Button>
        </div>
      </form>
    </Modal>
  );
}

const ROLE_HELP = {
  admin: "Can manage devices, browsers, admins, settings and history.",
  member: "Can chat, approve agent requests and work in workspaces.",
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
      toast(`${target.name} removed.`);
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
      <p className="text-[14.5px] leading-relaxed text-fg-soft">It loses access straight away.</p>
      {upgradeNeeded && (
        <div className="mt-4 flex flex-col gap-3">
          <p className="rounded-lg border border-warn/40 bg-warn-soft px-3 py-2 text-[13.5px] leading-relaxed text-fg-soft">
            Enter your recovery key, or {target.name} could still get back in.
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
              "Remove"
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
  const [name, setName] = useState(() => `Linked ${new Date().toLocaleDateString(undefined, { day: "numeric", month: "short" })}`);
  const [admin, setAdmin] = useState(true);
  const [busy, setBusy] = useState(false);
  // Step two: the safety code of the browser that asked with this code, to compare before linking.
  const [checked, setChecked] = useState<string | null>(null);
  const fail = (err: unknown) => {
    toast(err instanceof Error ? err.message : String(err), "error");
    setBusy(false);
  };
  return (
    <Modal title="Link a browser or app" onClose={onClose}>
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
          core.linkApprove(code.trim(), name.trim() || "Linked", admin).then(() => {
            toast("Linked.");
            onClose();
          }, fail);
        }}
      >
        {checked === null ? (
          <>
            <p className="text-[14.5px] leading-relaxed text-fg-soft">On the new browser or app, choose “Link this browser” or “Link this app”, and paste its code here.</p>
            <Field label="Link code">
              <input className={`${inputClass} font-mono text-[13px]`} value={code} onChange={(e) => setCode(e.target.value)} autoFocus spellCheck={false} />
            </Field>
          </>
        ) : (
          <>
            <div className="rounded-lg border border-border bg-surface-2 px-4 py-3">
              <div className="text-[13px] text-muted">Safety code of the browser or app asking to join</div>
              <code className="mt-1 block text-[18px] font-semibold tracking-[0.06em] text-fg">{checked}</code>
              <p className="mt-2 text-[13.5px] leading-relaxed text-fg-soft">If it shows a different code, cancel.</p>
            </div>
            <Field label="Name it">
              <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} onFocus={(e) => e.target.select()} autoFocus />
            </Field>
            <label className="flex items-start gap-3 rounded-lg border border-border p-3">
              <input type="checkbox" checked={admin} onChange={(e) => setAdmin(e.target.checked)} className="mt-1 accent-[var(--accent)]" />
              <span className="text-[14px] leading-relaxed">
                <span className="font-medium">Admin</span>
                <span className="block text-[13px] text-muted">{ROLE_HELP.admin}</span>
              </span>
            </label>
            <p className="text-[13px] leading-relaxed text-muted">It will be able to read your chat history.</p>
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
              {busy ? <Spinner /> : "Codes match, link"}
            </Button>
          )}
        </div>
      </form>
    </Modal>
  );
}

export function Settings() {
  const clients = useStore((s) => (s.roster?.endpoints ?? []).filter((e) => e.role === "client" && !e.revoked));
  const admin = useStore((s) => s.roster?.iAmAdmin ?? false);
  const keysCurrent = useStore((s) => s.roster?.keysCurrent ?? true);
  const upgradeNeeded = useStore((s) => s.roster?.recoveryUpgradeNeeded ?? false);
  // A roster change is in flight: the worker runs them one at a time.
  const [rosterBusy, setRosterBusy] = useState(false);
  const [linking, setLinking] = useState(false);
  const [forget, setForget] = useState(false);
  const [removing, setRemoving] = useState<{ id: string; name: string } | null>(null);
  const [roleChange, setRoleChange] = useState<{ id: string; name: string; admin: boolean } | null>(null);
  const version = useVersionStatus();

  return (
    <div className="mx-auto flex max-w-3xl flex-col gap-5 px-4 py-6 sm:px-6 lg:px-8 lg:py-8">
      <PageHeader title="Settings" />
      {/* An update waiting goes first; otherwise the version sits at the end. */}
      {version.kind === "newer" && <VersionCard status={version} />}
      <AppearanceCard />

      <Card
        title="Browsers and apps"
        icon={Monitor}
        action={
          admin && (
            <Button size="sm" onClick={() => setLinking(true)}>
              <Link2 className="size-4" /> Link
            </Button>
          )
        }
      >
        {!keysCurrent && (
          <p className="mb-3 rounded-lg border border-warn/40 bg-warn-soft px-3 py-2 text-[13.5px] leading-relaxed text-fg-soft">
            {thisClient[0].toUpperCase() + thisClient.slice(1)} is waiting for new account keys. Open Volery somewhere else you're signed in, or sign out here and use your recovery
            key.
          </p>
        )}
        <div className="divide-y divide-border">
          {clients.map((c) => (
            <div key={c.id} className="flex items-center gap-3 py-2.5">
              <div className="min-w-0 flex-1">
                <div className="text-[14.5px]">
                  {c.name} {c.isMe && <span className="text-[12.5px] text-accent">· {thisClient}</span>}
                </div>
                <div className="text-[12.5px] text-muted">
                  Safety code <code>{c.safetyCode}</code>
                </div>
              </div>
              {!c.isMe && admin ? (
                <RoleSwitch name={c.name} admin={c.admin} disabled={rosterBusy} onPick={(a) => setRoleChange({ id: c.id, name: c.name, admin: a })} />
              ) : (
                <Badge tone={c.admin ? "accent" : "neutral"}>{c.admin ? "Admin" : "Member"}</Badge>
              )}
              {!c.isMe && admin && (
                <Button size="sm" variant="ghost" disabled={rosterBusy} onClick={() => setRemoving({ id: c.id, name: c.name })} title="Remove" aria-label={`Remove ${c.name}`}>
                  <Trash2 className="size-4" />
                </Button>
              )}
            </div>
          ))}
        </div>
      </Card>

      <RecoveryCard admin={admin} browsers={clients.length} upgradeNeeded={upgradeNeeded} busy={rosterBusy} setBusy={setRosterBusy} onLink={() => setLinking(true)} />

      {/* iOS suspends the app in the background and a web view has no push: nothing to turn on. */}
      {isIOS ? null : isDesktop ? <DesktopNotificationsCard /> : <NotificationsCard />}

      <ChatLimitCard admin={admin} />
      <HistoryCard admin={admin} />

      {version.kind !== "newer" && <VersionCard status={version} />}

      <Card title={`Sign out of ${thisClient}`} icon={LogOut}>
        <p className="text-[14px] leading-relaxed text-muted">
          If this {isIOS ? "iPhone or iPad" : isTouch ? "phone or tablet" : "computer"} is shared or being given away, also remove {thisClient} from another one.
        </p>
        <Button variant="danger" className="mt-3" onClick={() => setForget(true)}>
          Sign out and delete keys
        </Button>
      </Card>

      <p className="pb-2 text-center text-[13px] text-muted">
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
        <Modal title={`Sign out of ${thisClient}?`} onClose={() => setForget(false)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">
            {clients.length > 1
              ? "You'll need another signed-in browser or app, or your recovery key, to get back in."
              : `You're only signed in on ${thisClient}. Without your recovery key, you'll lose your account.`}
          </p>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setForget(false)}>Cancel</Button>
            <Button
              variant="danger"
              onClick={() =>
                void core.forgetBrowser().then(
                  () => location.reload(),
                  (e) => toast(`Couldn't sign out: ${e instanceof Error ? e.message : String(e)}`, "error"),
                )
              }
            >
              Sign out and delete keys
            </Button>
          </div>
        </Modal>
      )}
    </div>
  );
}

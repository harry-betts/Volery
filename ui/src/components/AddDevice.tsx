import { CheckCircle2, ChevronRight, RefreshCw, ShieldCheck } from "lucide-react";
import clsx from "clsx";
import { useCallback, useEffect, useMemo, useState } from "react";
import { core } from "../core";
import { serverOrigin } from "../lib/desktop";
import { INSTALL_PS1_URL, INSTALL_SCRIPT_URL } from "../lib/project";
import { setState, toast, useStore } from "../lib/store";
import { Button, CodeBox, Field, Modal, Spinner, inputClass } from "./ui";

type Verified = { hostname: string; os: string; safetyCode: string };

const CODE_TTL_MS = 15 * 60_000;

/** When a code stops working, on this browser's clock. The server gives Unix
 * seconds; if this clock disagrees wildly, assume the usual 15 minutes. */
function deadline(expiresAt: number) {
  const now = Date.now();
  const t = expiresAt * 1000;
  return t > now && t <= now + 2 * CODE_TTL_MS ? t : now + CODE_TTL_MS;
}

type Platform = "unix" | "windows";

/** Which install command to show first: this browser's own OS, if it's Windows. */
function guessPlatform(): Platform {
  const ua = navigator.userAgent;
  return /Windows/i.test(ua) && !/Windows Phone/i.test(ua) ? "windows" : "unix";
}

function errText(e: unknown) {
  return e instanceof Error ? e.message : String(e);
}

/** Add-device flow: install command → wait → compare safety code → name → approve. */
export function AddDevice({ onClose }: { onClose: () => void }) {
  const [code, setCode] = useState<{ token: string; code: string; until: number } | null>(null);
  const [expired, setExpired] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [verified, setVerified] = useState<Verified | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const [platform, setPlatform] = useState<Platform>(guessPlatform);
  const [confirmStop, setConfirmStop] = useState(false);
  const pending = useStore((s) => (code ? s.enrolPending.find((p) => p.token === code.token) : undefined));

  const newCode = useCallback(() => {
    setCode(null);
    setError(null);
    setExpired(false);
    core.createEnrolToken().then(
      (c) => setCode({ token: c.token, code: c.code, until: deadline(c.expiresAt) }),
      (e) => setError(errText(e)),
    );
  }, []);
  useEffect(newCode, [newCode]);

  // The code works for 15 minutes; after that, offer a fresh one.
  useEffect(() => {
    if (!code) return;
    const t = setTimeout(() => setExpired(true), Math.max(0, code.until - Date.now()));
    return () => clearTimeout(t);
  }, [code]);

  useEffect(() => {
    if (!pending || verified) return;
    core.verifyEnrolment(pending).then(
      (v) => {
        setVerified(v);
        setName(v.hostname);
      },
      (e) => {
        // The code is used up: drop the failed attempt and offer a new code.
        setState((s) => ({ enrolPending: s.enrolPending.filter((p) => p.token !== pending.token) }));
        setError(`A device failed its identity check (${errText(e)}) and wasn't added. Get a new code and run the command again.`);
      },
    );
  }, [pending, verified]);

  // Once a device has checked in, a stray click, Escape or reload would throw the attempt away.
  const joining = !!(pending || verified) && !done;
  const requestClose = () => (joining ? setConfirmStop(true) : onClose());
  useEffect(() => {
    if (!joining) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [joining]);

  const origin = serverOrigin();
  const commands = useMemo(
    () =>
      code
        ? {
            unix: `curl -fsSL ${INSTALL_SCRIPT_URL} | VOLERY_SERVER=${origin} sh -s -- ${code.code}`,
            windows: `& ([scriptblock]::Create((irm ${INSTALL_PS1_URL}))) -Server ${origin} -Code ${code.code}`,
            manual: `voleryd join ${code.code}`,
          }
        : null,
    [code, origin],
  );

  const approve = async () => {
    if (!pending || !verified) return;
    setBusy(true);
    try {
      await core.approveDevice(pending, name.trim() || verified.hostname);
      setState((s) => ({ enrolPending: s.enrolPending.filter((p) => p.token !== pending.token) }));
      setDone(true);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={done ? "Device added" : verified ? "Approve this device?" : "Add a device"} onClose={requestClose} wide>
      {error && <p className="mb-4 text-[14px] text-danger">{error}</p>}
      {done ? (
        <div className="flex flex-col items-center py-6 text-center">
          <CheckCircle2 className="size-12 text-ok" />
          <p className="mt-3 text-[15.5px] text-fg">{name} is now one of your devices.</p>
          <Button variant="primary" className="mt-6" onClick={onClose}>
            Done
          </Button>
        </div>
      ) : verified ? (
        <div className="flex flex-col gap-5">
          <div className="rounded-xl border border-border bg-surface-2 p-4">
            <div className="text-[15.5px] font-semibold">{verified.hostname}</div>
            <div className="text-[13.5px] text-muted">{verified.os}</div>
          </div>
          <div>
            <p className="text-[14.5px] leading-relaxed text-fg-soft">Check that the machine's terminal shows this code:</p>
            <div className="mt-3 flex items-center gap-3 rounded-xl border border-ok/40 bg-ok-soft p-4">
              <ShieldCheck className="size-6 shrink-0 text-ok" />
              <code className="text-[19px] tracking-[0.08em] text-fg">{verified.safetyCode}</code>
            </div>
            <p className="mt-2 text-[13px] text-muted">If it's different, don't approve.</p>
          </div>
          <Field label="Device name">
            <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          <div className="flex justify-end gap-2">
            <Button onClick={requestClose}>Cancel</Button>
            <Button variant="primary" disabled={busy} onClick={() => void approve()}>
              {busy ? <Spinner /> : "Codes match, add device"}
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-col gap-4">
          <p className="text-[14.5px] leading-relaxed text-fg-soft">Run this on the machine you want to add.</p>
          {commands && !expired ? (
            <>
              <div role="group" aria-label="Operating system" className="flex self-start rounded-lg border border-border bg-surface-2 p-0.5">
                {(
                  [
                    ["unix", "Linux & macOS"],
                    ["windows", "Windows"],
                  ] as const
                ).map(([p, label]) => (
                  <button
                    key={p}
                    aria-pressed={platform === p}
                    onClick={() => setPlatform(p)}
                    className={clsx("rounded-md px-3 py-1 text-[13px] transition-colors", platform === p ? "bg-surface-3 font-medium text-fg" : "text-muted hover:text-fg-soft")}
                  >
                    {label}
                  </button>
                ))}
              </div>
              {platform === "windows" ? (
                <CodeBox label="Install and join (run in PowerShell)" text={commands.windows} />
              ) : (
                <CodeBox label="Install and join (run in a terminal)" text={commands.unix} />
              )}
              <details className="group">
                <summary className="flex cursor-pointer list-none items-center gap-1 text-[13.5px] text-muted hover:text-fg">
                  <ChevronRight className="size-4 transition-transform group-open:rotate-90" /> voleryd is already installed there
                </summary>
                <div className="mt-2">
                  <CodeBox label="Join (run in a terminal)" text={commands.manual} />
                </div>
              </details>
            </>
          ) : (
            !code &&
            !error && (
              <div className="flex items-center gap-2 text-[14px] text-muted">
                <Spinner /> Creating a one-time code…
              </div>
            )
          )}
          {code && !error && !expired && (
            <div className="mt-2 flex items-center gap-2.5 rounded-lg bg-surface-2 px-3.5 py-3 text-[14px] text-muted">
              <Spinner className="text-accent" /> Waiting for the device… The code expires in 15 minutes.
            </div>
          )}
          {expired && !error && <p className="rounded-lg bg-surface-2 px-3.5 py-3 text-[14px] text-muted">This code has expired.</p>}
          <div className="flex justify-end gap-2">
            {(expired || error) && (
              <Button onClick={newCode}>
                <RefreshCw className="size-4" /> Get a new code
              </Button>
            )}
            <Button onClick={requestClose}>Close</Button>
          </div>
        </div>
      )}
      {confirmStop && joining && (
        <Modal title="Stop adding this device?" onClose={() => setConfirmStop(false)}>
          <p className="text-[14.5px] leading-relaxed text-fg-soft">{verified?.hostname ?? "The device"} won't be added.</p>
          <div className="mt-6 flex justify-end gap-2">
            <Button variant="danger" onClick={onClose}>
              Stop adding
            </Button>
            <Button variant="primary" onClick={() => setConfirmStop(false)}>
              Keep going
            </Button>
          </div>
        </Modal>
      )}
    </Modal>
  );
}

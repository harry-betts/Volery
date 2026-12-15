import { CheckCircle2, ShieldCheck } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { core } from "../core";
import { setState, toast, useStore } from "../lib/store";
import { Button, CodeBox, Field, Modal, Spinner, inputClass } from "./ui";

type Verified = { hostname: string; os: string; safetyCode: string };

/** Add-device flow: install command → wait → compare safety code → name → approve. */
export function AddDevice({ onClose }: { onClose: () => void }) {
  const [code, setCode] = useState<{ token: string; code: string; expiresAt: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [verified, setVerified] = useState<Verified | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const pending = useStore((s) => (code ? s.enrolPending.find((p) => p.token === code.token) : undefined));

  useEffect(() => {
    core.createEnrolToken().then(setCode, (e) => setError(e instanceof Error ? e.message : String(e)));
  }, []);

  useEffect(() => {
    if (!pending || verified) return;
    core.verifyEnrolment(pending).then(
      (v) => {
        setVerified(v);
        setName(v.hostname);
      },
      (e) => setError(`A device tried to join but failed verification: ${e instanceof Error ? e.message : e}`),
    );
  }, [pending, verified]);

  const origin = location.origin;
  const commands = useMemo(
    () =>
      code
        ? {
            install: `curl -fsSL ${origin}/download/install.sh | VOLERY_SERVER=${origin} sh -s -- ${code.code}`,
            manual: `voleryd join ${code.code}`,
          }
        : null,
    [code, origin],
  );

  const approve = async () => {
    if (!pending) return;
    setBusy(true);
    try {
      await core.approveDevice(pending, name.trim() || verified!.hostname);
      setState((s) => ({ enrolPending: s.enrolPending.filter((p) => p.token !== pending.token) }));
      setDone(true);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={done ? "Device added" : verified ? "Approve this device?" : "Add a device"} onClose={onClose} wide>
      {error && <p className="mb-4 text-[14px] text-danger">{error}</p>}
      {done ? (
        <div className="flex flex-col items-center py-6 text-center">
          <CheckCircle2 className="size-12 text-ok" />
          <p className="mt-3 text-[15.5px] text-fg">{name} is now part of your fleet.</p>
          <p className="mt-1 text-[14px] text-muted">It will show as online in a moment.</p>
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
            <p className="text-[14.5px] leading-relaxed text-fg-soft">The terminal on that machine shows a safety code. Check it matches:</p>
            <div className="mt-3 flex items-center gap-3 rounded-xl border border-ok/40 bg-ok-soft p-4">
              <ShieldCheck className="size-6 shrink-0 text-ok" />
              <code className="text-[19px] tracking-[0.08em] text-fg">{verified.safetyCode}</code>
            </div>
            <p className="mt-2 text-[13px] text-muted">If it doesn't match, don't approve. Something else is trying to join.</p>
          </div>
          <Field label="Name">
            <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          <div className="flex justify-end gap-2">
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="primary" disabled={busy} onClick={() => void approve()}>
              {busy ? <Spinner /> : "Codes match, approve"}
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-col gap-4">
          <p className="text-[14.5px] leading-relaxed text-fg-soft">Run this on the machine you want to add. It installs the Volery daemon and asks to join your account.</p>
          {commands ? (
            <>
              <CodeBox label="Install and join (Linux or macOS)" text={commands.install} />
              <CodeBox label="Already have voleryd installed?" text={commands.manual} />
            </>
          ) : (
            <div className="flex items-center gap-2 text-[14px] text-muted">
              <Spinner /> Creating a one-time code…
            </div>
          )}
          <div className="mt-2 flex items-center gap-2.5 rounded-lg bg-surface-2 px-3.5 py-3 text-[14px] text-muted">
            <Spinner className="text-accent" /> Waiting for the device to check in. The code works once and expires in 15 minutes.
          </div>
          <div className="flex justify-end">
            <Button onClick={onClose}>Close</Button>
          </div>
        </div>
      )}
    </Modal>
  );
}

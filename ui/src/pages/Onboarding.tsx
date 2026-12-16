import { Bird, Download, KeyRound, Link2, Sparkles } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Button, CodeBox, Field, Spinner, inputClass } from "../components/ui";
import { core, onCoreEvent } from "../core";
import { isIOS, shareTextFile } from "../lib/ios";
import { forgetServer, isApp, isDesktop, saveRecoveryKit, serverOrigin, thisClient } from "../lib/desktop";
import { setState, toast, useStore } from "../lib/store";

function defaultBrowserName() {
  const ua = navigator.userAgent;
  if (isIOS) return /iPhone/.test(ua) ? "iPhone app" : "iPad app";
  if (isDesktop) return /Mac OS X|Macintosh/.test(ua) ? "Desktop app on Mac" : /Windows/.test(ua) ? "Desktop app on Windows" : "Desktop app on Linux";
  const browser = /Firefox\//.test(ua) ? "Firefox" : /Edg\//.test(ua) ? "Edge" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "Browser";
  const os = /Mac OS X/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : /Android/.test(ua) ? "Android" : /iPhone|iPad/.test(ua) ? "iPhone" : /Linux/.test(ua) ? "Linux" : "";
  return os ? `${browser} on ${os}` : browser;
}

function Shell({ children }: { children: React.ReactNode }) {
  return (
    <div className="grid min-h-dvh place-items-center bg-bg px-4 py-10 shell:h-dvh shell:overflow-y-auto shell:pt-[calc(env(safe-area-inset-top)+1.5rem)]">
      <div className="w-full max-w-[520px]">
        <div className="mb-8 flex items-center gap-2.5">
          <div className="grid size-9 place-items-center rounded-xl bg-accent text-accent-fg">
            <Bird className="size-5" strokeWidth={2.2} />
          </div>
          <span className="text-[19px] font-semibold tracking-[-0.01em]">Volery</span>
        </div>
        {children}
      </div>
    </div>
  );
}

type Step = "choose" | "create" | "kit" | "recover" | "link";

export function Onboarding() {
  const setup = useStore((s) => s.setup);
  const [step, setStep] = useState<Step>("choose");
  const [name, setName] = useState(defaultBrowserName());
  const [token, setToken] = useState("");
  const [kit, setKit] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [created, setCreated] = useState<{ kit: string; me: { accountId: string; endpointId: string; safetyCode: string } } | null>(null);
  const [saved, setSaved] = useState(false);
  const [linkCode, setLinkCode] = useState<{ code: string; safetyCode: string } | null>(null);
  const [linkExpired, setLinkExpired] = useState(false);
  const [copied, setCopied] = useState(false);

  // The core says when a link code stops working (after 15 minutes, or the server forgot it).
  useEffect(() => {
    if (!linkCode) return;
    setLinkExpired(false);
    return onCoreEvent((e) => {
      if (e.type === "link-expired") setLinkExpired(true);
    });
  }, [linkCode]);
  // Leaving the page stops waiting for approval (Back does too).
  useEffect(
    () => () => {
      void core.linkCancel().catch(() => {});
    },
    [],
  );
  // Bumped by Back: a code that arrives after it is dropped (and its wait stopped).
  const linkGen = useRef(0);
  const startLink = () =>
    void run(async () => {
      const gen = linkGen.current;
      const c = await core.linkStart();
      if (gen === linkGen.current) setLinkCode(c);
      else void core.linkCancel().catch(() => {});
    });
  const cancelLink = () => {
    linkGen.current++;
    void core.linkCancel().catch(() => {});
    setLinkCode(null);
    setStep("choose");
  };

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  if (setup.error && step === "choose") {
    return (
      <Shell>
        <h1 className="text-[24px] font-semibold tracking-[-0.015em]">Can't reach the server</h1>
        <p className="mt-2 text-[15px] leading-relaxed text-muted">{setup.error} Check that the Volery server is running, then try again.</p>
        <div className="mt-6 flex gap-2">
          <Button onClick={() => location.reload()}>Try again</Button>
          {isApp && <Button onClick={forgetServer}>Change server</Button>}
        </div>
      </Shell>
    );
  }

  if (step === "kit" && created) {
    const download = () => {
      const text = `Volery recovery kit\n\nAccount: ${created.me.accountId}\nServer: ${serverOrigin()}\n\nRecovery key:\n${created.kit}\n\nAnyone with this key can read your Volery history. Keep it offline.\n`;
      if (isIOS) return void shareTextFile("volery-recovery-kit.txt", text).catch((e) => toast(`Couldn't share the file: ${String(e)}`, "error"));
      if (isDesktop) return void saveRecoveryKit(text).catch((e) => toast(`Couldn't save the file: ${String(e)}`, "error"));
      const blob = new Blob([text], { type: "text/plain" });
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = "volery-recovery-kit.txt";
      a.click();
    };
    return (
      <Shell>
        <h1 className="text-[24px] font-semibold tracking-[-0.015em]">Save your recovery key</h1>
        <p className="mt-2 text-[15px] leading-relaxed text-muted">If you lose this key and every browser and app you're signed in on, you lose your account. It can't be reset.</p>
        <div className="mt-6 rounded-xl border border-border bg-surface p-5">
          <code className="block text-center text-[17px] leading-[1.9] tracking-[0.06em] text-fg">{created.kit}</code>
        </div>
        <div className="mt-3 flex gap-2">
          <Button
            onClick={() =>
              void navigator.clipboard.writeText(created.kit).then(() => {
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              })
            }
          >
            {copied ? "Copied" : "Copy"}
          </Button>
          <Button onClick={download}>
            <Download className="size-4" /> {isIOS ? "Save to Files" : "Download as a file"}
          </Button>
        </div>
        <label className="mt-6 flex cursor-pointer items-start gap-3 text-[14.5px]">
          <input type="checkbox" className="mt-1 size-4 accent-[var(--accent)]" checked={saved} onChange={(e) => setSaved(e.target.checked)} />
          <span>I've stored this key somewhere safe.</span>
        </label>
        <Button variant="primary" className="mt-6 w-full" disabled={!saved} onClick={() => setState({ phase: "member", me: created.me })}>
          Continue
        </Button>
      </Shell>
    );
  }

  if (step === "create") {
    return (
      <Shell>
        <h1 className="text-[24px] font-semibold tracking-[-0.015em]">Create your account</h1>
        <form
          className="mt-6 flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            void run(async () => {
              const r = await core.createAccount(name.trim() || defaultBrowserName(), token.trim() || undefined);
              setCreated({ kit: r.recoveryKit, me: r });
              setStep("kit");
            });
          }}
        >
          <Field label={`Name ${thisClient}`}>
            <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} autoFocus />
          </Field>
          {setup.signup === "token" && (
            <Field label="Sign-up code">
              <input className={inputClass} value={token} onChange={(e) => setToken(e.target.value)} />
            </Field>
          )}
          {error && <p className="text-[14px] text-danger">{error}</p>}
          <div className="flex gap-2">
            <Button type="button" onClick={() => setStep("choose")}>
              Back
            </Button>
            <Button variant="primary" type="submit" disabled={busy} className="flex-1">
              {busy ? (
                <>
                  <Spinner /> Generating keys…
                </>
              ) : (
                "Create account"
              )}
            </Button>
          </div>
        </form>
      </Shell>
    );
  }

  if (step === "recover") {
    return (
      <Shell>
        <h1 className="text-[24px] font-semibold tracking-[-0.015em]">Recover your account</h1>
        <form
          className="mt-6 flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            void run(async () => {
              const me = await core.recover(kit, name.trim() || defaultBrowserName());
              setState({ phase: "member", me });
            });
          }}
        >
          <Field label="Recovery key">
            <textarea
              className={`${inputClass} h-24 resize-none py-2 font-mono text-[14px] tracking-[0.04em]`}
              value={kit}
              onChange={(e) => setKit(e.target.value)}
              placeholder="XXXX-XXXX-…"
              autoFocus
              spellCheck={false}
            />
          </Field>
          <Field label={`Name ${thisClient}`}>
            <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          {error && <p className="text-[14px] text-danger">{error}</p>}
          <div className="flex gap-2">
            <Button type="button" onClick={() => setStep("choose")}>
              Back
            </Button>
            <Button variant="primary" type="submit" disabled={busy || kit.trim().length < 20} className="flex-1">
              {busy ? <Spinner /> : "Recover"}
            </Button>
          </div>
        </form>
      </Shell>
    );
  }

  if (step === "link") {
    return (
      <Shell>
        <h1 className="text-[24px] font-semibold tracking-[-0.015em]">Link {thisClient}</h1>
        {!linkCode ? (
          <>
            {error && <p className="mt-4 text-[14px] text-danger">{error}</p>}
            <div className="mt-6 flex gap-2">
              <Button onClick={cancelLink}>Back</Button>
              <Button variant="primary" className="flex-1" disabled={busy} onClick={startLink}>
                {busy ? <Spinner /> : "Get a link code"}
              </Button>
            </div>
          </>
        ) : (
          <>
            <p className="mt-3 text-[15px] leading-relaxed text-fg-soft">Where you're already signed in, open Settings → Browsers and apps → Link, and paste this code:</p>
            {linkExpired ? (
              <p className="mt-4 rounded-lg bg-surface-2 px-3.5 py-3 text-[14px] text-muted">This code has expired.</p>
            ) : (
              <>
                <div className="mt-4">
                  <CodeBox text={linkCode.code} />
                </div>
                <p className="mt-4 text-[14px] leading-relaxed text-muted">
                  Only approve if it shows this safety code: <code className="text-fg">{linkCode.safetyCode}</code>
                </p>
                <p className="mt-6 flex items-center gap-2 text-[14px] text-muted">
                  <Spinner /> Waiting for approval…
                </p>
              </>
            )}
            <div className="mt-6 flex gap-2">
              <Button onClick={cancelLink}>Back</Button>
              {linkExpired && (
                <Button variant="primary" className="flex-1" disabled={busy} onClick={startLink}>
                  {busy ? <Spinner /> : "Get a new link code"}
                </Button>
              )}
            </div>
          </>
        )}
      </Shell>
    );
  }

  const Option = ({ icon: Icon, title, onClick, primary }: { icon: typeof Sparkles; title: string; onClick: () => void; primary?: boolean }) => (
    <button
      onClick={onClick}
      className={`flex w-full items-center gap-4 rounded-xl border p-4 text-left transition-colors ${primary ? "border-accent/50 bg-accent-soft hover:border-accent" : "border-border bg-surface hover:border-border-strong"}`}
    >
      <div className={`grid size-10 shrink-0 place-items-center rounded-lg ${primary ? "bg-accent text-accent-fg" : "bg-surface-2 text-fg-soft"}`}>
        <Icon className="size-5" />
      </div>
      <div className="text-[15.5px] font-semibold text-fg">{title}</div>
    </button>
  );

  const canCreate = setup.signup !== "first" || !setup.hasAccounts;
  return (
    <Shell>
      {setup.notice && <p className="mb-6 rounded-lg border border-warn/40 bg-warn-soft px-3.5 py-2.5 text-[14px] leading-relaxed text-fg-soft">{setup.notice}</p>}
      <h1 className="text-[26px] font-semibold tracking-[-0.02em]">Welcome to Volery</h1>
      <div className="mt-8 flex flex-col gap-3">
        {canCreate && <Option primary icon={Sparkles} title="Create an account" onClick={() => setStep("create")} />}
        <Option icon={Link2} title={`Link ${thisClient}`} onClick={() => setStep("link")} />
        <Option icon={KeyRound} title="Use a recovery key" onClick={() => setStep("recover")} />
      </div>
      {isApp ? (
        <p className="mt-8 text-[13px] text-muted">
          {serverOrigin()} ·{" "}
          <button className="text-accent hover:underline" onClick={forgetServer}>
            Change server
          </button>
        </p>
      ) : (
        setup.serverName && <p className="mt-8 text-[13px] text-muted">{setup.serverName} server</p>
      )}
    </Shell>
  );
}

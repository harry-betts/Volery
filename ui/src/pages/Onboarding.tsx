import clsx from "clsx";
import { Check, ChevronRight, Copy, Download, KeyRound, Link2, Sparkles } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { AuthShell, AuthTitle, Logo, authButton, authInput } from "../components/AuthShell";
import { Button, CodeBox, Field, Spinner, inputClass } from "../components/ui";
import { core, onCoreEvent } from "../core";
import { STORAGE_UNREADABLE } from "../core/types";
import { isIOS, shareTextFile, usePhone } from "../lib/ios";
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
  const [resetting, setResetting] = useState(false);
  const phone = usePhone();
  const input = `${inputClass} ${authInput}`;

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

  // This browser's own storage (its keys) can't be opened: say so, not "can't reach the server".
  if (setup.error?.includes(STORAGE_UNREADABLE) && step === "choose") {
    const detail = setup.error.slice(setup.error.indexOf(STORAGE_UNREADABLE) + STORAGE_UNREADABLE.length).trim();
    const This = thisClient[0].toUpperCase() + thisClient.slice(1);
    return (
      <AuthShell
        footer={
          <>
            <Button variant="primary" className={authButton} onClick={() => location.reload()}>
              Try again
            </Button>
            {!resetting ? (
              <Button className={authButton} onClick={() => setResetting(true)}>
                Set up {thisClient} again
              </Button>
            ) : (
              <Button
                variant="danger"
                className={authButton}
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    await core.resetStorage();
                    location.reload();
                  })
                }
              >
                {busy ? <Spinner /> : `Delete ${thisClient}'s saved keys`}
              </Button>
            )}
          </>
        }
      >
        <AuthTitle
          sub={`${This} couldn't open the keys it saved (${detail}). This can happen after switching to an older version of ${isApp ? "the app" : "your browser"}. Your account and your other devices are fine.`}
        >
          Can't open {thisClient}'s saved keys
        </AuthTitle>
        {resetting && (
          <p className="mt-6 rounded-lg border border-warn/40 bg-warn-soft px-3.5 py-3 text-[14px] leading-relaxed text-fg-soft">
            This deletes only what {thisClient} saved. Then link it again from a browser or app where you're signed in, or use your recovery key.
          </p>
        )}
        {error && <p className="mt-4 text-[14px] text-danger">{error}</p>}
      </AuthShell>
    );
  }

  if (setup.error && step === "choose") {
    return (
      <AuthShell
        footer={
          <>
            <Button variant="primary" className={authButton} onClick={() => location.reload()}>
              Try again
            </Button>
            {isApp && (
              <Button className={authButton} onClick={forgetServer}>
                Change server
              </Button>
            )}
          </>
        }
      >
        <AuthTitle sub={`${setup.error} Check that the Volery server is running, then try again.`}>Can't reach the server</AuthTitle>
      </AuthShell>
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
      <AuthShell
        footer={
          <Button variant="primary" className={authButton} disabled={!saved} onClick={() => setState({ phase: "member", me: created.me })}>
            Continue
          </Button>
        }
      >
        <AuthTitle sub="If you lose this key and every browser and app you're signed in on, you lose your account. Keep it safe; you can replace it later in Settings.">
          Save your recovery key
        </AuthTitle>
        <div className="mt-6 rounded-xl border border-border bg-surface p-5 phone:px-4">
          <code className="block select-all text-center text-[17px] leading-[1.9] tracking-[0.06em] text-fg phone:text-[16px] phone:tracking-[0.04em]">{created.kit}</code>
        </div>
        <div className="mt-3 flex gap-2 phone:grid phone:grid-cols-2">
          <Button
            className={authButton}
            onClick={() =>
              void navigator.clipboard.writeText(created.kit).then(() => {
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              })
            }
          >
            {copied ? <Check className="size-4" /> : <Copy className="size-4" />} {copied ? "Copied" : "Copy"}
          </Button>
          <Button className={authButton} onClick={download}>
            <Download className="size-4" /> {isIOS ? "Save to Files" : phone ? "Download" : "Download as a file"}
          </Button>
        </div>
        <label
          className={clsx(
            "mt-6 flex cursor-pointer items-start gap-3 text-[14.5px]",
            "phone:items-center phone:rounded-xl phone:border phone:px-4 phone:py-3.5 phone:text-[15.5px]",
            saved ? "phone:border-accent/50 phone:bg-accent-soft" : "phone:border-border phone:bg-surface",
          )}
        >
          <input type="checkbox" className="mt-1 size-4 shrink-0 accent-[var(--accent)] phone:mt-0 phone:size-5" checked={saved} onChange={(e) => setSaved(e.target.checked)} />
          <span>I've stored this key somewhere safe.</span>
        </label>
      </AuthShell>
    );
  }

  if (step === "create") {
    return (
      <AuthShell
        onBack={() => setStep("choose")}
        footer={
          <Button variant="primary" type="submit" form="create" disabled={busy} className={authButton}>
            {busy ? (
              <>
                <Spinner /> Generating keys…
              </>
            ) : (
              "Create account"
            )}
          </Button>
        }
      >
        <AuthTitle>Create your account</AuthTitle>
        <form
          id="create"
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
          <Field label={`Name ${thisClient}`} hint="So you can tell your browsers and apps apart in Settings.">
            <input className={input} value={name} onChange={(e) => setName(e.target.value)} autoFocus={!phone} enterKeyHint="done" />
          </Field>
          {setup.signup === "token" && (
            <Field label="Sign-up code">
              <input className={input} value={token} onChange={(e) => setToken(e.target.value)} autoCapitalize="off" autoCorrect="off" spellCheck={false} />
            </Field>
          )}
          {error && <p className="text-[14px] text-danger">{error}</p>}
        </form>
      </AuthShell>
    );
  }

  if (step === "recover") {
    return (
      <AuthShell
        onBack={() => setStep("choose")}
        footer={
          <Button variant="primary" type="submit" form="recover" disabled={busy || kit.trim().length < 20} className={authButton}>
            {busy ? <Spinner /> : "Recover"}
          </Button>
        }
      >
        <AuthTitle>Recover your account</AuthTitle>
        <form
          id="recover"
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
              className={`${input} h-24 resize-none py-2 font-mono text-[14px] tracking-[0.04em] phone:h-28 phone:py-3`}
              value={kit}
              onChange={(e) => setKit(e.target.value)}
              placeholder="XXXX-XXXX-…"
              autoFocus={!phone}
              spellCheck={false}
              autoCapitalize="characters"
              autoCorrect="off"
              autoComplete="off"
            />
          </Field>
          <Field label={`Name ${thisClient}`}>
            <input className={input} value={name} onChange={(e) => setName(e.target.value)} enterKeyHint="done" />
          </Field>
          {error && <p className="text-[14px] text-danger">{error}</p>}
        </form>
      </AuthShell>
    );
  }

  if (step === "link") {
    return (
      <AuthShell
        onBack={cancelLink}
        footer={
          !linkCode || linkExpired ? (
            <Button variant="primary" className={authButton} disabled={busy} onClick={startLink}>
              {busy ? <Spinner /> : linkExpired ? "Get a new link code" : "Get a link code"}
            </Button>
          ) : (
            // On a phone the code's own Copy button is small: a big one too.
            phone && (
              <Button
                variant="primary"
                className={authButton}
                onClick={() =>
                  void navigator.clipboard.writeText(linkCode.code).then(() => {
                    setCopied(true);
                    setTimeout(() => setCopied(false), 1500);
                  })
                }
              >
                {copied ? <Check className="size-4" /> : <Copy className="size-4" />} {copied ? "Copied" : "Copy code"}
              </Button>
            )
          )
        }
      >
        <AuthTitle sub={!linkCode ? `Use a browser or app where you're already signed in to let ${thisClient} in. Your keys are copied over end-to-end encrypted.` : undefined}>
          Link {thisClient}
        </AuthTitle>
        {error && <p className="mt-4 text-[14px] text-danger">{error}</p>}
        {linkCode && (
          <ol className="mt-6 flex flex-col gap-5">
            <li className="flex gap-3">
              <span className="grid size-6 shrink-0 place-items-center rounded-full bg-surface-3 text-[13px] font-semibold tabular-nums">1</span>
              <p className="pt-px text-[15px] leading-relaxed text-fg-soft">
                Where you're already signed in, open <b className="font-medium text-fg">Settings → Browsers and apps → Link</b>.
              </p>
            </li>
            <li className="flex gap-3">
              <span className="grid size-6 shrink-0 place-items-center rounded-full bg-surface-3 text-[13px] font-semibold tabular-nums">2</span>
              <div className="min-w-0 flex-1">
                <p className="pt-px text-[15px] leading-relaxed text-fg-soft">Paste this code there:</p>
                {linkExpired ? (
                  <p className="mt-3 rounded-lg bg-surface-2 px-3.5 py-3 text-[14px] text-muted">This code has expired.</p>
                ) : (
                  <div className="mt-3">
                    <CodeBox text={linkCode.code} />
                  </div>
                )}
              </div>
            </li>
            {!linkExpired && (
              <li className="flex gap-3">
                <span className="grid size-6 shrink-0 place-items-center rounded-full bg-surface-3 text-[13px] font-semibold tabular-nums">3</span>
                <div className="min-w-0 flex-1">
                  <p className="pt-px text-[15px] leading-relaxed text-fg-soft">Approve it only if it shows this safety code:</p>
                  <p className="mt-2 rounded-lg border border-border bg-surface px-3.5 py-2.5 text-center font-mono text-[17px] tracking-[0.06em] text-fg">{linkCode.safetyCode}</p>
                </div>
              </li>
            )}
          </ol>
        )}
        {linkCode && !linkExpired && (
          <p className="mt-6 flex items-center gap-2 text-[14px] text-muted">
            <Spinner /> Waiting for approval…
          </p>
        )}
      </AuthShell>
    );
  }

  const Option = ({ icon: Icon, title, sub, onClick, primary }: { icon: typeof Sparkles; title: string; sub: string; onClick: () => void; primary?: boolean }) => (
    <button
      onClick={onClick}
      className={clsx(
        "flex w-full items-center gap-4 rounded-xl border p-4 text-left transition-colors active:scale-[0.99]",
        primary ? "border-accent/50 bg-accent-soft hover:border-accent" : "border-border bg-surface hover:border-border-strong",
      )}
    >
      <div className={clsx("grid size-10 shrink-0 place-items-center rounded-lg", primary ? "bg-accent text-accent-fg" : "bg-surface-2 text-fg-soft")}>
        <Icon className="size-5" />
      </div>
      <div className="min-w-0 flex-1">
        <div className="text-[15.5px] font-semibold text-fg phone:text-[16px]">{title}</div>
        <div className="text-[13.5px] leading-snug text-muted phone:text-[14px]">{sub}</div>
      </div>
      <ChevronRight className="size-4 shrink-0 text-muted" />
    </button>
  );

  const canCreate = setup.signup !== "first" || !setup.hasAccounts;
  return (
    <AuthShell>
      {phone && (
        <div className="mb-6 mt-4">
          <Logo big />
        </div>
      )}
      {setup.notice && <p className="mb-6 rounded-lg border border-warn/40 bg-warn-soft px-3.5 py-2.5 text-[14px] leading-relaxed text-fg-soft">{setup.notice}</p>}
      <AuthTitle sub="Look after all your machines with the AI agents on them. End-to-end encrypted.">Welcome to Volery</AuthTitle>
      <div className="mt-8 flex flex-col gap-3">
        {canCreate && <Option primary icon={Sparkles} title="Create an account" sub="New to Volery on this server." onClick={() => setStep("create")} />}
        <Option icon={Link2} title={`Link ${thisClient}`} sub="You're already signed in on another device." onClick={() => setStep("link")} />
        <Option icon={KeyRound} title="Use a recovery key" sub="You're not signed in anywhere else." onClick={() => setStep("recover")} />
      </div>
      {isApp ? (
        <p className="mt-8 text-[13px] text-muted phone:text-[14px]">
          <span className="break-all">{serverOrigin()}</span> ·{" "}
          <button className="text-accent hover:underline phone:py-2" onClick={forgetServer}>
            Change server
          </button>
        </p>
      ) : (
        setup.serverName && <p className="mt-8 text-[13px] text-muted">{setup.serverName} server</p>
      )}
    </AuthShell>
  );
}

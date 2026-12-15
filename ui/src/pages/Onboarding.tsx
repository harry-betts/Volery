import { Bird, Download, KeyRound, Link2, ShieldCheck, Sparkles } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Button, CodeBox, Field, Spinner, inputClass } from "../components/ui";
import { core, onCoreEvent } from "../core";
import { setState, useStore } from "../lib/store";

function defaultBrowserName() {
  const ua = navigator.userAgent;
  const browser = /Firefox\//.test(ua) ? "Firefox" : /Edg\//.test(ua) ? "Edge" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "Browser";
  const os = /Mac OS X/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : /Android/.test(ua) ? "Android" : /iPhone|iPad/.test(ua) ? "iPhone" : /Linux/.test(ua) ? "Linux" : "";
  return os ? `${browser} on ${os}` : browser;
}

function Shell({ children }: { children: React.ReactNode }) {
  return (
    <div className="grid min-h-dvh place-items-center bg-bg px-4 py-10">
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
        <Button className="mt-6" onClick={() => location.reload()}>
          Try again
        </Button>
      </Shell>
    );
  }

  if (step === "kit" && created) {
    const download = () => {
      const blob = new Blob(
        [
          `Volery recovery kit\n\nAccount: ${created.me.accountId}\nServer: ${location.origin}\n\nRecovery key:\n${created.kit}\n\nAnyone with this key can read your Volery history. Keep it offline.\n`,
        ],
        { type: "text/plain" },
      );
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = "volery-recovery-kit.txt";
      a.click();
    };
    return (
      <Shell>
        <h1 className="text-[24px] font-semibold tracking-[-0.015em]">Save your recovery key</h1>
        <p className="mt-2 text-[15px] leading-relaxed text-muted">
          Your messages are end-to-end encrypted. If you lose every browser you use Volery in, this key is the only way back in. Nobody, including the server's owner, can reset it
          for you.
        </p>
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
            <Download className="size-4" /> Download as a file
          </Button>
        </div>
        <label className="mt-6 flex cursor-pointer items-start gap-3 text-[14.5px]">
          <input type="checkbox" className="mt-1 size-4 accent-[var(--accent)]" checked={saved} onChange={(e) => setSaved(e.target.checked)} />
          <span>I've stored this key somewhere safe, like a password manager or on paper.</span>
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
        <p className="mt-2 text-[15px] leading-relaxed text-muted">
          This browser creates its own post-quantum keys. They never leave it unencrypted, and the server only ever sees encrypted data.
        </p>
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
          <Field label="Name this browser" hint="So you can tell your browsers apart later.">
            <input className={inputClass} value={name} onChange={(e) => setName(e.target.value)} autoFocus />
          </Field>
          {setup.signup === "token" && (
            <Field label="Sign-up code" hint="This server only lets people with a code create accounts.">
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
        <p className="mt-2 text-[15px] leading-relaxed text-muted">Enter the recovery key you saved when you created your account.</p>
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
          <Field label="Name this browser">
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
        <h1 className="text-[24px] font-semibold tracking-[-0.015em]">Link this browser</h1>
        {!linkCode ? (
          <>
            <p className="mt-2 text-[15px] leading-relaxed text-muted">You'll get a code to enter in a browser that's already signed in.</p>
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
            <ol className="mt-3 flex list-decimal flex-col gap-2 pl-5 text-[15px] leading-relaxed text-fg-soft">
              <li>In a browser that's already signed in, open Settings → Browsers → Link a browser.</li>
              <li>Paste this code there:</li>
            </ol>
            {linkExpired ? (
              <p className="mt-4 rounded-lg bg-surface-2 px-3.5 py-3 text-[14px] text-muted">This code has expired or is no longer valid. Get a new one.</p>
            ) : (
              <>
                <div className="mt-4">
                  <CodeBox text={linkCode.code} />
                </div>
                <p className="mt-4 text-[14px] leading-relaxed text-muted">
                  Name it <span className="text-fg">“{name.trim() || defaultBrowserName()}”</span> there, so you can tell your browsers apart. Once linked, that browser lists this
                  one under Settings → Browsers with the safety code <code className="text-fg">{linkCode.safetyCode}</code>. If it shows a different code, remove it there.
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

  const Option = ({ icon: Icon, title, text, onClick, primary }: { icon: typeof Sparkles; title: string; text: string; onClick: () => void; primary?: boolean }) => (
    <button
      onClick={onClick}
      className={`flex w-full items-start gap-4 rounded-xl border p-4 text-left transition-colors ${primary ? "border-accent/50 bg-accent-soft hover:border-accent" : "border-border bg-surface hover:border-border-strong"}`}
    >
      <div className={`grid size-10 shrink-0 place-items-center rounded-lg ${primary ? "bg-accent text-accent-fg" : "bg-surface-2 text-fg-soft"}`}>
        <Icon className="size-5" />
      </div>
      <div>
        <div className="text-[15.5px] font-semibold text-fg">{title}</div>
        <div className="mt-0.5 text-[14px] leading-relaxed text-muted">{text}</div>
      </div>
    </button>
  );

  const canCreate = setup.signup !== "first" || !setup.hasAccounts;
  return (
    <Shell>
      {setup.notice && <p className="mb-6 rounded-lg border border-warn/40 bg-warn-soft px-3.5 py-2.5 text-[14px] leading-relaxed text-fg-soft">{setup.notice}</p>}
      <h1 className="text-[26px] font-semibold tracking-[-0.02em]">Your machines, one conversation away.</h1>
      <p className="mt-3 text-[15.5px] leading-relaxed text-muted">
        Chat with the AI agent on any of your devices, or give one task to several of them at once. Everything is end-to-end encrypted with post-quantum cryptography.
      </p>
      <div className="mt-8 flex flex-col gap-3">
        {canCreate && <Option primary icon={Sparkles} title="Create an account" text="Start fresh. Takes a few seconds." onClick={() => setStep("create")} />}
        <Option icon={Link2} title="Link this browser" text="Already using Volery elsewhere? Approve this browser from there." onClick={() => setStep("link")} />
        <Option icon={KeyRound} title="Use a recovery key" text="Lost access to your other browsers? Restore with your key." onClick={() => setStep("recover")} />
      </div>
      <p className="mt-8 flex items-center gap-2 text-[13px] text-muted">
        <ShieldCheck className="size-4 text-ok" /> {setup.serverName ?? "Volery"} server · it can't read your messages
      </p>
    </Shell>
  );
}

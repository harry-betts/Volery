// Sign an agent in to its provider from the web app: the device runs the
// agent's own sign-in (e.g. `claude auth login`) in a terminal; you open the
// link it prints, sign in, and paste the code back. The credentials stay on
// the device, with the agent's CLI.

import { CheckCircle2, ClipboardPaste, ExternalLink, RotateCcw } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { core } from "../core";
import { toast, useStore } from "../lib/store";
import { TerminalView } from "./TerminalView";
import { Button, Modal, Spinner, inputClass } from "./ui";

/** How long to wait for the device to report the agent signed in after the sign-in ends. */
const CHECK_WAIT_MS = 10_000;

const URL_RE = /https:\/\/[^\s"'<>\x1b]+/g;
// Terminal escapes (colours, cursor moves, OSC 8 hyperlinks) between the words.
const ESC_RE = /\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g;
const AUTHY = /oauth|authori[sz]e|device|login|signin|sign-in|auth|code|token|activate/i;

/** The links the sign-in printed, the likeliest sign-in page first. */
export function signInLinks(text: string): { main: string | null; others: string[] } {
  const found = [...new Set((text.replace(ESC_RE, "").match(URL_RE) ?? []).map((u) => u.replace(/[.,;:)\]]+$/, "")))];
  // A longer copy of a link (the rest arrived later) replaces the partial one.
  const links = found.filter((u) => !found.some((v) => v !== u && v.startsWith(u)));
  if (!links.length) return { main: null, others: [] };
  const score = (u: string) => {
    let path = u;
    try {
      const url = new URL(u);
      path = url.pathname + url.search;
    } catch {
      /* keep the whole text */
    }
    return (AUTHY.test(path) ? 10_000 : 0) + u.length;
  };
  const main = links.reduce((a, b) => (score(b) > score(a) ? b : a));
  return { main, others: links.filter((u) => u !== main) };
}

function host(u: string) {
  try {
    return new URL(u).host;
  } catch {
    return u;
  }
}

export function SignIn({ device, agent, onClose }: { device: string; agent: string; onClose: () => void }) {
  const info = useStore((s) => s.info[device]?.agents.find((a) => a.id === agent));
  const deviceName = useStore((s) => s.roster?.endpoints.find((e) => e.id === device)?.name ?? "the device");
  const [text, setText] = useState("");
  const [sid, setSid] = useState<string | null>(null);
  const [ended, setEnded] = useState(false);
  const [endError, setEndError] = useState<string | null>(null);
  const [code, setCode] = useState("");
  // Each attempt runs a fresh sign-in terminal.
  const [attempt, setAttempt] = useState(0);
  // After the sign-in ends: waiting for the device's word, or it still isn't signed in.
  const [check, setCheck] = useState<{ state: "checking" | "failed"; error?: string; n: number }>({ state: "checking", n: 0 });
  const signedIn = info?.signed_in === true;

  // The device checks on its own when a sign-in ends (and on "Check again"); its
  // answer comes as updated device info. No answer in a while: it didn't work.
  useEffect(() => {
    if (!ended || endError || check.state !== "checking") return;
    const t = window.setTimeout(() => setCheck((c) => (c.state === "checking" ? { ...c, state: "failed" } : c)), CHECK_WAIT_MS);
    return () => clearTimeout(t);
  }, [ended, endError, check.state, check.n]);

  const checkAgain = () => {
    setCheck((c) => ({ state: "checking", n: c.n + 1 }));
    core.rpc(device, "agents.refresh").catch((e) => setCheck((c) => ({ ...c, state: "failed", error: e instanceof Error ? e.message : String(e) })));
  };
  const restart = () => {
    setAttempt((n) => n + 1);
    setSid(null);
    setEnded(false);
    setEndError(null);
    setText("");
    setCode("");
    setCheck((c) => ({ state: "checking", n: c.n + 1 }));
  };

  // Links may arrive split across chunks: look at everything so far.
  const links = useMemo(() => signInLinks(text), [text]);

  const send = () => {
    if (!sid || !code.trim()) return;
    const data = btoa(String.fromCharCode(...new TextEncoder().encode(`${code.trim()}\r`)));
    void core.sendInSession(sid, { type: "terminal_input", data }).catch((e) => toast(e instanceof Error ? e.message : String(e), "error"));
    setCode("");
  };

  return (
    <Modal title={`Sign in to ${info?.name ?? agent}`} onClose={onClose} wide>
      {signedIn ? (
        <div className="flex flex-col items-center gap-3 py-8 text-center">
          <CheckCircle2 className="size-10 text-ok" />
          <p className="text-[15px]">
            {info?.name} is signed in on {deviceName}.
          </p>
          <Button variant="primary" onClick={onClose}>
            Done
          </Button>
        </div>
      ) : (
        <div className="flex flex-col gap-4">
          <ol className="list-decimal space-y-1 pl-5 text-[14px] leading-relaxed text-fg-soft">
            <li>Open the sign-in page {deviceName} gives you below, and sign in there.</li>
            <li>If it shows you a code, paste it here. Some providers only ask you to confirm a code on their page instead.</li>
          </ol>
          {links.main ? (
            <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
              <a
                href={links.main}
                target="_blank"
                rel="noreferrer noopener"
                className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-3.5 text-[14px] font-medium text-accent-fg hover:opacity-90"
                title={links.main}
              >
                <ExternalLink className="size-4" /> Open sign-in page
              </a>
              <span className="text-[13px] text-muted">on {host(links.main)}</span>
              {links.others.length > 0 && (
                <span className="flex flex-wrap gap-x-3 text-[13px] text-muted">
                  Other links:
                  {links.others.map((l) => (
                    <a key={l} href={l} target="_blank" rel="noreferrer noopener" className="text-accent hover:underline" title={l}>
                      {host(l)}
                    </a>
                  ))}
                </span>
              )}
            </div>
          ) : (
            !ended && <p className="text-[13.5px] text-muted">The link shows up here once {deviceName} prints it. If the terminal asks you something first, answer it there.</p>
          )}
          <form
            className="flex flex-col gap-2 sm:flex-row"
            onSubmit={(e) => {
              e.preventDefault();
              send();
            }}
          >
            <input
              className={inputClass}
              value={code}
              onChange={(e) => setCode(e.target.value)}
              placeholder="Paste the code from the sign-in page"
              autoComplete="off"
              spellCheck={false}
              disabled={!sid || ended}
            />
            <Button type="submit" className="shrink-0 whitespace-nowrap" disabled={!sid || ended || !code.trim()}>
              <ClipboardPaste className="size-4" /> Send code
            </Button>
          </form>
          <div className="flex h-72 overflow-hidden rounded-lg border border-border">
            <TerminalView
              key={attempt}
              device={device}
              cwd=""
              login={agent}
              onOutput={(t) => setText((x) => (x + t).slice(-20000))}
              onSession={(s, e, err) => {
                setSid(s);
                setEnded(e);
                setEndError(err);
              }}
            />
          </div>
          <p className="text-[12.5px] leading-relaxed text-muted">
            This runs {info?.name}'s own sign-in on {deviceName}; the credentials stay there, with the agent. You can also type in the terminal directly (Esc or Tab moves out of
            it).
          </p>
          {ended && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-border bg-surface-2 px-3.5 py-2.5 text-[13.5px]" role="status">
              {endError ? (
                <span className="min-w-0 flex-1 text-danger">The sign-in couldn't run: {endError.replace(/\.$/, "")}.</span>
              ) : check.state === "checking" ? (
                <span className="flex min-w-0 flex-1 items-center gap-2 text-fg-soft">
                  <Spinner className="text-muted" /> Checking whether {info?.name ?? agent} is signed in…
                </span>
              ) : (
                <span className="min-w-0 flex-1 text-fg-soft">
                  {check.error ? `Couldn't check whether it worked: ${check.error}` : `${info?.name ?? agent} still isn't signed in on ${deviceName}.`}
                </span>
              )}
              {!endError && check.state === "failed" && (
                <Button size="sm" variant="ghost" onClick={checkAgain}>
                  Check again
                </Button>
              )}
              {!(endError && /admin/i.test(endError)) && (check.state === "failed" || endError) && (
                <Button size="sm" onClick={restart}>
                  <RotateCcw className="size-4" /> Start sign-in again
                </Button>
              )}
            </div>
          )}
        </div>
      )}
    </Modal>
  );
}

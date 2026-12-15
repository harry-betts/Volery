// Sign an agent in to its provider from the web app: the device runs the
// agent's own sign-in (e.g. `claude auth login`) in a terminal; you open the
// link it prints, sign in, and paste the code back. The credentials stay on
// the device, with the agent's CLI.

import { CheckCircle2, ClipboardPaste, ExternalLink } from "lucide-react";
import { useEffect, useState } from "react";
import { core } from "../core";
import { useStore } from "../lib/store";
import { TerminalView } from "./TerminalView";
import { Button, Modal, inputClass } from "./ui";

const URL_RE = /https:\/\/[^\s"'<>\x1b]+/g;

export function SignIn({ device, agent, onClose }: { device: string; agent: string; onClose: () => void }) {
  const info = useStore((s) => s.info[device]?.agents.find((a) => a.id === agent));
  const deviceName = useStore((s) => s.roster?.endpoints.find((e) => e.id === device)?.name ?? "the device");
  const [links, setLinks] = useState<string[]>([]);
  const [text, setText] = useState("");
  const [sid, setSid] = useState<string | null>(null);
  const [ended, setEnded] = useState(false);
  const [code, setCode] = useState("");
  const signedIn = info?.signed_in === true;

  useEffect(() => {
    // Links may arrive split across chunks: look at everything so far.
    const found = [...new Set(text.replace(/\x1b\[[0-9;?]*[A-Za-z]/g, "").match(URL_RE) ?? [])];
    if (found.length !== links.length) setLinks(found);
  }, [text, links.length]);

  const send = () => {
    if (!sid || !code.trim()) return;
    const data = btoa(String.fromCharCode(...new TextEncoder().encode(`${code.trim()}\r`)));
    void core.sendInSession(sid, { type: "terminal_input", data });
    setCode("");
  };

  return (
    <Modal title={`Sign in ${info?.name ?? agent}`} onClose={onClose} wide>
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
          {links.length > 0 && (
            <div className="flex flex-wrap gap-2">
              {links.map((l) => (
                <a key={l} href={l} target="_blank" rel="noreferrer noopener" className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-3.5 text-[14px] font-medium text-accent-fg hover:opacity-90">
                  <ExternalLink className="size-4" /> Open sign-in page
                </a>
              ))}
            </div>
          )}
          <form
            className="flex gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              send();
            }}
          >
            <input className={inputClass} value={code} onChange={(e) => setCode(e.target.value)} placeholder="Paste the code from the sign-in page" autoComplete="off" spellCheck={false} disabled={!sid || ended} />
            <Button type="submit" className="shrink-0 whitespace-nowrap" disabled={!sid || ended || !code.trim()}>
              <ClipboardPaste className="size-4" /> Send code
            </Button>
          </form>
          <div className="flex h-72 overflow-hidden rounded-lg border border-border">
            <TerminalView
              device={device}
              cwd=""
              login={agent}
              onOutput={(t) => setText((x) => (x + t).slice(-20000))}
              onSession={(s, e) => {
                setSid(s);
                setEnded(e);
              }}
            />
          </div>
          <p className="text-[12.5px] leading-relaxed text-muted">
            This runs {info?.name}'s own sign-in on {deviceName}; the credentials stay there, with the agent. You can also type in the terminal directly.
            {ended && " Checking whether it worked…"}
          </p>
          {ended && (
            <div>
              <Button onClick={() => void core.rpc(device, "agents.refresh").catch(() => {})}>Check again</Button>
            </div>
          )}
        </div>
      )}
    </Modal>
  );
}

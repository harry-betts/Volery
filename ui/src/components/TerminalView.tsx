// A terminal on a device: a login shell in a PTY, end-to-end encrypted like
// chats. Keeps running when you leave; coming back reattaches to it.

import "@xterm/xterm/css/xterm.css";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { RotateCcw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { type CoreEvent, core, onCoreEvent } from "../core";
import { getState, toast } from "../lib/store";
import { Button } from "./ui";

const enc = new TextEncoder();

function toB64(bytes: Uint8Array) {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

function fromB64(s: string) {
  return Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
}

const key = (device: string, cwd: string) => `volery-term:${device}:${cwd}`;

/** `login`: run that agent's sign-in instead of a shell (a fresh one each time). */
export function TerminalView({ device, cwd, login, onOutput, onSession }: { device: string; cwd: string; login?: string; onOutput?: (text: string) => void; onSession?: (sid: string, ended: boolean) => void }) {
  const host = useRef<HTMLDivElement>(null);
  const [sid, setSid] = useState<string | null>(() => (login ? null : localStorage.getItem(key(device, cwd))));
  const [ended, setEnded] = useState(false);
  const output = useRef(onOutput);
  output.current = onOutput;

  useEffect(() => {
    if (sid) onSession?.(sid, ended);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sid, ended]);

  // Start (or reattach to) the shell.
  useEffect(() => {
    if (sid && getState().sessions[sid]?.status !== "ended") return;
    let cancelled = false;
    void core.openSession({ device, agent: "terminal", cwd, title: login ? "Sign in" : "Terminal", prompt: login ? `login:${login}` : "" }).then(
      ({ session }) => {
        if (cancelled) return;
        if (!login) localStorage.setItem(key(device, cwd), session);
        setSid(session);
        setEnded(false);
      },
      (e) => toast(e instanceof Error ? e.message : String(e), "error"),
    );
    return () => {
      cancelled = true;
    };
  }, [sid, device, cwd]);

  useEffect(() => {
    if (!sid || !host.current) return;
    const css = getComputedStyle(document.documentElement);
    const term = new Terminal({
      fontFamily: "'JetBrains Mono Variable', ui-monospace, monospace",
      fontSize: 13.5,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: 5000,
      theme: { background: css.getPropertyValue("--surface").trim() || "#16181d", foreground: css.getPropertyValue("--fg").trim() || "#e6e8ee" },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current);
    fit.fit();

    // Keystrokes, batched briefly: each message is signed and encrypted.
    let pending = "";
    let timer: ReturnType<typeof setTimeout> | null = null;
    const flush = () => {
      timer = null;
      if (!pending) return;
      const data = toB64(enc.encode(pending));
      pending = "";
      void core.sendInSession(sid, { type: "terminal_input", data }).catch(() => {});
    };
    const onData = term.onData((d) => {
      pending += d;
      if (!timer) timer = setTimeout(flush, 25);
    });
    const sendSize = () => void core.sendInSession(sid, { type: "terminal_resize", cols: term.cols, rows: term.rows }).catch(() => {});
    const onResize = term.onResize(sendSize);
    sendSize();
    const ro = new ResizeObserver(() => fit.fit());
    ro.observe(host.current);

    // Redraw from the latest snapshot, then follow live output.
    let drewSnapshot = false;
    void core.loadHistory(sid).catch(() => {});
    const off = onCoreEvent((e) => {
      if (e.type !== "envelope") return;
      const ev: CoreEvent = e.ev;
      if (ev.session !== sid) return;
      const p = ev.payload;
      if (p.type === "terminal_snapshot" && !drewSnapshot) {
        drewSnapshot = true;
        term.reset();
        term.write(fromB64(p.data));
      } else if (p.type === "agent_update" && ev.kind === "live") {
        drewSnapshot = true;
        for (const u of p.updates as { sessionUpdate?: string; data?: string }[])
          if (u.sessionUpdate === "terminal_output" && u.data) {
            const bytes = fromB64(u.data);
            term.write(bytes);
            output.current?.(new TextDecoder().decode(bytes));
          }
      } else if (p.type === "session_end") {
        setEnded(true);
      }
    });
    term.focus();
    return () => {
      off();
      onData.dispose();
      onResize.dispose();
      ro.disconnect();
      if (timer) flush();
      term.dispose();
    };
  }, [sid]);

  return (
    <div className="relative flex min-h-0 flex-1 flex-col bg-surface p-2">
      <div ref={host} className="min-h-0 flex-1" />
      {ended && (
        <div className="absolute inset-x-0 bottom-0 flex items-center gap-3 border-t border-border bg-surface px-4 py-2 text-[13.5px] text-muted">
          <span className="flex-1">{login ? "Sign-in finished." : "The shell exited."}</span>
          {!login && (
            <Button size="sm" onClick={() => setSid(null)}>
              <RotateCcw className="size-4" /> New terminal
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

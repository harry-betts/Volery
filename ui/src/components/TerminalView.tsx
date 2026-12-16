// A terminal on a device: a login shell in a PTY, end-to-end encrypted like
// chats. Keeps running when you leave; coming back reattaches to it.

import "@xterm/xterm/css/xterm.css";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { RotateCcw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { type CoreEvent, core, onCoreEvent } from "../core";
import { getState, toast, useStore } from "../lib/store";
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

const capitalise = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);

const key = (device: string, cwd: string) => `volery-term:${device}:${cwd}`;

// Colours readable on each theme's surface (xterm's defaults assume a dark
// background: yellow and white vanish on white).
const PALETTES = {
  dark: {
    black: "#2a2f3a",
    red: "#ff6b6b",
    green: "#4fd18b",
    yellow: "#f2c14e",
    blue: "#7aa2ff",
    magenta: "#c792ea",
    cyan: "#5fd4e0",
    white: "#c4c9d4",
    brightBlack: "#5f6878",
    brightRed: "#ff8a8a",
    brightGreen: "#7be0a8",
    brightYellow: "#f7d37e",
    brightBlue: "#9dbbff",
    brightMagenta: "#dab0f2",
    brightCyan: "#8ce4ec",
    brightWhite: "#e8eaef",
  },
  light: {
    black: "#151820",
    red: "#c93636",
    green: "#138a4f",
    yellow: "#8a5d00",
    blue: "#2f5fe0",
    magenta: "#9c3fb8",
    cyan: "#0f7c8a",
    white: "#5f6878",
    brightBlack: "#3a4150",
    brightRed: "#a82a2a",
    brightGreen: "#0e6e3f",
    brightYellow: "#6e4a00",
    brightBlue: "#244bb8",
    brightMagenta: "#7d2f94",
    brightCyan: "#0b6370",
    brightWhite: "#151820",
  },
};

function themeNow() {
  const css = getComputedStyle(document.documentElement);
  const light = document.documentElement.dataset.theme === "light";
  const bg = css.getPropertyValue("--surface").trim() || (light ? "#ffffff" : "#161920");
  const fg = css.getPropertyValue("--fg").trim() || (light ? "#151820" : "#e8eaef");
  return {
    ...(light ? PALETTES.light : PALETTES.dark),
    background: bg,
    foreground: fg,
    cursor: fg,
    cursorAccent: bg,
    selectionBackground: light ? "rgba(47, 95, 224, 0.22)" : "rgba(122, 162, 255, 0.3)",
  };
}

// Starting a session, shared by everyone asking for the same one at once
// (StrictMode runs the start effect twice; only one shell or sign-in should open).
type Start = { session: Promise<string>; users: number };
const starting = new Map<string, Start>();

function closeSession(sid: string) {
  void core.sendInSession(sid, { type: "session_close" }).catch(() => {});
}

function start(device: string, cwd: string, login: string | undefined): Start {
  const k = `${device}\0${cwd}\0${login ?? ""}`;
  const running = starting.get(k);
  if (running) return running;
  const st: Start = {
    users: 0,
    session: core
      .openSession({ device, agent: "terminal", cwd, title: login ? "Sign in" : "Terminal", prompt: login ? `login:${login}` : "" })
      .then(({ session }) => {
        // A shell keeps running for when you come back; a sign-in nobody is
        // looking at any more is ended.
        if (!login) localStorage.setItem(key(device, cwd), session);
        else if (st.users === 0) closeSession(session);
        return session;
      })
      .finally(() => starting.delete(k)),
  };
  starting.set(k, st);
  return st;
}

/** `login`: run that agent's sign-in instead of a shell (a fresh one each time, ended when this closes). */
export function TerminalView({
  device,
  cwd,
  login,
  onOutput,
  onSession,
}: {
  device: string;
  cwd: string;
  login?: string;
  onOutput?: (text: string) => void;
  /** The session, whether it ended, and why if the device refused or failed it. */
  onSession?: (sid: string, ended: boolean, error: string | null) => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const [sid, setSid] = useState<string | null>(() => (login ? null : localStorage.getItem(key(device, cwd))));
  const [ended, setEnded] = useState(false);
  // Why the device ended it, when it says (e.g. only admin browsers may open one).
  const [endError, setEndError] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const output = useRef(onOutput);
  output.current = onOutput;
  const endedRef = useRef(ended);
  endedRef.current = ended;
  // The device's list of running sessions says when a shell is gone.
  const gone = useStore((s) => !!sid && s.sessions[sid]?.status === "ended");
  useEffect(() => {
    if (gone) setEnded(true);
  }, [gone]);

  useEffect(() => {
    if (sid) onSession?.(sid, ended, endError);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sid, ended, endError]);

  // Start a shell or sign-in (reattaching to a remembered shell is the effect below).
  useEffect(() => {
    if (sid) {
      // A remembered shell that has since exited: open a fresh one.
      if (!login && getState().sessions[sid]?.status === "ended") setSid(null);
      return;
    }
    let cancelled = false;
    const st = start(device, cwd, login);
    st.users++;
    setFailed(null);
    st.session.then(
      (session) => {
        if (cancelled) return;
        setSid(session);
        setEnded(false);
        setEndError(null);
      },
      (e) => {
        if (cancelled) return;
        const msg = e instanceof Error ? e.message : String(e);
        setFailed(msg);
        toast(msg, "error");
      },
    );
    return () => {
      cancelled = true;
      st.users--;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sid, device, cwd, login, attempt]);

  // A sign-in ends with the dialog; it would otherwise wait on the device forever.
  useEffect(() => {
    if (!sid || !login) return;
    return () => {
      if (!endedRef.current) closeSession(sid);
    };
  }, [sid, login]);

  useEffect(() => {
    if (!sid || !host.current) return;
    const term = new Terminal({
      fontFamily: "'JetBrains Mono Variable', ui-monospace, monospace",
      fontSize: 13.5,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: 5000,
      theme: themeNow(),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current);
    if (login) {
      // A sign-in sits in a dialog: Tab and Escape leave the terminal (the CLI
      // doesn't need them), so the rest of the dialog stays reachable by keyboard.
      term.attachCustomKeyEventHandler((e) => !(e.key === "Tab" || e.key === "Escape"));
    }
    fit.fit();
    // Follow light/dark changes.
    const mo = new MutationObserver(() => (term.options.theme = themeNow()));
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });

    // Keystrokes: each message is signed and encrypted, so ones that come close
    // together go as one. The first after a pause goes almost at once.
    let pending = "";
    let timer: ReturnType<typeof setTimeout> | null = null;
    let sentAt = 0;
    const flush = () => {
      timer = null;
      if (!pending) return;
      sentAt = performance.now();
      const data = toB64(enc.encode(pending));
      pending = "";
      void core.sendInSession(sid, { type: "terminal_input", data }).catch(() => {});
    };
    const onData = term.onData((d) => {
      pending += d;
      if (!timer) timer = setTimeout(flush, Math.max(4, 25 - (performance.now() - sentAt)));
    });
    const sendSize = () => void core.sendInSession(sid, { type: "terminal_resize", cols: term.cols, rows: term.rows }).catch(() => {});
    const onResize = term.onResize(sendSize);
    sendSize();
    const ro = new ResizeObserver(() => fit.fit());
    ro.observe(host.current);

    // Redraw from the latest snapshot, then follow live output.
    let sawLive = false;
    let disposed = false;
    const dec = new TextDecoder();
    void core.loadHistory(sid).catch(() => {
      // A remembered shell that no longer exists (deleted, or purged by
      // retention): forget it and open a fresh one.
      if (disposed || login || getState().sessions[sid]) return;
      if (localStorage.getItem(key(device, cwd)) === sid) localStorage.removeItem(key(device, cwd));
      setSid(null);
    });
    const off = onCoreEvent((e) => {
      if (e.type !== "envelope") return;
      const ev: CoreEvent = e.ev;
      if (ev.session !== sid) return;
      const p = ev.payload;
      // History has a snapshot every so often: each replaces the last, until output arrives live.
      if (p.type === "terminal_snapshot" && !sawLive) {
        // Cleared through the write queue: reset() would run before earlier snapshots are drawn.
        term.write("\x1bc");
        const bytes = fromB64(p.data);
        term.write(bytes);
        output.current?.(dec.decode(bytes));
      } else if (p.type === "agent_update" && ev.kind === "live") {
        sawLive = true;
        for (const u of p.updates as { sessionUpdate?: string; data?: string }[])
          if (u.sessionUpdate === "terminal_output" && u.data) {
            const bytes = fromB64(u.data);
            term.write(bytes);
            output.current?.(dec.decode(bytes, { stream: true }));
          }
      } else if (p.type === "error") {
        setEndError(p.message);
      } else if (p.type === "session_end") {
        setEnded(true);
      }
    });
    // A sign-in starts at its link and code field instead (see above).
    if (!login) term.focus();
    return () => {
      disposed = true;
      off();
      mo.disconnect();
      onData.dispose();
      onResize.dispose();
      ro.disconnect();
      if (timer) flush();
      term.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sid]);

  return (
    <div className="relative flex min-h-0 flex-1 flex-col bg-surface p-2 text-left">
      <div ref={host} className="min-h-0 flex-1" />
      {failed && !sid && (
        <div className="absolute inset-x-0 bottom-0 flex items-center gap-3 border-t border-border bg-surface px-4 py-2 text-[13.5px] text-danger">
          <span className="min-w-0 flex-1">{login ? "Couldn't start the sign-in." : "Couldn't open a terminal."}</span>
          <Button size="sm" onClick={() => setAttempt((n) => n + 1)}>
            <RotateCcw className="size-4" /> Try again
          </Button>
        </div>
      )}
      {ended && (
        <div className="absolute inset-x-0 bottom-0 flex items-center gap-3 border-t border-border bg-surface px-4 py-2 text-[13.5px] text-muted">
          <span className="min-w-0 flex-1">{login ? (endError ? "Sign-in stopped." : "Sign-in finished.") : endError ? capitalise(endError) : "The shell exited."}</span>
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

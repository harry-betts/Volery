import clsx from "clsx";
import { type ButtonHTMLAttributes, type ReactNode, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

type Variant = "primary" | "secondary" | "ghost" | "danger";

export function Button({ variant = "secondary", size = "md", className, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant; size?: "sm" | "md" | "icon" }) {
  return (
    <button
      {...props}
      className={clsx(
        "inline-flex items-center justify-center gap-2 rounded-lg font-medium transition-colors [&_svg]:shrink-0",
        "disabled:cursor-not-allowed disabled:opacity-50",
        size === "md" && "h-9 px-3.5 text-[14px] phone:h-11",
        size === "sm" && "h-8 px-3 text-[13px] phone:h-10 phone:min-w-10",
        // A square button holding just an icon.
        size === "icon" && "size-9 shrink-0 phone:size-11",
        variant === "primary" && "bg-accent text-accent-fg hover:brightness-110",
        variant === "secondary" && "border border-border bg-surface-2 text-fg hover:border-border-strong hover:bg-surface-3",
        variant === "ghost" && "text-fg-soft hover:bg-surface-2 hover:text-fg",
        variant === "danger" && "border border-border bg-surface-2 text-danger hover:bg-danger-soft",
        className,
      )}
    />
  );
}

export function StatusDot({ online, busy }: { online: boolean; busy?: boolean }) {
  return (
    <span className="relative inline-flex size-2.5 shrink-0">
      <span className={clsx("size-2.5 rounded-full", online ? (busy ? "bg-accent animate-pulse-dot" : "bg-ok") : "bg-muted/50")} />
      <span className="sr-only">{online ? (busy ? "Working" : "Online") : "Offline"}</span>
    </span>
  );
}

export function Badge({ tone = "neutral", title, children }: { tone?: "neutral" | "accent" | "warn" | "ok" | "danger"; title?: string; children: ReactNode }) {
  return (
    <span
      title={title}
      className={clsx(
        "inline-flex items-center gap-1 whitespace-nowrap rounded-md px-1.5 py-0.5 text-[12px] font-medium",
        tone === "neutral" && "bg-surface-3 text-fg-soft",
        tone === "accent" && "bg-accent-soft text-accent",
        tone === "warn" && "bg-warn-soft text-warn",
        tone === "ok" && "bg-ok-soft text-ok",
        tone === "danger" && "bg-danger-soft text-danger",
      )}
    >
      {children}
    </span>
  );
}

export function Kbd({ children }: { children: ReactNode }) {
  return <kbd className="rounded border border-border bg-surface-2 px-1.5 py-px text-[11px] text-muted">{children}</kbd>;
}

export function PageHeader({ title, subtitle, actions }: { title: string; subtitle?: ReactNode; actions?: ReactNode }) {
  return (
    // On a phone the title is in the top bar already.
    <header className={clsx("flex flex-wrap items-end justify-between gap-4 pb-6", subtitle || actions ? "phone:items-center phone:pb-4" : "phone:pb-0")}>
      <div className="min-w-0">
        <h1 className="text-[22px] font-semibold tracking-[-0.01em] text-fg phone:sr-only">{title}</h1>
        {subtitle && <p className="mt-1 text-[14px] text-muted phone:mt-0">{subtitle}</p>}
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </header>
  );
}

export function Meter({ label, value }: { label: string; value: number }) {
  const tone = value >= 90 ? "bg-danger" : value >= 75 ? "bg-warn" : "bg-accent";
  return (
    <div className="min-w-0 flex-1">
      <div className="flex justify-between text-[12px] text-muted">
        <span>{label}</span>
        <span className={clsx("tabular-nums", value >= 90 && "text-danger font-medium")}>{value}%</span>
      </div>
      <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-surface-3">
        <div className={clsx("h-full rounded-full", tone)} style={{ width: `${value}%` }} />
      </div>
    </div>
  );
}

export function Field({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <label className="flex flex-col gap-1.5">
      <span className="text-[13.5px] font-medium text-fg">{label}</span>
      {children}
      {hint && <span className="text-[12.5px] leading-relaxed text-muted">{hint}</span>}
    </label>
  );
}

export const inputClass = "h-10 phone:h-11 w-full rounded-lg border border-border bg-surface-2 px-3 text-[14.5px] text-fg outline-none placeholder:text-muted focus:border-accent";

// Open modals, innermost last: Escape and Tab belong to the top one only.
const modals: symbol[] = [];
const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function Modal({ title, onClose, children, wide }: { title: string; onClose: () => void; children: ReactNode; wide?: boolean }) {
  const dialog = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  // What had focus before it opened (read while rendering, before any autofocus).
  const [opener] = useState(() => (document.activeElement instanceof HTMLElement ? document.activeElement : null));

  useEffect(() => {
    const id = Symbol(title);
    modals.push(id);
    const el = dialog.current!;
    // Keep an autofocused field's focus; otherwise focus the dialog itself.
    if (!el.contains(document.activeElement)) el.focus({ preventScroll: true });

    const onKey = (e: KeyboardEvent) => {
      if (modals[modals.length - 1] !== id) return;
      if (e.key === "Escape") {
        e.preventDefault();
        // A terminal that lets Escape through (a sign-in): leave the terminal first.
        if (e.target instanceof Element && e.target.closest(".xterm")) {
          el.focus({ preventScroll: true });
          return;
        }
        e.stopPropagation();
        close.current();
      } else if (e.key === "Tab") {
        const items = [...el.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((x) => x.offsetParent !== null || x === document.activeElement);
        if (!items.length) {
          e.preventDefault();
          el.focus();
          return;
        }
        const first = items[0];
        const last = items[items.length - 1];
        const at = document.activeElement;
        if (!el.contains(at)) {
          e.preventDefault();
          first.focus();
        } else if (e.shiftKey && (at === first || at === el)) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && at === last) {
          e.preventDefault();
          first.focus();
        }
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      modals.splice(modals.indexOf(id), 1);
      // Give focus back once it's really gone (not on StrictMode's rehearsal).
      setTimeout(() => {
        if (!el.isConnected && opener?.isConnected && !document.activeElement?.closest("[role=dialog]")) opener.focus({ preventScroll: true });
      }, 0);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return createPortal(
    <div
      className="fixed inset-0 z-40 grid place-items-center bg-black/50 p-3 text-left backdrop-blur-[2px] sm:p-4 shell:bottom-auto shell:h-[var(--app-h)] phone:place-items-end phone:p-0 phone:pt-[calc(env(safe-area-inset-top)+0.5rem)]"
      onMouseDown={(e) => e.target === e.currentTarget && onClose()}
      role="presentation"
    >
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
        className={clsx(
          "max-h-[90dvh] w-full overflow-y-auto rounded-2xl border border-border bg-surface p-5 shadow-card outline-none sm:p-6 phone:max-h-full phone:max-w-none phone:rounded-b-none phone:border-x-0 phone:border-b-0 phone:pb-[calc(env(safe-area-inset-bottom)+1.25rem)]",
          wide ? "max-w-2xl" : "max-w-lg",
        )}
      >
        <h2 className="text-[18px] font-semibold tracking-[-0.01em]">{title}</h2>
        <div className="mt-4">{children}</div>
      </div>
    </div>,
    document.body,
  );
}

export function CodeBox({ text, label }: { text: string; label?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="overflow-hidden rounded-lg border border-border bg-bg">
      {label && <div className="border-b border-border px-3 py-1.5 text-[12px] text-muted">{label}</div>}
      <div className="flex items-start gap-2 p-3">
        <code className="min-w-0 flex-1 break-all text-[13px] leading-relaxed text-fg">{text}</code>
        <button
          className="shrink-0 rounded-md border border-border bg-surface-2 px-2 py-1 text-[12px] text-fg-soft hover:bg-surface-3"
          onClick={() => {
            void navigator.clipboard.writeText(text);
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          }}
        >
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
    </div>
  );
}

export function Spinner({ className }: { className?: string }) {
  return <span className={clsx("inline-block size-4 animate-spin rounded-full border-2 border-current border-t-transparent", className)} aria-hidden />;
}

export function Empty({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="rounded-xl border border-dashed border-border-strong bg-surface/50 px-8 py-14 text-center">
      <p className="text-[16px] font-semibold text-fg">{title}</p>
      {children && <div className="mx-auto mt-2 max-w-md text-[14.5px] leading-relaxed text-muted">{children}</div>}
      {action && <div className="mt-5 flex justify-center">{action}</div>}
    </div>
  );
}

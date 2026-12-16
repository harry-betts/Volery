import { ChevronLeft } from "lucide-react";
import type { ReactNode } from "react";
import { useNavigate } from "react-router";

/** A pushed screen's way back (phones): to where you came from, or `to` if the app opened here. */
export function BackButton({ to }: { to: string }) {
  const navigate = useNavigate();
  return (
    <button
      type="button"
      className="grid size-11 shrink-0 place-items-center rounded-full text-accent active:bg-surface-2"
      aria-label="Back"
      onClick={() => (((history.state as { idx?: number } | null)?.idx ?? 0) > 0 ? navigate(-1) : navigate(to, { replace: true }))}
    >
      <ChevronLeft className="size-7" strokeWidth={2} />
    </button>
  );
}

/** The top bar of a pushed screen on a phone: Back, the title, and room for a few buttons. */
export function ScreenBar({ back, title, subtitle, children }: { back: string; title: ReactNode; subtitle?: ReactNode; children?: ReactNode }) {
  return (
    <header className="flex h-14 shrink-0 items-center gap-1 border-b border-border bg-surface pl-0.5 pr-1.5">
      <BackButton to={back} />
      <div className="min-w-0 flex-1 pl-1">
        <h1 className="truncate text-[16px] font-semibold">{title}</h1>
        {subtitle && <p className="truncate text-[12.5px] text-muted">{subtitle}</p>}
      </div>
      {children}
    </header>
  );
}

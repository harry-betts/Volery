// The frame of the screens before you're signed in (server address, create, link, recover).
// A centred card on wider screens; on a phone a full screen with Back at the top and the
// main button at the bottom, above the keyboard.

import clsx from "clsx";
import { Bird, ChevronLeft } from "lucide-react";
import type { ReactNode } from "react";
import { usePhone } from "../lib/ios";
import { Button } from "./ui";

export function Logo({ big }: { big?: boolean }) {
  return (
    <div className={clsx("flex", big ? "flex-col items-start gap-4" : "items-center gap-2.5")}>
      <div className={clsx("grid place-items-center bg-accent text-accent-fg", big ? "size-16 rounded-[18px]" : "size-9 rounded-xl")}>
        <Bird className={big ? "size-8" : "size-5"} strokeWidth={2.2} />
      </div>
      {!big && <span className="text-[19px] font-semibold tracking-[-0.01em]">Volery</span>}
    </div>
  );
}

/** Bigger buttons and fields on a phone. */
export const authButton = "phone:h-[52px] phone:rounded-xl phone:text-[16px]";
export const authInput = "phone:h-12 phone:rounded-xl phone:px-4";

export function AuthShell({
  children,
  footer,
  onBack,
  logo = true,
}: {
  children: ReactNode;
  /** The main button(s): pinned to the bottom on a phone. */
  footer?: ReactNode;
  onBack?: () => void;
  logo?: boolean;
}) {
  const phone = usePhone();
  if (phone)
    return (
      <div className="flex h-dvh flex-col bg-bg pl-[env(safe-area-inset-left)] pr-[env(safe-area-inset-right)]">
        <div className="shrink-0 pt-[env(safe-area-inset-top)]">
          <div className="flex h-12 items-center px-1.5">
            {onBack && (
              <button type="button" onClick={onBack} className="flex h-11 items-center gap-0.5 rounded-full pl-1 pr-3 text-[16px] text-accent active:bg-surface-2">
                <ChevronLeft className="size-6" strokeWidth={2.2} /> Back
              </button>
            )}
          </div>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-6 pb-6 pt-2">{children}</div>
        {footer && <div className="flex shrink-0 flex-col gap-2.5 px-6 pb-[calc(env(safe-area-inset-bottom)+1rem)] pt-3 [html[data-keyboard]_&]:pb-3">{footer}</div>}
      </div>
    );
  return (
    <div className="grid min-h-dvh place-items-center bg-bg px-4 py-10 shell:h-dvh shell:overflow-y-auto shell:pt-[calc(env(safe-area-inset-top)+1.5rem)]">
      <div className="w-full max-w-[520px]">
        {logo && (
          <div className="mb-8">
            <Logo />
          </div>
        )}
        {children}
        {(footer || onBack) && (
          <div className="mt-6 flex gap-2">
            {onBack && (
              <Button type="button" onClick={onBack}>
                Back
              </Button>
            )}
            <div className="flex flex-1 flex-col gap-2">{footer}</div>
          </div>
        )}
      </div>
    </div>
  );
}

export function AuthTitle({ children, sub }: { children: ReactNode; sub?: ReactNode }) {
  return (
    <>
      <h1 className="text-[24px] font-semibold tracking-[-0.015em] phone:text-[28px] phone:leading-tight">{children}</h1>
      {sub && <p className="mt-2 text-[15px] leading-relaxed text-muted phone:text-[16px]">{sub}</p>}
    </>
  );
}

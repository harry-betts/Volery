// "Read-only": the agent can look around but the device denies anything that
// would change something (edits, commands, deletes, moves).

import clsx from "clsx";
import { Eye } from "lucide-react";

/** `unavailable`: why it can't be turned on here (a device too old to enforce it). */
export function ReadOnlyToggle({ on, onChange, row, unavailable }: { on: boolean; onChange: (on: boolean) => void; row?: boolean; unavailable?: string }) {
  return (
    <label className={clsx("flex items-center gap-3", unavailable ? "opacity-60" : "cursor-pointer", row ? "min-h-[56px] border-t border-border px-4" : "mt-4")}>
      <Eye className={clsx("size-4 shrink-0", on ? "text-accent" : "text-muted")} />
      <span className="min-w-0 flex-1">
        <span className={clsx("block font-medium", row ? "text-[15.5px]" : "text-[14px]")}>Read-only</span>
        <span className={clsx("block text-muted", row ? "text-[13.5px]" : "text-[12.5px]")}>{unavailable ?? "The agent can look around but can't change anything."}</span>
      </span>
      <button
        type="button"
        role="switch"
        aria-checked={on}
        aria-label="Read-only"
        // It can always be switched off.
        disabled={!!unavailable && !on}
        onClick={(e) => {
          e.preventDefault();
          onChange(!on);
        }}
        className={clsx("relative h-6 w-10 shrink-0 rounded-full transition-colors", on ? "bg-accent" : "bg-surface-3")}
      >
        <span className={clsx("absolute top-0.5 size-5 rounded-full bg-white shadow transition-[left]", on ? "left-[18px]" : "left-0.5")} />
      </button>
    </label>
  );
}

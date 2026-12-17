// A few example requests to start from: a click puts one in the message box.

export function Suggestions({ items, onPick }: { items: string[]; onPick: (text: string) => void }) {
  return (
    <div className="flex flex-wrap justify-center gap-2 phone:justify-start phone:px-1">
      {items.map((t) => (
        <button
          key={t}
          type="button"
          onClick={() => onPick(t)}
          className="rounded-full border border-border bg-surface px-3.5 py-1.5 text-left text-[13.5px] text-fg-soft transition-colors hover:border-border-strong hover:text-fg phone:py-2 phone:text-[14px]"
        >
          {t}
        </button>
      ))}
    </div>
  );
}

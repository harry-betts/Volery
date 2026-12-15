// Which side panels this browser keeps collapsed, remembered between visits.

import { useCallback, useEffect, useState } from "react";

const KEY = "volery-collapsed";
const EVENT = "volery-collapsed";

function read(): Record<string, boolean> {
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, boolean>;
  } catch {
    return {};
  }
}

/** `[collapsed, toggle, set]` for the panel `name`; every user of the same name stays in step. */
export function useCollapsed(name: string): [boolean, () => void, (v: boolean) => void] {
  const [collapsed, setCollapsed] = useState(() => read()[name] ?? false);
  useEffect(() => {
    const sync = () => setCollapsed(read()[name] ?? false);
    window.addEventListener(EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, [name]);
  const set = useCallback(
    (v: boolean) => {
      const all = read();
      if (v) all[name] = true;
      else delete all[name];
      localStorage.setItem(KEY, JSON.stringify(all));
      window.dispatchEvent(new Event(EVENT));
    },
    [name],
  );
  const toggle = useCallback(() => set(!(read()[name] ?? false)), [name, set]);
  return [collapsed, toggle, set];
}

/** Whether the window is at least `px` wide, following resizes. */
export function useMinWidth(px: number): boolean {
  const query = `(min-width: ${px}px)`;
  const [m, setM] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const mq = window.matchMedia(query);
    const on = () => setM(mq.matches);
    on();
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [query]);
  return m;
}

// Terminal colours in command output (SGR escape codes) as styled runs.
// Everything else that starts with ESC is dropped.

export type Run = { text: string; fg?: number; bold?: boolean; dim?: boolean; italic?: boolean; underline?: boolean };

// eslint-disable-next-line no-control-regex
const ESC = /\u001b\[([0-9;]*)([A-Za-z])|\u001b\][^\u0007\u001b]*(?:\u0007|\u001b\\)|\u001b[()][A-Za-z0-9]|\u001b[=>78]/g;

/** Whether `s` contains escape codes worth parsing. */
export const hasAnsi = (s: string) => s.includes("\u001b");

export function parseAnsi(s: string): Run[] {
  const out: Run[] = [];
  let cur: Omit<Run, "text"> = {};
  let at = 0;
  const push = (text: string) => text && out.push({ text, ...cur });
  for (const m of s.matchAll(ESC)) {
    push(s.slice(at, m.index));
    at = m.index! + m[0].length;
    if (m[2] !== "m") continue;
    const codes = (m[1] || "0").split(";").map(Number);
    for (let i = 0; i < codes.length; i++) {
      const c = codes[i];
      if (c === 0) cur = {};
      else if (c === 1) cur = { ...cur, bold: true };
      else if (c === 2) cur = { ...cur, dim: true };
      else if (c === 3) cur = { ...cur, italic: true };
      else if (c === 4) cur = { ...cur, underline: true };
      else if (c === 22) cur = { ...cur, bold: false, dim: false };
      else if (c === 23) cur = { ...cur, italic: false };
      else if (c === 24) cur = { ...cur, underline: false };
      else if (c >= 30 && c <= 37) cur = { ...cur, fg: c - 30 };
      else if (c >= 90 && c <= 97) cur = { ...cur, fg: c - 90 + 8 };
      else if (c === 39) cur = { ...cur, fg: undefined };
      else if (c === 38 || c === 48) {
        // 256-colour (5;n) and true colour (2;r;g;b): the basic 16 are kept, the rest shown plain.
        if (codes[i + 1] === 5) {
          if (c === 38 && codes[i + 2] < 16) cur = { ...cur, fg: codes[i + 2] };
          i += 2;
        } else if (codes[i + 1] === 2) i += 4;
      }
    }
  }
  push(s.slice(at));
  return out;
}

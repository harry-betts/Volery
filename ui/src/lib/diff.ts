// Line diff (longest common subsequence). Agents send whole old/new file
// texts; this shows what actually changed, with a little context.

export type DiffLine = { kind: "same" | "add" | "del"; text: string; oldNo?: number; newNo?: number } | { kind: "gap"; hidden: number };

const MAX_CELLS = 4_000_000; // beyond this, fall back to a plain before/after

export function lineDiff(oldText: string | null, newText: string, context = 3): DiffLine[] {
  const a = oldText ? oldText.split("\n") : [];
  const b = newText.split("\n");
  if (a.length * b.length > MAX_CELLS) {
    return [...a.map((text, i) => ({ kind: "del" as const, text, oldNo: i + 1 })), ...b.map((text, i) => ({ kind: "add" as const, text, newNo: i + 1 }))];
  }
  // dp[i][j] = LCS length of a[i..], b[j..]
  const n = a.length;
  const m = b.length;
  const dp: Uint32Array[] = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);

  const all: Exclude<DiffLine, { kind: "gap" }>[] = [];
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[i] === b[j]) {
      all.push({ kind: "same", text: a[i], oldNo: i + 1, newNo: j + 1 });
      i++;
      j++;
    } else if (j < m && (i >= n || dp[i][j + 1] >= dp[i + 1][j])) {
      all.push({ kind: "add", text: b[j], newNo: j + 1 });
      j++;
    } else {
      all.push({ kind: "del", text: a[i], oldNo: i + 1 });
      i++;
    }
  }

  // Keep changed lines plus `context` lines around them; collapse the rest.
  const keep = all.map((l) => l.kind !== "same");
  const near = keep.map((_, k) => {
    for (let d = -context; d <= context; d++) if (keep[k + d]) return true;
    return false;
  });
  const out: DiffLine[] = [];
  let hidden = 0;
  all.forEach((l, k) => {
    if (near[k]) {
      if (hidden) out.push({ kind: "gap", hidden });
      hidden = 0;
      out.push(l);
    } else hidden++;
  });
  if (hidden) out.push({ kind: "gap", hidden });
  return out;
}

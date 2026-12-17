// Tools that talk to a device over the encrypted RPC channel: a folder picker
// for new chats and a view of a coding session's uncommitted changes.

import clsx from "clsx";
import { ChevronLeft, Folder, FolderGit2, GitBranch, Home, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { type DirListing, type GitDiff, type GitStatus, core } from "../core";
import { Button, Modal, Spinner } from "./ui";

export function FolderPicker({ device, start, onPick, onClose }: { device: string; start: string; onPick: (path: string) => void; onClose: () => void }) {
  const [listing, setListing] = useState<DirListing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  // Only the latest request counts (clicks can be faster than the device).
  const seq = useRef(0);
  const shown = useRef(false);

  const open = useCallback(
    (path: string, fallback = false) => {
      const n = ++seq.current;
      setLoading(true);
      core
        .rpc(device, "fs.list", { path })
        .then(
          (r) => {
            if (n !== seq.current) return;
            shown.current = true;
            setListing(r as DirListing);
            if (!fallback) setError(null);
          },
          (e) => {
            if (n !== seq.current) return;
            const msg = e instanceof Error ? e.message : String(e);
            // Nothing to show yet (e.g. a mistyped folder): start from the home folder instead.
            if (path && !fallback) {
              setError(`Couldn't open ${path}: ${msg}`);
              if (!shown.current) open("", true);
            } else setError(msg);
          },
        )
        .finally(() => n === seq.current && setLoading(false));
    },
    [device],
  );
  useEffect(() => open(start.trim()), [open, start]);

  return (
    <Modal title="Choose a folder" onClose={onClose}>
      {error && <p className="mb-3 text-[13.5px] text-danger">{error}</p>}
      {!listing && loading && (
        <div className="flex justify-center py-8">
          <Spinner />
        </div>
      )}
      {listing && (
        <>
          <div className="mb-2 flex items-center gap-2">
            <Button size="sm" variant="ghost" disabled={!listing.parent} onClick={() => listing.parent && open(listing.parent)} title="Up one folder" aria-label="Up one folder">
              <ChevronLeft className="size-4" />
            </Button>
            <Button size="sm" variant="ghost" onClick={() => open("")} title="Home folder" aria-label="Home folder">
              <Home className="size-4" />
            </Button>
            <code className="min-w-0 flex-1 truncate text-[13px] text-fg-soft">{listing.path}</code>
            {loading && <Spinner className="size-3.5" />}
            {listing.git && (
              <span className="flex items-center gap-1 text-[12.5px] text-muted">
                <FolderGit2 className="size-3.5" /> git
              </span>
            )}
          </div>
          <div className="max-h-[50vh] overflow-y-auto rounded-lg border border-border">
            {listing.entries.filter((e) => e.dir).length === 0 && <p className="px-3 py-3 text-[13.5px] text-muted">No folders here.</p>}
            {listing.entries
              .filter((e) => e.dir)
              .map((e) => (
                <button
                  key={e.name}
                  type="button"
                  className="flex w-full items-center gap-2 border-b border-border px-3 py-2 text-left text-[14px] last:border-b-0 hover:bg-surface-2"
                  onClick={() => open(`${listing.path.replace(/\/$/, "")}/${e.name}`)}
                >
                  <Folder className="size-4 shrink-0 text-muted" />
                  <span className="truncate">{e.name}</span>
                </button>
              ))}
          </div>
          {listing.truncated && <p className="mt-2 text-[12.5px] text-muted">Showing the first 500 entries.</p>}
        </>
      )}
      <div className="mt-4 flex justify-end gap-2">
        <Button variant="ghost" onClick={onClose}>
          Cancel
        </Button>
        {!listing && !loading && (
          <Button onClick={() => open("")}>
            <Home className="size-4" /> Home folder
          </Button>
        )}
        <Button variant="primary" disabled={!listing || loading} onClick={() => listing && onPick(listing.path)}>
          Use this folder
        </Button>
      </div>
    </Modal>
  );
}

/** Splits a unified diff into per-file sections. */
function parseDiff(diff: string): { file: string; lines: string[] }[] {
  const out: { file: string; lines: string[] }[] = [];
  let inHunk = false;
  for (const line of diff.split("\n")) {
    if (line.startsWith("diff --git ")) {
      inHunk = false;
      const m = / b\/(.*)$/.exec(line);
      out.push({ file: m?.[1] ?? line.slice(11), lines: [] });
    } else if (out.length && (inHunk || !/^(index |--- |\+\+\+ |new file mode|deleted file mode|similarity index|rename (from|to) )/.test(line))) {
      if (line.startsWith("@@")) inHunk = true;
      out[out.length - 1].lines.push(line);
    }
  }
  return out;
}

export function ChangesPanel({ device, cwd, onClose }: { device: string; cwd: string; onClose: () => void }) {
  const [status, setStatus] = useState<GitStatus | null>(null);
  const [diff, setDiff] = useState<GitDiff | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(() => {
    setBusy(true);
    setError(null);
    Promise.all([core.rpc(device, "git.status", { cwd }), core.rpc(device, "git.diff", { cwd })])
      .then(([s, d]) => {
        setStatus(s as GitStatus);
        setDiff(d as GitDiff);
      })
      .catch((e) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setBusy(false));
  }, [device, cwd]);
  useEffect(refresh, [refresh]);

  const files = diff ? parseDiff(diff.diff) : [];
  return (
    <Modal title="Uncommitted changes" onClose={onClose} wide>
      <div className="mb-3 flex items-center gap-3 text-[13.5px] text-muted">
        <code className="min-w-0 flex-1 truncate">{cwd}</code>
        {status?.branch && (
          <span className="flex shrink-0 items-center gap-1">
            <GitBranch className="size-3.5" /> {status.branch.split("...")[0]}
          </span>
        )}
        <Button size="sm" variant="ghost" disabled={busy} onClick={refresh} title="Refresh">
          <RefreshCw className={clsx("size-4", busy && "animate-spin")} />
        </Button>
      </div>
      {error && <p className="text-[13.5px] text-danger">{error}</p>}
      {busy && !diff && (
        <div className="flex justify-center py-8">
          <Spinner />
        </div>
      )}
      {diff && files.length === 0 && <p className="py-6 text-center text-[14px] text-muted">No uncommitted changes in this folder.</p>}
      <div className="flex max-h-[65vh] flex-col gap-4 overflow-y-auto">
        {files.map((f) => (
          <div key={f.file} className="shrink-0 overflow-hidden rounded-lg border border-border">
            <div className="border-b border-border bg-surface-2 px-3 py-1.5 font-mono text-[12.5px] text-fg-soft">{f.file}</div>
            <pre className="overflow-x-auto text-[12.5px] leading-[1.55]">
              {f.lines.map((l, i) => (
                <div
                  key={i}
                  className={clsx(
                    "px-3",
                    l.startsWith("+") && "bg-ok/10 text-fg",
                    l.startsWith("-") && "bg-danger/10 text-fg",
                    l.startsWith("@@") && "bg-surface-2 text-muted",
                    !/^[+\-@]/.test(l) && "text-fg-soft",
                  )}
                >
                  {l || " "}
                </div>
              ))}
            </pre>
          </div>
        ))}
        {diff?.truncated && <p className="text-[12.5px] text-muted">Only the first 1 MB is shown.</p>}
      </div>
    </Modal>
  );
}

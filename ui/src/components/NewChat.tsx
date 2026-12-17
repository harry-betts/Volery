// "New chat" from anywhere: straight to the device if there's only one, otherwise
// all devices (a task) or one of them.

import clsx from "clsx";
import { ChevronRight, Layers } from "lucide-react";
import { type ReactNode, useCallback, useState } from "react";
import { useNavigate } from "react-router";
import { newChatPath } from "../lib/ios";
import { getState, liveDevices, useStore } from "../lib/store";
import { Modal, StatusDot } from "./ui";

function DevicePicker({ onClose }: { onClose: () => void }) {
  const devices = useStore(liveDevices);
  const online = useStore((s) => s.online);
  const info = useStore((s) => s.info);
  const navigate = useNavigate();
  // Online devices first; a message to an offline one waits for it.
  const sorted = [...devices].sort((a, b) => Number(online.has(b.id)) - Number(online.has(a.id)));
  const go = (to: string) => {
    onClose();
    navigate(to);
  };
  return (
    <Modal title="Ask…" onClose={onClose}>
      <div className="-mx-2 flex flex-col">
        {sorted.length > 1 && (
          <button
            type="button"
            onClick={() => go("/tasks/new")}
            className="mb-1 flex min-h-14 items-center gap-3 rounded-xl border-b border-border px-3 py-2.5 text-left transition-colors hover:bg-surface-2 active:bg-surface-3"
          >
            <Layers className="size-[18px] shrink-0 text-accent" />
            <div className="min-w-0 flex-1">
              <div className="truncate text-[15.5px] font-medium">All devices</div>
              <div className="truncate text-[13px] text-muted">An agent plans it and works on each one. Untick any you want left out.</div>
            </div>
            <ChevronRight className="size-4 shrink-0 text-muted" />
          </button>
        )}
        {sorted.map((d) => {
          const agents = (info[d.id]?.agents ?? []).filter((a) => a.id !== "volery-orchestrator").map((a) => a.name);
          const on = online.has(d.id);
          return (
            <button
              key={d.id}
              type="button"
              onClick={() => go(newChatPath(d.id))}
              className="flex min-h-14 items-center gap-3 rounded-xl px-3 py-2.5 text-left transition-colors hover:bg-surface-2 active:bg-surface-3"
            >
              <StatusDot online={on} />
              <div className="min-w-0 flex-1">
                <div className={clsx("truncate text-[15.5px] font-medium", !on && "text-fg-soft")}>{d.name}</div>
                <div className="truncate text-[13px] text-muted">{on ? agents.join(", ") || "No agents found" : "Offline · your message will wait for it"}</div>
              </div>
              <ChevronRight className="size-4 shrink-0 text-muted" />
            </button>
          );
        })}
      </div>
    </Modal>
  );
}

/** `[open, dialog]`: call `open` to start a new chat; render `dialog` somewhere. */
export function useNewChat(): [() => void, ReactNode] {
  const [picking, setPicking] = useState(false);
  const navigate = useNavigate();
  const open = useCallback(() => {
    const devices = liveDevices(getState());
    if (devices.length === 0) navigate("/devices");
    else if (devices.length === 1) navigate(newChatPath(devices[0].id));
    else setPicking(true);
  }, [navigate]);
  return [open, picking ? <DevicePicker onClose={() => setPicking(false)} /> : null];
}

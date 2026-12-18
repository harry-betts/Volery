/** Starts an error message when this browser's own storage (its keys) can't be opened. */
export const STORAGE_UNREADABLE = "Local storage unreadable:";

// Shared between the UI thread and the core worker.

import type { DevicePolicy } from "../generated/DevicePolicy";
import type { Payload } from "../generated/Payload";
import type { TaskSpec } from "../generated/TaskSpec";

export interface EndpointView {
  id: string;
  role: "client" | "device" | "recovery";
  name: string;
  admin: boolean;
  orchestratorHost: boolean;
  revoked: boolean;
  addedAt: number;
  safetyCode: string;
  isMe: boolean;
}

export interface RosterView {
  version: number;
  account: string;
  endpoints: EndpointView[];
  /** This browser may add and remove devices and browsers. */
  iAmAdmin: boolean;
  /** False while another browser rotated the account keys and ours are pending. */
  keysCurrent: boolean;
  /** The account predates sealing its recovery backup to the recovery key: until
   * `upgradeRecovery` runs, a removed browser could still read the backup. */
  recoveryUpgradeNeeded: boolean;
}

export interface CoreEvent {
  /** Stored session envelopes are "session"; "live" are streaming updates (not stored). */
  kind: "session" | "live" | "slot" | "direct" | "rpc_reply" | "keyring" | "unknown_session";
  session: string | null;
  /** Server index of a stored session envelope (0 = its opening message). */
  index: number | null;
  slot: string | null;
  envelopeId: string;
  from: string;
  fromRole: "client" | "device" | "recovery";
  device: string | null;
  isOpen: boolean;
  mine: boolean;
  /** Shown locally by this tab (our own sends: they aren't echoed back to us). */
  local?: boolean;
  /** Our own message, still on its way to the server: a "sent" or "send-failed"
   * event with this `envelopeId` follows. */
  pending?: boolean;
  /** Sender's clock, Unix ms. */
  ts: number;
  payload: Payload;
}

/** One row of the server's session index. */
export interface SessionMeta {
  session: string;
  device: string | null;
  created: number;
  updated: number;
  count: number;
}

export interface EnrolPending {
  token: string;
  endpoint: string;
  sigPk: Uint8Array;
  kemPk: Uint8Array;
  mac: Uint8Array;
  infoCt: Uint8Array;
}

export type ConnectionState = "connecting" | "syncing" | "online" | "offline";

export type WorkerEvent =
  | { type: "connection"; state: ConnectionState; error?: string }
  | { type: "roster"; roster: RosterView }
  | { type: "presence"; endpoint: string; online: boolean }
  | { type: "presence-all"; online: string[] }
  | { type: "envelope"; ev: CoreEvent }
  | { type: "sessions"; metas: SessionMeta[]; more: boolean }
  | { type: "history"; session: string; oldest: number; count: number }
  | ({ type: "enrol-pending" } & EnrolPending)
  | { type: "linked"; accountId: string; endpointId: string; safetyCode: string }
  | { type: "removed" }
  /** This browser was signed out in another tab. */
  | { type: "signed-out" }
  /** An own message shown with `pending` reached the server at `index`. */
  | { type: "sent"; session: string; envelopeId: string; index: number }
  /** An own message shown with `pending` didn't reach the server. `open`: it
   * was the chat's opening message, so the chat doesn't exist. */
  | { type: "send-failed"; session: string; envelopeId: string; open: boolean; error: string }
  /** The code from `linkStart` expired before another browser approved it. */
  | { type: "link-expired" }
  /** The core worker couldn't start or stopped (sent by the UI-side wrapper). */
  | { type: "fatal"; message: string }
  | { type: "warning"; message: string };

export interface Me {
  accountId: string;
  endpointId: string;
  safetyCode: string;
}

export type StartResult = ({ phase: "member" } & Me) | { phase: "setup"; serverName?: string; signup?: string; hasAccounts?: boolean; error?: string; notice?: string };

export interface OpenSessionArgs {
  device: string;
  agent: string;
  cwd: string;
  title?: string | null;
  prompt: string;
  task?: TaskSpec | null;
  /** Work in a new git worktree of the repository at `cwd` on `branch`, or an existing workspace. */
  workspace?: { id: string; branch: string; base?: string | null } | null;
  /** Mode and model to set before the first message. */
  start?: { mode?: string | null; config: [string, string | boolean][] } | null;
  /** The agent may look but not change anything. */
  readOnly?: boolean;
}

export interface DirEntry {
  name: string;
  dir: boolean;
}
export interface DirListing {
  path: string;
  parent: string | null;
  git: boolean;
  truncated: boolean;
  entries: DirEntry[];
}
export interface GitStatus {
  branch: string | null;
  files: { status: string; path: string }[];
}
export interface GitDiff {
  diff: string;
  truncated: boolean;
}

export interface PushSubscriptionKeys {
  endpoint: string;
  p256dh: string;
  auth: string;
}

export interface RpcMethods {
  start(server: string): Promise<StartResult>;
  createAccount(name: string, signupToken?: string): Promise<Me & { recoveryKit: string }>;
  recover(kit: string, name: string): Promise<Me>;
  linkStart(): Promise<{ code: string; safetyCode: string }>;
  /** Checks a link code against the browser asking to join and returns that browser's safety code. */
  linkInspect(code: string): Promise<{ safetyCode: string }>;
  linkApprove(code: string, name: string, admin: boolean): Promise<{ ok: true }>;
  createEnrolToken(): Promise<{ token: string; code: string; expiresAt: number }>;
  verifyEnrolment(p: EnrolPending): Promise<{ hostname: string; os: string; safetyCode: string }>;
  approveDevice(p: EnrolPending, name: string): Promise<{ ok: true }>;
  /** `orchestrator`: `name` is "on" or "off" (can this device host tasks). */
  rosterEdit(op: "rename" | "revoke" | "orchestrator" | "admin", endpoint: string, name?: string): Promise<{ ok: true }>;
  /** Seals the recovery backup to the recovery key (accounts with `recoveryUpgradeNeeded`). */
  upgradeRecovery(kit: string): Promise<{ ok: true }>;
  /** The device notes kept (encrypted) in this browser: JSON, or "" if none. */
  readNotes(): Promise<{ json: string }>;
  writeNotes(json: string): Promise<{ ok: true }>;
  /** Step 1 of replacing the recovery key: checks `oldKit` and returns the new one to show. Nothing is sent yet. */
  prepareNewRecoveryKey(oldKit: string): Promise<{ kit: string }>;
  /** Step 2, once the new key is saved: retires the old one, rotates the account keys, moves the backup. */
  publishNewRecoveryKey(): Promise<{ ok: true }>;
  /** Drops what `prepareNewRecoveryKey` made, if it wasn't published. */
  cancelNewRecoveryKey(): Promise<{ ok: true }>;
  /** Rejects, with the reason, unless `kit` is this account's recovery key. */
  checkRecoveryKit(kit: string): Promise<{ ok: true }>;
  /** Loads the next page of the session index (older than what's loaded). */
  moreSessions(): Promise<{ ok: true }>;
  /** Loads a session's latest records, or the page before `before`. */
  loadHistory(session: string, before?: number): Promise<{ ok: true }>;
  openSession(p: OpenSessionArgs): Promise<{ session: string }>;
  sendInSession(session: string, payload: Payload): Promise<{ ok: true }>;
  deleteSession(session: string): Promise<{ ok: true }>;
  getSettings(): Promise<{ retentionDays: number }>;
  publishNotes(notes: { device: string; text: string; at: number }[]): Promise<{ ok: true }>;
  /** The server's VAPID key, or null if it doesn't offer push (waits until connected). */
  pushKey(): Promise<string | null>;
  /** The server's version, or null until it has been reached. */
  serverVersion(): Promise<string | null>;
  /** Deletes local storage that can't be opened (keys included), to start over. */
  resetStorage(): Promise<{ ok: true }>;
  /** The release signing key the server publishes (hex), if any. */
  serverReleaseKey(): Promise<string | null>;
  /** Hand this browser's push subscription to its devices (null: stop). */
  pushSubscribed(sub: PushSubscriptionKeys | null): Promise<{ ok: true }>;
  /** Re-sends the browser's current push subscription if it differs from the
   * one the devices have (the browser rotated it), or stops if it's gone. */
  pushCheck(sub: PushSubscriptionKeys | null): Promise<{ ok: true }>;
  /** Stops waiting for approval of a `linkStart` code. */
  linkCancel(): Promise<{ ok: true }>;
  /** The page became visible or the network came back: check the connection now. */
  wake(): Promise<{ ok: true }>;
  setRetention(days: number): Promise<{ ok: true }>;
  sendPolicy(device: string, policy: DevicePolicy): Promise<{ ok: true }>;
  /** Encrypted request to a device: `fs.list`, `git.status`, `git.diff`, `agents.list`. */
  rpc(device: string, method: string, params?: unknown, timeoutMs?: number): Promise<unknown>;
  forgetBrowser(): Promise<{ ok: true }>;
}

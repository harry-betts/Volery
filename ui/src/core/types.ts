// Shared between the UI thread and the core worker.

import type { DevicePolicy } from "../generated/DevicePolicy";
import type { Payload } from "../generated/Payload";
import type { TaskSpec } from "../generated/TaskSpec";

export interface EndpointView {
  id: string;
  role: "client" | "device";
  name: string;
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
}

export interface CoreEvent {
  kind: "session" | "direct";
  session: string | null;
  envelopeId: string;
  from: string;
  fromRole: "client" | "device";
  device: string | null;
  isOpen: boolean;
  mine: boolean;
  /** Sender's clock, Unix ms. */
  ts: number;
  payload: Payload;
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
  | { type: "envelope"; cursor: number; ev: CoreEvent }
  | ({ type: "enrol-pending" } & EnrolPending)
  | { type: "linked"; accountId: string; endpointId: string; safetyCode: string }
  | { type: "removed" }
  | { type: "warning"; message: string };

export interface Me {
  accountId: string;
  endpointId: string;
  safetyCode: string;
}

export type StartResult =
  | ({ phase: "member" } & Me)
  | { phase: "setup"; serverName?: string; signup?: string; hasAccounts?: boolean; error?: string };

export interface SelfTestResult {
  suite: number;
  kem: string;
  signature: string;
  aead: string;
  passed: boolean;
  checks: [string, boolean][];
}

export interface OpenSessionArgs {
  device: string;
  agent: string;
  cwd: string;
  title?: string | null;
  prompt: string;
  task?: TaskSpec | null;
}

export interface RpcMethods {
  start(server: string): Promise<StartResult>;
  createAccount(name: string, signupToken?: string): Promise<Me & { recoveryKit: string }>;
  recover(kit: string, name: string): Promise<Me>;
  linkStart(): Promise<{ code: string; safetyCode: string }>;
  linkApprove(code: string, name: string): Promise<{ ok: true }>;
  createEnrolToken(): Promise<{ token: string; code: string; expiresAt: number }>;
  verifyEnrolment(p: EnrolPending): Promise<{ hostname: string; os: string; safetyCode: string }>;
  approveDevice(p: EnrolPending, name: string): Promise<{ ok: true }>;
  rosterEdit(op: "rename" | "revoke" | "orchestrator", endpoint: string, name?: string): Promise<{ ok: true }>;
  openSession(p: OpenSessionArgs): Promise<{ session: string }>;
  sendInSession(session: string, payload: Payload): Promise<{ ok: true }>;
  sendPolicy(device: string, policy: DevicePolicy): Promise<{ ok: true }>;
  selfTest(): Promise<{ value: SelfTestResult; ms: number }>;
  forgetBrowser(): Promise<{ ok: true }>;
}

// The agent and settings the last chat on each device was started with, so a new one starts the same way.

/** What was changed from the agent's defaults. */
export type AgentPicks = { picked: Record<string, string>; mode: string };
type Prefs = { agent: string; byAgent: Record<string, AgentPicks> };

const key = (device: string) => `volery-new-chat:${device}`;

export function loadNewChatPrefs(device: string): Prefs {
  try {
    const p = JSON.parse(localStorage.getItem(key(device)) ?? "null") as Partial<Prefs> | null;
    return { agent: typeof p?.agent === "string" ? p.agent : "", byAgent: p?.byAgent && typeof p.byAgent === "object" ? p.byAgent : {} };
  } catch {
    return { agent: "", byAgent: {} };
  }
}

export function saveNewChatPrefs(device: string, agent: string, picks: AgentPicks) {
  const prev = loadNewChatPrefs(device);
  try {
    localStorage.setItem(key(device), JSON.stringify({ agent, byAgent: { ...prev.byAgent, [agent]: picks } }));
  } catch {
    // Storage is full or blocked: the chat still starts.
  }
}

// How agent settings (ACP modes and config options) are named in the UI.
// Agents often offer a bare "Default" choice; we never show that on its own:
// either it's an alias for another choice (hidden; the real one is marked
// "(default)"), or we name what it does and mark it "(default)".

export type RawChoice = { id: string; name: string; description?: string | null };

const ALIAS = /^default\b/i;

/** Rename settings whose agent-given name is vague or clashes with ours. */
export function optionName(id: string, name: string, agent?: string) {
  if (id === "agent" || name === "Agent") return agent === "claude-code" ? "Run as" : "Sub-agent";
  return name;
}

/** "claude-council:council-advisor" → "council-advisor (claude-council)" */
function tidy(name: string) {
  const m = /^([\w.-]+):([\w.-]+)$/.exec(name);
  return m ? `${m[2]} (${m[1]})` : name;
}

function aliasTarget(c: RawChoice, all: RawChoice[]) {
  const d = c.description?.trim();
  return d ? all.find((x) => x !== c && x.name === d) : undefined;
}

/**
 * The choices to show, with display labels. `def` is the agent's own default
 * (when known); `current` is kept visible even if it's an alias.
 */
export function labelChoices(all: RawChoice[], def?: string | null, current?: string | null): { id: string; label: string; description?: string | null }[] {
  const out: { id: string; label: string; description?: string | null }[] = [];
  for (const c of all) {
    const alias = ALIAS.test(c.name);
    if (alias) {
      const target = aliasTarget(c, all);
      // An alias for a real choice: show the real one instead…
      if (target && c.id !== current) continue;
      // …unless it's what's selected right now.
      const what = target ? target.name : describe(c);
      out.push({ id: c.id, label: `${what} (default)`, description: c.description });
      continue;
    }
    out.push({ id: c.id, label: tidy(c.name) + (c.id === def ? " (default)" : ""), description: firstLine(c.description) });
  }
  return out;
}

function describe(c: RawChoice) {
  const d = c.description?.trim();
  if (!d) return "Automatic";
  // "Standard Claude Code agent" → "Standard Claude Code agent"; long prose → first sentence.
  const first = firstLine(d) ?? d;
  return first.length > 40 ? "Automatic" : first;
}

function firstLine(d?: string | null) {
  return d ? d.split(/\n|(?<=\.)\s/)[0] : d;
}

/** Model first, then how hard it tries, then the rest. */
export function rank(o: { id: string; category?: string | null }) {
  if (o.category === "model" || o.id === "model") return 0;
  if (o.category === "thought_level" || o.id === "effort") return 1;
  if (o.id === "ultracode") return 2;
  return 3;
}

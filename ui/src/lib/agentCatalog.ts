// Mainstream AI agents that speak ACP, for "Add another agent" in device
// settings. Ids match the daemon's agent ids (crates/daemon/src/config.rs), so
// an installed agent drops out of this list once the device detects it.

export type CatalogAgent = {
  id: string;
  name: string;
  /** Who makes it. */
  vendor?: string;
  /** One command that installs it on Linux or macOS, if there is one. */
  install?: string;
  /** Where to read more (install, sign-in). */
  docs: string;
  /** One short line worth knowing before installing. */
  note?: string;
};

/** The most used first: shown straight away. */
export const POPULAR_AGENTS: CatalogAgent[] = [
  {
    id: "claude-code",
    name: "Claude Code",
    vendor: "Anthropic",
    install: "curl -fsSL https://claude.ai/install.sh | bash",
    docs: "https://github.com/agentclientprotocol/claude-agent-acp",
    note: "Also needs Node.js: Volery uses it to fetch the small adapter Claude Code needs.",
  },
  { id: "codex", name: "Codex", vendor: "OpenAI", install: "npm i -g @openai/codex", docs: "https://github.com/agentclientprotocol/codex-acp" },
  {
    id: "gemini",
    name: "Gemini CLI",
    vendor: "Google",
    install: "npm i -g @google/gemini-cli",
    docs: "https://geminicli.com/docs/cli/acp-mode/",
    note: "Needs a paid Gemini API key or Vertex AI. With a personal Google account, use Antigravity CLI instead.",
  },
  {
    id: "github-copilot",
    name: "GitHub Copilot CLI",
    vendor: "GitHub",
    install: "npm i -g @github/copilot",
    docs: "https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server",
  },
  { id: "cursor", name: "Cursor CLI", vendor: "Cursor", install: "curl https://cursor.com/install -fsS | bash", docs: "https://cursor.com/docs/cli/acp" },
  { id: "grok-build", name: "Grok Build", vendor: "xAI", install: "npm i -g @xai-official/grok", docs: "https://docs.grok.com/build/cli/headless-scripting#acp" },
  { id: "opencode", name: "OpenCode", install: "curl -fsSL https://opencode.ai/install | bash", docs: "https://opencode.ai/docs/cli/acp/" },
  {
    id: "antigravity",
    name: "Antigravity CLI",
    vendor: "Google",
    docs: "https://antigravity.google/docs/ide/extensions",
    note: "Download it from antigravity.google.",
  },
];

/** Behind "Show all". */
export const MORE_AGENTS: CatalogAgent[] = [
  {
    id: "qwen-code",
    name: "Qwen Code",
    vendor: "Alibaba",
    install: "npm i -g @qwen-code/qwen-code",
    docs: "https://qwenlm.github.io/qwen-code-docs/en/users/integration-zed/",
    note: "Needs an API key.",
  },
  { id: "auggie", name: "Auggie", vendor: "Augment Code", install: "npm i -g @augmentcode/auggie", docs: "https://docs.augmentcode.com/cli/acp" },
  { id: "kimi", name: "Kimi Code", vendor: "Moonshot AI", install: "npm i -g @moonshot-ai/kimi-code", docs: "https://moonshotai.github.io/kimi-code/en/reference/kimi-acp.html" },
  {
    id: "goose",
    name: "Goose",
    vendor: "Block",
    install: "curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh | bash",
    docs: "https://block.github.io/goose/",
  },
  { id: "kiro", name: "Kiro CLI", vendor: "Amazon", install: "curl -fsSL https://cli.kiro.dev/install | bash", docs: "https://kiro.dev/docs/cli/acp/" },
  { id: "factory-droid", name: "Droid", vendor: "Factory", install: "curl -fsSL https://app.factory.ai/cli | sh", docs: "https://docs.factory.ai/integrations/zed" },
  { id: "mistral-vibe", name: "Mistral Vibe", vendor: "Mistral AI", install: "uv tool install mistral-vibe", docs: "https://docs.mistral.ai/vibe/code/use-vibe-in-other-ides" },
  { id: "junie", name: "Junie", vendor: "JetBrains", docs: "https://junie.jetbrains.com/docs/junie-cli-acp.html", note: "Download it from junie.jetbrains.com." },
  { id: "cline", name: "Cline", install: "npm i -g cline", docs: "https://docs.cline.bot/cline-cli/acp-editor-integrations" },
  { id: "qoder", name: "Qoder CLI", install: "npm i -g @qoder-ai/qodercli", docs: "https://docs.qoder.com/cli/acp" },
  { id: "kilo", name: "Kilo Code", vendor: "Kilo", install: "npm i -g @kilocode/cli", docs: "https://kilo.ai/docs/code-with-ai/platforms/cli-reference" },
  { id: "devin", name: "Devin CLI", vendor: "Cognition", docs: "https://docs.devin.ai/cli" },
  { id: "hermes", name: "Hermes Agent", vendor: "Nous Research", docs: "https://hermes-agent.nousresearch.com/docs/user-guide/features/acp" },
  { id: "openclaw", name: "OpenClaw", docs: "https://docs.openclaw.ai/cli/acp" },
  { id: "openhands", name: "OpenHands CLI", vendor: "All Hands AI", install: "uv tool install openhands", docs: "https://docs.openhands.dev/openhands/usage/run-openhands/acp" },
];

/** Catalog agents a device doesn't have, split into the popular ones and the rest. */
export function missingAgents(installed: Iterable<string>): { popular: CatalogAgent[]; more: CatalogAgent[] } {
  const have = new Set(installed);
  return { popular: POPULAR_AGENTS.filter((a) => !have.has(a.id)), more: MORE_AGENTS.filter((a) => !have.has(a.id)) };
}

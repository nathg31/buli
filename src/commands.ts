/**
 * Slash commands. The list offered in a session comes from the Claude CLI itself (its `init`
 * event), so skills and custom commands show up too. This file only adds descriptions for the
 * well-known ones and marks the few that Buli handles itself.
 */
export interface SlashCommand {
  name: string;
  description: string;
  args?: string;
  /** Handled by Buli rather than forwarded to Claude. */
  local?: boolean;
}

const known: Record<string, Omit<SlashCommand, "name">> = {
  clear: { description: "Start Claude from a fresh context (history stays visible)", local: true },
  model: { description: "Set the model for this session", args: "[opus|opusplan|fable|sonnet|haiku]", local: true },
  plan: { description: "Plan mode: research and propose before editing", local: true },
  compact: { description: "Summarize the conversation to free up context", args: "[instructions]" },
  context: { description: "Show current context usage" },
  cost: { description: "Show token usage and cost for this session" },
  review: { description: "Review a pull request", args: "[PR]" },
  "security-review": { description: "Security review of pending changes on this branch" },
  "pr-comments": { description: "Get comments from a GitHub pull request", args: "[PR]" },
  init: { description: "Initialize a CLAUDE.md with codebase documentation" },
  memory: { description: "Edit CLAUDE.md memory files" },
  help: { description: "Show available commands" },
};

/** Commands that only make sense in Claude's own terminal UI. */
const terminalOnly = new Set(["export", "rewind", "resume", "agents", "mcp", "hooks", "permissions", "config", "login", "logout", "doctor", "vim", "terminal-setup", "statusline", "ide", "exit", "quit"]);

/** A command or skill read from the project's or the user's `.claude` folder. */
export interface CustomCommand {
  name: string;
  description?: string | null;
  args?: string | null;
  source: "project" | "user";
}

export function buildCommands(fromCli: string[] | undefined, terminal: string[] | undefined, custom: CustomCommand[] = []): SlashCommand[] {
  const skip = new Set([...(terminal ?? []), ...terminalOnly]);
  const names = new Set<string>(["clear", "model", "plan"]);
  for (const n of fromCli ?? ["compact", "context", "cost", "review", "init", "help"]) if (!skip.has(n) || known[n]?.local) names.add(n);
  // Read from disk, so they are there before the session's process starts and after it closes.
  const own = new Map(custom.map((c) => [c.name, c]));
  for (const c of custom) names.add(c.name);
  return [...names].map((name) => {
    const c = own.get(name);
    if (c && !known[name]?.local) return { name, description: `${c.description || "Run this command or skill"} (${c.source})`, args: c.args ?? undefined };
    return { name, description: known[name]?.description ?? "Run this command or skill", args: known[name]?.args, local: known[name]?.local };
  });
}

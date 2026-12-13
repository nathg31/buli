/** Shapes returned by the daemon (`buli-daemon`). Keys are camelCase versions of the SQLite columns. */
import type { SimClaim } from "./sim";
import type { CustomCommand } from "./commands";

export type Status = "running" | "review" | "idle" | "done" | "error";
export type Phase = "plan" | "design" | "build" | "review" | "summary";
export type Stage = "current" | "next" | "planned" | "shipped";
export type FamilyIcon =
  | "idea" | "megaphone" | "mobile" | "desktop" | "folder"
  | "code" | "server" | "globe" | "book" | "users" | "rocket" | "briefcase" | "palette";

export interface Project {
  id: string;
  name: string;
  org?: string | null;
  /** A small image (data URL) shown instead of the project's initial. */
  icon?: string | null;
  /** Files copied from the repository into each new worktree, one gitignore-like pattern per line. Null: the default. */
  worktreeCopy?: string | null;
}

/** What a new worktree gets when neither its space nor its project sets a list (mirrors the daemon). */
export const DEFAULT_WORKTREE_COPY = ".env*";

/** A space. `dev`: sections are releases and sessions follow the five phases. `general`: plain sessions. */
export interface Family {
  id: string;
  projectId: string;
  name: string;
  icon: FamilyIcon;
  kind: "dev" | "general";
  /** Folder name of the repository (display). */
  repo?: string | null;
  repoPath?: string | null;
  context?: string | null;
  /** Development spaces: the Sentry project whose issues feed Issues & feedback. */
  sentryProject?: string | null;
  /** Files copied into new worktrees; null: the project's list. */
  worktreeCopy?: string | null;
  /** Last Sentry sync: when it worked, whether the import limit was reached, and the last error. */
  ticketsSync?: { at: number | null; capped?: boolean | null; error?: string | null } | null;
}

/** Something a project is connected to. Tokens stay in the daemon. */
export interface Integration {
  id: string;
  projectId: string;
  kind: "sentry";
  /** `expired`: the sign-in has to be done again. */
  status: "connecting" | "connected" | "expired";
  config: {
    org: string | null;
    orgs: string[];
  };
  error: string | null;
}

export interface Section {
  id: string;
  familyId: string;
  title: string;
  stage?: Stage | null;
  date?: string | null;
}

export interface Session {
  id: string;
  sectionId: string;
  title: string;
  status: Status;
  phase: Phase | null;
  workspace: "worktree" | "local" | null;
  worktreePath: string | null;
  branch: string | null;
  base: string | null;
  pr: number | null;
  prUrl: string | null;
  unread: number;
  model: string;
  effort: string;
  /** 1 when fast mode is on for this session. */
  fast: number;
  permissionMode: string;
  error: string | null;
  repoPath: string | null;
  lastSeq: number;
  /** Follow-up conversation the agent is talking in; null = the phased conversation. */
  activeThread: string | null;
  /** "ide" for a chat opened from the IDE (not listed with the sessions). */
  surface?: string | null;
  /** "Ask AI" blocks of the manual code review: the session reviewed, and the lines asked about. */
  reviewOf?: string | null;
  anchor?: ReviewAnchor | null;
  /** IDE chats: the folder Claude works in, and the space they belong to. */
  cwd?: string | null;
  spaceId?: string;
  /** 1 while the session has no title yet (named after the first message). */
  provisional: number;
  mergedAt: number | null;
  worktreeRemovedAt: number | null;
  /** Set when the session is archived: hidden from lists, read-only, restorable. */
  archivedAt: number | null;
  parentSessionId: string | null;
  /** Place in its section's list, ascending (set by dragging; new sessions go on top). */
  position: number;
  createdAt: number;
  updatedAt: number;
}

/** Lines of a session's diff an "Ask AI" block is about. `side` says which file the numbers are in. */
export interface ReviewAnchor {
  path: string;
  side: "old" | "new";
  from: number;
  to: number;
  /** The selected lines as a diff (`+`, `-` or a space before each line), as sent to Claude. */
  text: string;
}

/** A follow-up conversation after Summary, on the same worktree. */
export interface Thread {
  id: string;
  n: number;
  title: string | null;
  createdAt: number;
  running: number | boolean;
  lastAt: number | null;
}

export const threadLabel = (t: Pick<Thread, "n" | "title">) => t.title || `Follow-up ${t.n}`;

export interface ShipStatus {
  workspace: "worktree" | "local" | null;
  branch: string | null;
  base: string | null;
  dirty: number;
  ahead: number;
  hasRemote: boolean;
  upstream: boolean;
  unpushed: number;
  pr: PrStatus | null;
  /** GitHub CLI installed and signed in. */
  gh: boolean;
  mergedAt: number | null;
  worktreeRemoved: boolean;
  mainCheckout: { branch: string | null; clean: boolean } | null;
}

/** A file handed to Claude with a message: always an absolute path it reads with its tools. */
export interface Attachment {
  path: string;
  name: string;
  kind: "file" | "folder" | "image";
  size?: number;
}

export interface JournalItem {
  sessionId: string;
  seq: number;
  ts: number;
  kind: "user" | "text" | "tool_use" | "tool_result" | "system" | "artifact" | "question" | "gate" | "permission" | "error" | "result";
  phase: Phase | null;
  /** Follow-up thread id; null for the phased conversation. */
  thread?: string | null;
  revision: number;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  payload: any;
}

export type ArtifactStatus = "draft" | "changes" | "approved";

export interface ArtifactVersion {
  v: number;
  format: "md" | "html";
  content: string;
  note: string | null;
  at: number;
}

export interface Artifact {
  id: string;
  sessionId: string;
  phase: Phase;
  kind: "intent" | "spec" | "plan" | "summary" | "design";
  group: "Screens" | "States" | "Docs" | null;
  title: string;
  status: ArtifactStatus;
  versions: ArtifactVersion[];
}

export interface Gate {
  phase: Phase;
  status: "open" | "requested" | "approved" | "changes";
  note?: string | null;
}

export interface Env {
  id: string;
  sessionId: string | null;
  spaceId: string | null;
  kind: "run" | "shell";
  label: string;
  command: string;
  cwd: string;
  resource: string | null;
  branch: string | null;
  status: "running" | "exited";
  startedAt: number;
  exitCode: number | null;
  sessionTitle: string | null;
}

export interface RunTarget {
  label: string;
  command: string;
  resource: string | null;
}

export interface AutomationRun {
  id: string;
  sessionId: string | null;
  startedAt: number;
  endedAt: number | null;
  status: "running" | "success" | "attention" | "failed";
  summary: string;
}

export interface Schedule {
  kind: "hourly" | "daily" | "weekdays" | "weekly" | "cron";
  time: string;
  day: number;
  minute: number;
  cron: string;
}

export interface Automation {
  id: string;
  familyId: string;
  name: string;
  prompt: string;
  schedule: Schedule;
  sectionId: string | null;
  workspace: "worktree" | "local" | null;
  model: string;
  notify: "always" | "attention";
  enabled: boolean;
  nextRunAt: number | null;
  runs: AutomationRun[];
}

export type AgentStatus = "unknown" | "scanning" | "not-found" | "found" | "validating" | "ready" | "error";

export interface AgentRow {
  id: string;
  binPath: string | null;
  version: string | null;
  status: AgentStatus;
  account: string | null;
  plan: string | null;
  error: string | null;
  checkedAt: number | null;
}

export interface UsageWindow {
  window: string;
  utilization: number;
  resetsAt: number | null;
  status: string | null;
  observedAt: number;
}

export interface Usage {
  windows: UsageWindow[];
  month: { tokens: number; cost: number; sessions: number; turns: number; previousCost: number };
  daily: number[];
  byProject: { name: string; share: number }[];
  byModel: { name: string; share: number }[];
}

export interface Snapshot {
  /** iOS simulators held by a session. */
  sims?: SimClaim[];
  projects: Project[];
  families: Family[];
  sections: Section[];
  sessions: Session[];
  /** "Ask AI" blocks of manual code reviews, oldest first. */
  reviewChats?: Session[];
  /** Ephemeral chats: open only while their dialog is, in no list. */
  ephemeralChats?: Session[];
  automations: Automation[];
  integrations: Integration[];
  /** What each module that is on adds, by module id. */
  modules: Record<string, unknown>;
  envs: Env[];
  agents: AgentRow[];
  defaultAgent: string | null;
  usage: Usage;
  attentionCount: Record<string, number>;
  settings: { theme: "light" | "dark"; ui: Record<string, unknown>; notifications: boolean; permissionMode: string; defaultModel: string; childDisallowedTools: string[]; allowBypass: boolean; autoCompactWindow?: "auto" | number | null; /** Which modules are on, by id; a missing one is on. */ modules?: Record<string, boolean> };
  daemon: { version: string; startedAt: number; dataDir: string; user: string; demo: boolean };
}

/** A commit made on a session's branch since it left its base. */
export interface BranchCommit {
  sha: string;
  short: string;
  subject: string;
  /** Seconds. */
  at: number;
}

export interface FileChange {
  path: string;
  add: number;
  del: number;
  kind: "added" | "modified" | "deleted";
}

export interface DiffLine {
  /** h hunk/marker, a added, d deleted, o/t ours/theirs side of a conflict. */
  k: "h" | "a" | "d" | "o" | "t" | "";
  n?: number;
  s: string;
}

export interface PrStatus {
  number: number;
  state: string;
  url: string;
  title: string;
  draft: boolean;
  mergeable: string;
  checks: { name: string; status: "pass" | "fail" | "running"; url: string | null }[];
}

export interface ManualTest {
  id: string;
  title: string;
  why: string | null;
  platform: string | null;
  setup: string[];
  steps: string[];
  expect: string[];
  doneAt: number | null;
}

export type Level = "high" | "medium" | "low";

export interface Review {
  /** Whether entering Review starts the suite by itself (a setting of the space). */
  autoE2e: boolean;
  e2e: null | {
    id: string;
    command: string;
    reason: string;
    /** `skipped`: no command to run. `stopped`: the user skipped the run. */
    status: "running" | "passed" | "failed" | "skipped" | "stopped";
    results: { name: string; file: string; duration: string; result: "pass" | "fail" | "flaky" }[];
    output: string | null;
  };
  findings: { severity: Level; title: string; file?: string; line?: number; detail?: string; fix?: string }[];
  regressions: { area: string; risk: Level; why: string; coverage?: string }[];
  perf: { title: string; impact: Level; detail: string; metric?: string }[];
  hasReport: boolean;
  manual: ManualTest[];
}

export interface SummaryDoc {
  outcome: string;
  context: string;
  changes: { area: string; items: string[] }[];
  decisions: string[];
  verify: string[];
  followUps: string[];
}

/** What an "allow" can remember: rules kept for the project, or accepting edits for the session. */
export interface Remember {
  rules: string[];
  edits: boolean;
}

export type AttentionKind = "permission" | "question" | "error" | "gate" | "merge" | "design" | "read";

export interface AttentionItem {
  id: string;
  kind: AttentionKind;
  ask: string;
  session: Session & { familyId: string; familyName: string; spaceKind: string; projectId: string; sectionTitle: string; sectionStage: Stage | null };
  permission?: { id: string; tool: string; input: Record<string, unknown>; description: string | null; remember?: Remember; clickLabel?: string | null };
  question?: { id: string; text: string; options: string[] };
  error?: { summary: string; log: string[] };
  review?: Review;
  artifacts?: Artifact[];
  artifact?: Artifact;
  reply?: string | null;
}

export interface SearchHit {
  id: string;
  kind: "session" | "mine" | "claude" | "artifact";
  sessionId: string;
  sessionTitle: string;
  familyId: string;
  phase: Phase | null;
  status: Status;
  branch?: string | null;
  title: string;
  snippet: string;
  seq?: number;
  updatedAt: number;
  words: string[];
}

/* ---------- Constants shared by several views ---------- */

export interface PhaseDef {
  id: Phase;
  label: string;
  artifact: string;
  goal: string;
  gate: string;
}

export const phases: PhaseDef[] = [
  { id: "plan", label: "Plan", artifact: "intent.md", goal: "Problem, expected outcome, affected users, constraints, open questions.", gate: "Approve intent" },
  { id: "design", label: "Design", artifact: "spec.md", goal: "Spec and design decisions, with mockups to look at and approve.", gate: "Approve spec" },
  { id: "build", label: "Build", artifact: "plan.md", goal: "Approved implementation plan, then code, tests and proof it runs.", gate: "Move to review" },
  { id: "review", label: "Review", artifact: "review", goal: "Changes ranked by severity, end-to-end run, and the manual checks only you can do.", gate: "Approve review" },
  { id: "summary", label: "Summary", artifact: "summary.md", goal: "What changed, why, how to verify it. Doubles as the release note.", gate: "Close session" },
];

export const stageLabel: Record<Stage, string> = { current: "Current", next: "Next", planned: "Planned", shipped: "Shipped" };

export const models = [
  { id: "opus", name: "Opus 5.5", desc: "Deep reasoning" },
  { id: "fable", name: "Fable 5.2", desc: "Most capable" },
  { id: "sonnet", name: "Sonnet 5.5", desc: "Balanced" },
  { id: "haiku", name: "Haiku 5.5", desc: "Fast" },
  { id: "opusplan", name: "Opus Plan", desc: "Opus plans, Sonnet codes" },
];
/** Effort levels, as Claude Code's `--effort` takes them. */
export const efforts: { id: string; name: string; note?: string; warn?: string }[] = [
  { id: "low", name: "Low" },
  { id: "medium", name: "Medium", note: "Recommended" },
  { id: "high", name: "High" },
  { id: "xhigh", name: "Extra" },
  { id: "max", name: "Max", warn: "3.5× usage or more" },
];
export const effortName = (id: string) => efforts.find((e) => e.id === id)?.name ?? id[0].toUpperCase() + id.slice(1);
/** What a composer with no session yet passes to `session.create`. */
export interface SessionOptions {
  model?: string;
  effort: string;
  fast: boolean;
  permissionMode: string;
}
/** When Claude asks before acting — the modes new sessions can start in (Settings). */
export const permissionModes = [
  { id: "auto", name: "Auto", desc: "Claude handles permission decisions", long: "Claude edits and runs commands without asking. Its safety checks stop what looks risky." },
  { id: "ask", name: "Manual", desc: "Always ask before making changes", long: "Every edit and every command that changes something asks first." },
  { id: "acceptEdits", name: "Accept edits", desc: "Accept all edits automatically", long: "File edits go through. Commands that change something still ask." },
];
/** Every mode a session can be switched to from its message box. */
export const sessionModes = [
  ...permissionModes,
  { id: "plan", name: "Plan", desc: "Make a plan before making changes", long: "" },
];
export const bypassMode = { id: "bypass", name: "Bypass permissions", desc: "Skip every permission check", long: "" };

/** Lines of a file selected in the IDE and added to a chat. */
export interface Excerpt {
  path: string;
  from: number;
  to: number;
  text: string;
}

/** `session.get`: what the conversation view needs beyond the session row. */
export interface SessionInfo {
  meta: { slashCommands?: string[]; terminalSlashCommands?: string[] } | null;
  customCommands?: CustomCommand[];
  alive: boolean;
  draft: string;
  draftAttachments?: Attachment[];
  gates: Gate[];
  interrupted: boolean;
  queued: number;
  /** Messages kept beside the message box until the turn in progress is over, oldest first. */
  queue?: QueuedMessage[];
}

/** A message sent with ⌘↵ while Claude works: it joins the conversation when it is delivered. */
export interface QueuedMessage {
  id: string;
  text: string;
  attachments?: Attachment[] | null;
  excerpts?: Excerpt[] | null;
}

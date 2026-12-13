export type Stage = "start" | "build" | "ship" | "triage";

export interface TicketSummary {
  folder: string;
  key: string | null;
  title: string;
  stage: Stage | null;
  pull_request_count: number;
  updated_at: string | null;
  error: string | null;
}

interface FileHeader {
  version: number;
  ticket: string | null;
  updated_at: string;
}

export interface StartFile extends FileHeader {
  title: string;
  goal: string;
  done_criteria: string[];
  pull_requests: { repo: string; branch: string; base: string }[];
}

export interface Finding {
  id: string;
  severity: string;
  location: string;
  text: string;
  status: "fixed" | "later" | "dismissed";
  fix_sha: string | null;
}

export interface BuildFile extends FileHeader {
  repos: { repo: string; reviewed_sha: string; production_lines: number; reviewers: string[]; findings: Finding[] }[];
}

export interface CloseChecklist {
  merged: boolean;
  local_branch_deleted: boolean;
  remote_refs_pruned: boolean;
  stashes_dropped: boolean;
  scratch_files_removed: boolean;
  claude_context_committed: boolean;
  no_stacked_pr_left: boolean;
}

export interface ShipFile extends FileHeader {
  pull_requests: {
    repo: string;
    number: number;
    url: string;
    coderabbit_round: number;
    proposed_reviewers: string[];
    reviewers_requested: boolean;
    close_checklist: CloseChecklist;
  }[];
}

export interface Thread {
  id: string;
  path: string;
  line: number | null;
  author: string;
  severity: string | null;
  verdict: "take" | "not_taken" | "later";
  reason: string;
  fix_sha: string | null;
  reply: string | null;
  reply_posted: boolean;
}

export interface TriageFile extends FileHeader {
  pull_requests: { repo: string; number: number; threads: Thread[] }[];
}

export type ActionKind = "set_verdict" | "edit_reply" | "fix_finding" | "rerun_self_review";

export interface Action {
  id: string;
  kind: ActionKind;
  target: string;
  value: string | null;
  created_at: string;
}

export interface FailedAction {
  kind: ActionKind;
  target: string;
  note: string | null;
}

export interface OpenThread {
  id: string;
  author: string;
  path: string;
  line: number | null;
  excerpt: string;
  verdict: Thread["verdict"] | null;
  severity: string | null;
  reason: string | null;
  fix_sha: string | null;
  reply: string | null;
  reply_posted: boolean;
}

export interface PullRequestThreads {
  repo: string;
  number: number;
  error: string | null;
  threads: OpenThread[];
}

export interface LinkedSession {
  id: string;
  title: string;
  status: string;
}

export interface TicketDetail extends Omit<TicketSummary, "error"> {
  errors: string[];
  start: StartFile | null;
  build: BuildFile | null;
  ship: ShipFile | null;
  triage: TriageFile | null;
  pending_actions: Action[];
  failed_actions: FailedAction[];
  sessions: LinkedSession[];
  repo_heads: Record<string, string | null>;
}

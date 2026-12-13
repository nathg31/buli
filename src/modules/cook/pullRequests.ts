import type { CloseChecklist, StartFile, TicketDetail } from "./types";

export interface LiveCheck {
  name: string;
  status: "pass" | "fail" | "running";
  url: string | null;
}

export interface LiveReviewer {
  login: string;
  state: string;
}

export interface LiveDetails {
  title: string;
  state: "OPEN" | "MERGED" | "CLOSED";
  draft: boolean;
  mergeable: "MERGEABLE" | "CONFLICTING" | "UNKNOWN";
  review_decision: string | null;
  checks: LiveCheck[];
  reviewers: LiveReviewer[];
  head_sha: string;
  base: string;
  url: string;
}

export interface LivePullRequest {
  repo: string;
  number: number;
  details: LiveDetails | null;
  error: string | null;
}

export interface PullRequestCard {
  key: string;
  repo: string;
  opened: {
    number: number;
    url: string;
    coderabbit_round: number;
    proposed_reviewers: string[];
    reviewers_requested: boolean;
    close_checklist: CloseChecklist;
  } | null;
  planned: StartFile["pull_requests"][number] | null;
}

export const closeLabels: Record<keyof CloseChecklist, string> = {
  merged: "Merged",
  local_branch_deleted: "Local branch deleted",
  remote_refs_pruned: "Remote refs pruned",
  stashes_dropped: "Stashes dropped",
  scratch_files_removed: "Scratch files removed",
  claude_context_committed: "Claude context committed",
  no_stacked_pr_left: "No stacked PR left",
};

export const pullRequestCards = (ticket: TicketDetail): PullRequestCard[] => {
  if (ticket.ship) return ticket.ship.pull_requests.map((pr) => ({ key: `${pr.repo}#${pr.number}`, repo: pr.repo, opened: pr, planned: null }));
  return (ticket.start?.pull_requests ?? []).map((pr) => ({ key: pr.branch, repo: pr.repo, opened: null, planned: pr }));
};

export const liveOf = (live: LivePullRequest[] | undefined, card: PullRequestCard) => live?.find((l) => l.repo === card.repo && l.number === card.opened?.number);

export const stateLabel = (details: LiveDetails) => {
  if (details.state === "OPEN" && details.draft) return "Draft";
  return { OPEN: "Open", MERGED: "Merged", CLOSED: "Closed" }[details.state];
};

export const mergeableLabel = (mergeable: LiveDetails["mergeable"]) => ({ MERGEABLE: "Mergeable", CONFLICTING: "Has conflicts", UNKNOWN: "Mergeability not computed yet" })[mergeable];

export const checkLabel = (check: LiveCheck) => `${check.name}: ${{ pass: "passed", fail: "failed", running: "running" }[check.status]}`;

export const reviewerLabel = (reviewer: LiveReviewer) => `${reviewer.login}: ${reviewer.state.replace("_", " ")}`;

export const codeRabbitLabel = (round: number) => (round === 0 ? "round 0 of 2 (no review of the head yet)" : `round ${round} of 2`);

export const proposalLabel = (proposed: string[], requested: boolean) => {
  if (proposed.length === 0) return "not proposed yet";
  return `${proposed.join(", ")} ${requested ? "requested" : "proposed, not requested"}`;
};

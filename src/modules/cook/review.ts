import type { Action, ActionKind, Finding, LinkedSession } from "./types";

export type FindingButton = "fix" | "pending" | "none";

export type ReviewFreshness = "stale" | "current" | "unknown";

export const isOpenFinding = (finding: Finding) => finding.status !== "fixed" && finding.status !== "dismissed";

export const hasPendingAction = (pending: Action[], kind: ActionKind, target: string) => pending.some((a) => a.kind === kind && a.target === target);

export const findingButton = (finding: Finding, pending: Action[]): FindingButton => {
  if (!isOpenFinding(finding)) return "none";
  return hasPendingAction(pending, "fix_finding", finding.id) ? "pending" : "fix";
};

export const reviewFreshness = (reviewedSha: string, head: string | null | undefined): ReviewFreshness => {
  if (head == null) return "unknown";
  return head === reviewedSha ? "current" : "stale";
};

export const shortSha = (sha: string) => sha.slice(0, 7);

export const pickSession = (sessions: LinkedSession[], chosenId: string | undefined) => sessions.find((s) => s.id === chosenId) ?? sessions[0];

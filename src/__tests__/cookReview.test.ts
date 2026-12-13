import { describe, expect, it } from "vitest";
import { checkLabel, codeRabbitLabel, liveOf, mergeableLabel, proposalLabel, pullRequestCards, stateLabel, type LiveDetails, type LivePullRequest } from "../modules/cook/pullRequests";
import { findingButton, isOpenFinding, pickSession, reviewFreshness } from "../modules/cook/review";
import type { Action, Finding, TicketDetail } from "../modules/cook/types";

const finding = (id: string, status: string): Finding => ({ id, severity: "🟡", location: "f:1", text: id, status: status as Finding["status"], fix_sha: null });
const action = (kind: Action["kind"], target: string): Action => ({ id: `${kind}-${target}`, kind, target, value: null, created_at: "" });

describe("which findings get the Fix button", () => {
  it("a finding that is neither fixed nor dismissed gets it", () => {
    expect(findingButton(finding("f1", "later"), [])).toBe("fix");
    expect(findingButton(finding("f2", "open"), [])).toBe("fix");
  });

  it("a fixed or dismissed finding gets none", () => {
    expect(findingButton(finding("f1", "fixed"), [])).toBe("none");
    expect(findingButton(finding("f2", "dismissed"), [])).toBe("none");
    expect(isOpenFinding(finding("f3", "fixed"))).toBe(false);
  });

  it("a finding with a fix waiting shows it as pending, not as a button", () => {
    expect(findingButton(finding("f1", "later"), [action("fix_finding", "f1")])).toBe("pending");
    expect(findingButton(finding("f2", "later"), [action("fix_finding", "f1")])).toBe("fix");
    expect(findingButton(finding("f1", "later"), [action("rerun_self_review", "f1")])).toBe("fix");
    expect(findingButton(finding("f1", "fixed"), [action("fix_finding", "f1")])).toBe("none");
  });
});

describe("a review gone stale", () => {
  it("is stale when HEAD is not the reviewed commit, current when it is, unknown without a repo", () => {
    expect(reviewFreshness("aaa", "bbb")).toBe("stale");
    expect(reviewFreshness("aaa", "aaa")).toBe("current");
    expect(reviewFreshness("aaa", null)).toBe("unknown");
    expect(reviewFreshness("aaa", undefined)).toBe("unknown");
  });
});

describe("the session that gets the actions", () => {
  const sessions = [
    { id: "s1", title: "One", status: "idle" },
    { id: "s2", title: "Two", status: "idle" },
  ];

  it("is the chosen one, else the first, else nobody", () => {
    expect(pickSession(sessions, "s2")?.id).toBe("s2");
    expect(pickSession(sessions, undefined)?.id).toBe("s1");
    expect(pickSession(sessions, "gone")?.id).toBe("s1");
    expect(pickSession([], "s1")).toBeUndefined();
  });
});

const detail = (extra: Partial<TicketDetail>): TicketDetail => ({ folder: "a", key: null, title: "a", stage: null, pull_request_count: 0, updated_at: null, errors: [], start: null, build: null, ship: null, triage: null, pending_actions: [], failed_actions: [], sessions: [], repo_heads: {}, ...extra });
const header = { version: 1, ticket: null, updated_at: "" };
const checklist = { merged: false, local_branch_deleted: false, remote_refs_pruned: false, stashes_dropped: false, scratch_files_removed: false, claude_context_committed: false, no_stacked_pr_left: false };

describe("the pull request cards", () => {
  const start = { ...header, title: "", goal: "", done_criteria: [], pull_requests: [{ repo: "cts", branch: "VOL-1-a", base: "main" }] };
  const ship = { ...header, pull_requests: [{ repo: "cts", number: 7, url: "u", coderabbit_round: 1, proposed_reviewers: [], reviewers_requested: false, close_checklist: checklist }] };

  it("come from ship.json when it exists", () => {
    const cards = pullRequestCards(detail({ start, ship }));
    expect(cards.map((c) => [c.key, c.opened?.number, c.planned])).toEqual([["cts#7", 7, null]]);
  });

  it("fall back to the planned pull requests, not opened", () => {
    const cards = pullRequestCards(detail({ start }));
    expect(cards.map((c) => [c.key, c.opened, c.planned?.base])).toEqual([["VOL-1-a", null, "main"]]);
  });

  it("are none without either file", () => {
    expect(pullRequestCards(detail({}))).toEqual([]);
  });

  it("find their live data by repo and number", () => {
    const live: LivePullRequest[] = [
      { repo: "aihub", number: 7, details: null, error: "other repo" },
      { repo: "cts", number: 7, details: null, error: "this one" },
    ];
    const [card] = pullRequestCards(detail({ ship }));
    expect(liveOf(live, card)?.error).toBe("this one");
    expect(liveOf(undefined, card)).toBeUndefined();
  });
});

describe("the words of a pull request card", () => {
  const details = (extra: Partial<LiveDetails>): LiveDetails => ({ title: "", state: "OPEN", draft: false, mergeable: "MERGEABLE", review_decision: null, checks: [], reviewers: [], head_sha: "", base: "main", url: "", ...extra });

  it("says Draft for an open draft only", () => {
    expect(stateLabel(details({ draft: true }))).toBe("Draft");
    expect(stateLabel(details({}))).toBe("Open");
    expect(stateLabel(details({ state: "MERGED", draft: true }))).toBe("Merged");
  });

  it("names the mergeable state, a check, and the CodeRabbit round", () => {
    expect(mergeableLabel("CONFLICTING")).toBe("Has conflicts");
    expect(checkLabel({ name: "lint", status: "fail", url: null })).toBe("lint: failed");
    expect(codeRabbitLabel(0)).toBe("round 0 of 2 (no review of the head yet)");
    expect(codeRabbitLabel(2)).toBe("round 2 of 2");
  });

  it("says whether the proposed reviewers were requested", () => {
    expect(proposalLabel([], false)).toBe("not proposed yet");
    expect(proposalLabel(["a", "b"], false)).toBe("a, b proposed, not requested");
    expect(proposalLabel(["a"], true)).toBe("a requested");
  });
});

import { describe, expect, it } from "vitest";
import { cookChanged, isStageFilter, pullRequestLabel, stageLabel, tabCounts, ticketsInStage } from "../modules/cook/model";
import type { Stage, TicketDetail, TicketSummary } from "../modules/cook/types";

const summary = (folder: string, stage: Stage | null): TicketSummary => ({ folder, key: null, title: folder, stage, pull_request_count: 0, updated_at: null, error: null });

const tickets = [summary("a", "build"), summary("b", "ship"), summary("c", "build"), summary("d", null)];

const finding = (id: string) => ({ id, severity: "🟡", location: "f:1", text: id, status: "fixed" as const, fix_sha: null });
const thread = (id: string) => ({ id, path: "f", line: null, author: "x", severity: null, verdict: "later" as const, reason: "", fix_sha: null, reply: null, reply_posted: false });
const detail = (extra: Partial<TicketDetail>): TicketDetail => ({ ...summary("a", "build"), errors: [], start: null, build: null, ship: null, triage: null, pending_actions: [], failed_actions: [], sessions: [], repo_heads: {}, ...extra });
const header = { version: 1, ticket: null, updated_at: "" };
const repoWith = (repo: string, ...ids: string[]) => ({ repo, reviewed_sha: "", production_lines: 1, reviewers: [], findings: ids.map(finding) });

describe("the ticket list", () => {
  it("a stage filter keeps the tickets in that stage, all keeps every one", () => {
    expect(ticketsInStage(tickets, "build").map((t) => t.folder)).toEqual(["a", "c"]);
    expect(ticketsInStage(tickets, "triage")).toEqual([]);
    expect(ticketsInStage(tickets, "all")).toHaveLength(4);
  });

  it("only a stage or all is a filter", () => {
    expect(["all", "start", "build", "ship", "triage"].every(isStageFilter)).toBe(true);
    expect(isStageFilter("done")).toBe(false);
    expect(isStageFilter(undefined)).toBe(false);
  });

  it("labels", () => {
    expect(stageLabel("ship")).toBe("Ship");
    expect(pullRequestLabel(0)).toBe("0 PRs");
    expect(pullRequestLabel(1)).toBe("1 PR");
    expect(pullRequestLabel(2)).toBe("2 PRs");
  });
});

describe("the event that tells the screen a .cook folder changed", () => {
  it("only a cook event of that space", () => {
    const changed = cookChanged("sp1");
    expect(changed({ type: "cook", spaceId: "sp1" })).toBe(true);
    expect(changed({ type: "cook", spaceId: "sp2" })).toBe(false);
    expect(changed({ type: "changed" })).toBe(false);
    expect(changed({ type: "git", spaceId: "sp1" })).toBe(false);
  });
});

describe("the counts on the tabs", () => {
  it("a stage not reached counts zero", () => {
    expect(tabCounts(detail({}))).toEqual({ review: 0, pr: 0, triage: 0 });
  });

  it("findings add up across repos, threads across pull requests", () => {
    const counts = tabCounts(
      detail({
        build: { ...header, repos: [repoWith("cts", "f1", "f2"), repoWith("aihub", "f3")] },
        ship: { ...header, pull_requests: [] },
        triage: { ...header, pull_requests: [{ repo: "cts", number: 1, threads: [thread("t1")] }, { repo: "aihub", number: 2, threads: [thread("t2"), thread("t3")] }] },
      }),
    );
    expect(counts).toEqual({ review: 3, pr: 0, triage: 3 });
  });
});

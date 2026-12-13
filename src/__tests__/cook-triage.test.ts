import { describe, expect, it } from "vitest";
import { changesLabel, changesToSend, isWaitingForSession, lineLabel, shownReply, shownVerdict, threadsWithoutVerdict } from "../modules/cook/triage";
import type { Action, OpenThread, PullRequestThreads } from "../modules/cook/types";

const thread = (id: string, extra: Partial<OpenThread> = {}): OpenThread => ({ id, author: "reviewer-a", path: "src/Filter.java", line: 12, excerpt: "", verdict: "later", severity: null, reason: null, fix_sha: null, reply: "Noted.", reply_posted: false, ...extra });
const pullRequest = (...threads: OpenThread[]): PullRequestThreads => ({ repo: "cts", number: 1, error: null, threads });
const sentAction = (kind: Action["kind"], target: string, value: string): Action => ({ id: `${kind}-${target}-${value}`, kind, target, value, created_at: "" });

describe("the changes to send", () => {
  const pullRequests = [pullRequest(thread("t1"), thread("t2", { verdict: null, reply: null }))];

  it("a thread left alone is no change", () => {
    expect(changesToSend(pullRequests, [], {})).toEqual([]);
  });

  it("a new verdict and a new reply are two changes, the verdict first", () => {
    expect(changesToSend(pullRequests, [], { t1: { reply: "Done.", verdict: "take" } })).toEqual([
      { kind: "set_verdict", target: "t1", value: "take" },
      { kind: "edit_reply", target: "t1", value: "Done." },
    ]);
  });

  it("a value equal to the one on screen is no change", () => {
    expect(changesToSend(pullRequests, [], { t1: { verdict: "later", reply: "Noted." } })).toEqual([]);
  });

  it("a thread with no verdict takes its first verdict as a change", () => {
    expect(changesToSend(pullRequests, [], { t2: { verdict: "not_taken" } })).toEqual([{ kind: "set_verdict", target: "t2", value: "not_taken" }]);
  });

  it("a reply cleared to nothing is a change to the empty text", () => {
    expect(changesToSend(pullRequests, [], { t1: { reply: "" } })).toEqual([{ kind: "edit_reply", target: "t1", value: "" }]);
  });

  it("a change already sent is not sent again, a different one is", () => {
    const sent = [sentAction("set_verdict", "t1", "take")];
    expect(changesToSend(pullRequests, sent, { t1: { verdict: "take" } })).toEqual([]);
    expect(changesToSend(pullRequests, sent, { t1: { verdict: "later" } })).toEqual([{ kind: "set_verdict", target: "t1", value: "later" }]);
  });
});

describe("what a thread shows", () => {
  it("a draft wins over a sent change, which wins over the file", () => {
    const t1 = thread("t1");
    const sent = [sentAction("set_verdict", "t1", "take"), sentAction("set_verdict", "t1", "not_taken"), sentAction("edit_reply", "t1", "Sent reply")];
    expect(shownVerdict(t1, [], {})).toBe("later");
    expect(shownVerdict(t1, sent, {})).toBe("not_taken");
    expect(shownVerdict(t1, sent, { t1: { verdict: "take" } })).toBe("take");
    expect(shownReply(t1, [], {})).toBe("Noted.");
    expect(shownReply(t1, sent, {})).toBe("Sent reply");
    expect(shownReply(t1, sent, { t1: { reply: "" } })).toBe("");
  });

  it("a thread with no reply shows an empty text", () => {
    expect(shownReply(thread("t1", { reply: null }), [], {})).toBe("");
  });

  it("a thread waits for the session while an action targets it", () => {
    expect(isWaitingForSession(thread("t1"), [sentAction("edit_reply", "t1", "x")])).toBe(true);
    expect(isWaitingForSession(thread("t2"), [sentAction("edit_reply", "t1", "x")])).toBe(false);
  });

  it("threads without a verdict are counted after the drafts and the sent changes", () => {
    const pr = pullRequest(thread("t1", { verdict: null }), thread("t2", { verdict: null }), thread("t3"));
    expect(threadsWithoutVerdict(pr, [], {})).toBe(2);
    expect(threadsWithoutVerdict(pr, [sentAction("set_verdict", "t1", "take")], { t2: { verdict: "later" } })).toBe(0);
  });

  it("the place is the file name and the line, or a question mark", () => {
    expect(lineLabel(thread("t1"))).toBe("Filter.java:12");
    expect(lineLabel(thread("t1", { line: null }))).toBe("Filter.java:?");
  });
});

describe("the pending changes label", () => {
  it("counts verdicts and replies", () => {
    expect(changesLabel([])).toBe("No changes yet");
    expect(changesLabel([{ kind: "set_verdict", target: "t", value: "take" }])).toBe("1 change pending: 1 verdict");
    expect(changesLabel([{ kind: "edit_reply", target: "t", value: "x" }, { kind: "edit_reply", target: "u", value: "y" }])).toBe("2 changes pending: 2 replies");
    expect(
      changesLabel([
        { kind: "set_verdict", target: "t", value: "take" },
        { kind: "edit_reply", target: "t", value: "x" },
      ]),
    ).toBe("2 changes pending: 1 verdict, 1 reply");
  });
});

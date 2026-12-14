import type { Action, OpenThread, PullRequestThreads, Thread } from "./types";

export type Verdict = Thread["verdict"];

export const verdicts: { id: Verdict; label: string }[] = [
  { id: "take", label: "Take" },
  { id: "later", label: "Later" },
  { id: "not_taken", label: "Not taken" },
];

export interface ThreadDraft {
  verdict?: Verdict;
  reply?: string;
}

export type ThreadDrafts = Record<string, ThreadDraft>;

export interface ActionToSend {
  kind: "set_verdict" | "edit_reply";
  target: string;
  value: string;
}

const lastSentValue = (sent: Action[], kind: ActionToSend["kind"], threadId: string) => sent.filter((a) => a.kind === kind && a.target === threadId).at(-1)?.value ?? undefined;

export const sentVerdict = (thread: OpenThread, sent: Action[]) => (lastSentValue(sent, "set_verdict", thread.id) as Verdict | undefined) ?? thread.verdict;

export const sentReply = (thread: OpenThread, sent: Action[]) => lastSentValue(sent, "edit_reply", thread.id) ?? thread.reply ?? "";

export const shownVerdict = (thread: OpenThread, sent: Action[], drafts: ThreadDrafts) => drafts[thread.id]?.verdict ?? sentVerdict(thread, sent);

export const shownReply = (thread: OpenThread, sent: Action[], drafts: ThreadDrafts) => drafts[thread.id]?.reply ?? sentReply(thread, sent);

export const isWaitingForSession = (thread: OpenThread, sent: Action[]) => sent.some((a) => a.target === thread.id);

export const isUntriaged = (thread: OpenThread) => thread.verdict === null;

export function withDraft(thread: OpenThread, sent: Action[], drafts: ThreadDrafts, patch: ThreadDraft): ThreadDrafts {
  const draft = { ...drafts[thread.id], ...patch };
  if (draft.verdict === sentVerdict(thread, sent)) delete draft.verdict;
  if (draft.reply === sentReply(thread, sent)) delete draft.reply;
  const others = { ...drafts };
  delete others[thread.id];
  return Object.keys(draft).length === 0 ? others : { ...others, [thread.id]: draft };
}

export function changesToSend(pullRequests: PullRequestThreads[], sent: Action[], drafts: ThreadDrafts): ActionToSend[] {
  const changes: ActionToSend[] = [];
  for (const thread of pullRequests.flatMap((pr) => pr.threads)) {
    const draft = drafts[thread.id];
    if (draft?.verdict !== undefined && draft.verdict !== sentVerdict(thread, sent)) changes.push({ kind: "set_verdict", target: thread.id, value: draft.verdict });
    if (draft?.reply !== undefined && draft.reply !== sentReply(thread, sent)) changes.push({ kind: "edit_reply", target: thread.id, value: draft.reply });
  }
  return changes;
}

const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;

export function changesLabel(changes: ActionToSend[]) {
  if (changes.length === 0) return "No changes yet";
  const verdictCount = changes.filter((c) => c.kind === "set_verdict").length;
  const parts = [verdictCount > 0 && plural(verdictCount, "verdict", "verdicts"), changes.length > verdictCount && plural(changes.length - verdictCount, "reply", "replies")].filter(Boolean);
  return `${plural(changes.length, "change", "changes")} pending: ${parts.join(", ")}`;
}

export const lineLabel = (thread: OpenThread) => `${thread.path.split("/").at(-1)}:${thread.line ?? "?"}`;

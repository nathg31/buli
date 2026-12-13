import type { Stage, TicketDetail, TicketSummary } from "./types";

export const stages: Stage[] = ["start", "build", "ship", "triage"];

export type StageFilter = Stage | "all";

export type TabId = "review" | "pr" | "triage";

export const tabs: { id: TabId; label: string }[] = [
  { id: "review", label: "Self-review" },
  { id: "pr", label: "PR" },
  { id: "triage", label: "Triage" },
];

export const isStageFilter = (value: unknown): value is StageFilter => value === "all" || stages.includes(value as Stage);

export const stageLabel = (stage: Stage) => stage[0].toUpperCase() + stage.slice(1);

export const pullRequestLabel = (count: number) => `${count} ${count === 1 ? "PR" : "PRs"}`;

export const ticketsInStage = (tickets: TicketSummary[], filter: StageFilter) => (filter === "all" ? tickets : tickets.filter((t) => t.stage === filter));

export const tabCounts = (ticket: TicketDetail): Record<TabId, number> => ({
  review: ticket.build?.repos.reduce((sum, repo) => sum + repo.findings.length, 0) ?? 0,
  pr: ticket.ship?.pull_requests.length ?? 0,
  triage: ticket.triage?.pull_requests.reduce((sum, pr) => sum + pr.threads.length, 0) ?? 0,
});

export const cookChanged = (spaceId: string) => (event: { type: string; [key: string]: unknown }) => event.type === "cook" && event.spaceId === spaceId;

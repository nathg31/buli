import { useState } from "react";
import { rpc } from "../../api";
import { useQuery, useStore } from "../../store";
import { cookChanged } from "./model";
import { checkLabel, closeLabels, codeRabbitLabel, liveOf, mergeableLabel, proposalLabel, pullRequestCards, reviewerLabel, stateLabel, type LivePullRequest, type PullRequestCard } from "./pullRequests";
import { shortSha } from "./review";
import type { CloseChecklist, TicketDetail } from "./types";
import "./review.css";

export function PullRequestTab({ spaceId, ticket }: { spaceId: string; ticket: TicketDetail }) {
  const { act } = useStore();
  const [refreshing, setRefreshing] = useState(false);
  const cards = pullRequestCards(ticket);
  const params = { spaceId, folder: ticket.folder };
  const live = useQuery<LivePullRequest[]>(ticket.ship ? "cook.pullRequests" : null, params, { live: false, reloadOn: cookChanged(spaceId) });

  const refresh = async () => {
    setRefreshing(true);
    await act(async () => {
      await rpc("cook.pullRequests", { ...params, refresh: true });
      await live.reload();
    });
    setRefreshing(false);
  };

  if (cards.length === 0) return <p className="ck-placeholder">No pull request yet. They show here once the plan lists them.</p>;

  return (
    <div className="ck-review">
      {ticket.ship && (
        <div className="ck-review-session">
          <span>Read from GitHub when this tab opens, kept for a minute.</span>
          <span className="ck-spacer" />
          <button className="btn" disabled={refreshing} onClick={refresh}>
            Refresh
          </button>
        </div>
      )}
      {cards.map((card) => (
        <Card key={card.key} card={card} entry={liveOf(live.data, card)} loading={live.loading} queryError={live.error} />
      ))}
    </div>
  );
}

function Card({ card, entry, loading, queryError }: { card: PullRequestCard; entry: LivePullRequest | undefined; loading: boolean; queryError: string | undefined }) {
  const details = entry?.details;
  const opened = card.opened;
  return (
    <section className="ck-review-card" aria-label={opened ? `Pull request ${card.repo} #${opened.number}` : `Planned pull request in ${card.repo}`}>
      <div className="ck-review-head">
        <b>{card.repo}</b>
        {opened && <span className="ck-review-sha">#{opened.number}</span>}
        <span>{details?.title ?? card.planned?.branch}</span>
        <span className="ck-spacer" />
        {opened && (
          <a className="btn" href={opened.url} target="_blank" rel="noreferrer">
            Open on GitHub
          </a>
        )}
      </div>
      {card.planned && (
        <dl className="ck-pr-grid">
          <dt>State</dt>
          <dd>
            <span className="ck-badge">not opened</span>
          </dd>
          <dt>Branch</dt>
          <dd>
            <span className="ck-review-sha">
              {card.planned.branch} into {card.planned.base}
            </span>
          </dd>
        </dl>
      )}
      {opened && (
        <dl className="ck-pr-grid">
          <dt>State</dt>
          <dd>
            {details ? (
              <>
                <span className="ck-badge">{stateLabel(details)}</span>
                <span className={details.mergeable === "MERGEABLE" ? "ck-badge ok" : "ck-badge stale"}>{mergeableLabel(details.mergeable)}</span>
                <span className="ck-review-sha">
                  {shortSha(details.head_sha)} into {details.base}
                </span>
              </>
            ) : (entry?.error ?? queryError) ? (
              <span className="ck-badge bad" role="alert">
                GitHub: {entry?.error ?? queryError}
              </span>
            ) : (
              <span className="ck-pr-muted">{loading ? "Reading from GitHub" : "No answer from GitHub"}</span>
            )}
          </dd>
          <dt>Checks</dt>
          <dd>
            {details?.checks.map((check) => (
              <span key={check.name} className={check.status === "pass" ? "ck-badge ok" : check.status === "fail" ? "ck-badge bad" : "ck-badge"}>
                {checkLabel(check)}
              </span>
            ))}
            {details?.checks.length === 0 && <span className="ck-pr-muted">none reported</span>}
          </dd>
          <dt>CodeRabbit</dt>
          <dd>{codeRabbitLabel(opened.coderabbit_round)}</dd>
          <dt>Reviewers</dt>
          <dd>
            {details?.reviewers.map((reviewer) => (
              <span key={reviewer.login} className="ck-badge">
                {reviewerLabel(reviewer)}
              </span>
            ))}
            <span className="ck-pr-muted">{proposalLabel(opened.proposed_reviewers, opened.reviewers_requested)}</span>
          </dd>
        </dl>
      )}
      {opened && (
        <>
          <div className="ck-pr-subtitle">Close checklist</div>
          <div className="ck-pr-checklist">
            {(Object.keys(closeLabels) as (keyof CloseChecklist)[]).map((step) => (
              <span key={step} className={opened.close_checklist[step] ? "done" : undefined}>
                <i aria-hidden>{opened.close_checklist[step] ? "✓" : ""}</i>
                {closeLabels[step]}
                <span className="ck-sr-only">{opened.close_checklist[step] ? ": done" : ": not done"}</span>
              </span>
            ))}
          </div>
        </>
      )}
    </section>
  );
}

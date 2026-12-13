import { useState } from "react";
import { rpc } from "../../api";
import { useStore } from "../../store";
import { findingButton, hasPendingAction, isOpenFinding, pickSession, reviewFreshness, shortSha } from "./review";
import type { ActionKind, TicketDetail } from "./types";
import "./review.css";

export function ReviewTab({ spaceId, ticket }: { spaceId: string; ticket: TicketDetail }) {
  const { act } = useStore();
  const [chosenSessionId, setChosenSessionId] = useState<string>();
  const session = pickSession(ticket.sessions, chosenSessionId);

  const send = (kind: ActionKind, target: string) =>
    act(async () => {
      await rpc("cook.addAction", { spaceId, folder: ticket.folder, kind, target, value: null });
      if (session) await rpc("cook.notifySession", { spaceId, folder: ticket.folder, sessionId: session.id });
    }, session ? `Sent to ${session.title}` : "Saved. No session works on this ticket yet.");

  if (!ticket.build) return <p className="ck-placeholder">No self-review yet. It shows here once let-him-cook ends Self-review.</p>;

  return (
    <div className="ck-review">
      <div className="ck-review-session">
        {ticket.sessions.length === 0 && <span>No session works on this ticket. An action is saved in <code>.cook/actions.json</code> and applied when a session runs let-him-cook here.</span>}
        {ticket.sessions.length === 1 && <span>Actions go to the session <b>{ticket.sessions[0].title}</b>.</span>}
        {ticket.sessions.length > 1 && (
          <label>
            Actions go to the session{" "}
            <select value={session.id} onChange={(e) => setChosenSessionId(e.target.value)}>
              {ticket.sessions.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.title}
                </option>
              ))}
            </select>
          </label>
        )}
      </div>
      {ticket.build.repos.map((repo) => {
        const head = ticket.repo_heads[repo.repo];
        const freshness = reviewFreshness(repo.reviewed_sha, head);
        const rerunPending = hasPendingAction(ticket.pending_actions, "rerun_self_review", repo.repo);
        return (
          <section key={repo.repo} className="ck-review-card" aria-label={`Self-review of ${repo.repo}`}>
            <div className="ck-review-head">
              <b>{repo.repo}</b>
              <span className="ck-review-sha">reviewed {shortSha(repo.reviewed_sha)}</span>
              {freshness === "stale" && <span className="ck-badge stale">stale: HEAD is now {shortSha(head!)}</span>}
              {freshness === "current" && <span className="ck-badge ok">up to date</span>}
              <span className="ck-spacer" />
              {rerunPending ? (
                <span className="ck-review-pending">Rerun pending</span>
              ) : (
                <button className="btn" onClick={() => send("rerun_self_review", repo.repo)}>
                  Rerun self-review
                </button>
              )}
            </div>
            <div className="ck-review-facts">
              <span>
                <b>{repo.production_lines}</b> production lines
              </span>
              <span>
                Reviewers: <b>{repo.reviewers.join(", ")}</b>
              </span>
              <span>
                <b>{repo.findings.filter(isOpenFinding).length}</b> open of {repo.findings.length} findings
              </span>
            </div>
            {repo.findings.length > 0 && (
              <table className="ck-review-table">
                <thead>
                  <tr>
                    <th aria-label="Severity" />
                    <th>Location</th>
                    <th>Finding</th>
                    <th>Status</th>
                    <th aria-label="Action" />
                  </tr>
                </thead>
                <tbody>
                  {repo.findings.map((finding) => {
                    const button = findingButton(finding, ticket.pending_actions);
                    return (
                      <tr key={finding.id}>
                        <td className="ck-review-severity">{finding.severity}</td>
                        <td className="ck-review-location" title={finding.location}>
                          {finding.location.split("/").pop()}
                        </td>
                        <td>{finding.text}</td>
                        <td className={`ck-review-status ${finding.status}`}>
                          {finding.status}
                          {finding.fix_sha && <span className="ck-review-sha"> {shortSha(finding.fix_sha)}</span>}
                        </td>
                        <td className="ck-review-action">
                          {button === "fix" && (
                            <button className="btn" onClick={() => send("fix_finding", finding.id)}>
                              Fix this finding
                            </button>
                          )}
                          {button === "pending" && <span className="ck-review-pending">Fix pending</span>}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </section>
        );
      })}
    </div>
  );
}

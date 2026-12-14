import clsx from "clsx";
import { CircleAlert, RefreshCw } from "lucide-react";
import { useState } from "react";
import { rpc } from "../../api";
import { useQuery, useStore } from "../../store";
import { cookChanged } from "./model";
import { pickSession } from "./review";
import { changesLabel, changesToSend, isUntriaged, isWaitingForSession, lineLabel, shownReply, shownVerdict, verdicts, withDraft, type ThreadDraft, type ThreadDrafts } from "./triage";
import type { OpenThread, PullRequestThreads, TicketDetail } from "./types";
import "./triage.css";

interface Props {
  spaceId: string;
  ticket: TicketDetail;
  drafts: ThreadDrafts;
  setDrafts: (drafts: ThreadDrafts) => void;
  reloadTicket: () => void;
}

export function TriageTab({ spaceId, ticket, drafts, setDrafts, reloadTicket }: Props) {
  const { act } = useStore();
  const query = useQuery<PullRequestThreads[]>("cook.threads", { spaceId, folder: ticket.folder }, { live: false, reloadOn: cookChanged(spaceId) });
  const [chosenSessionId, setChosenSessionId] = useState<string>();
  const [sessionNotTold, setSessionNotTold] = useState(false);
  const pullRequests = query.data ?? [];
  const session = pickSession(ticket.sessions, chosenSessionId);
  const changes = changesToSend(pullRequests, ticket.pending_actions, drafts);

  const refresh = () => act(rpc("cook.threads", { spaceId, folder: ticket.folder, refresh: true }).then(() => query.reload()));
  const changeDraft = (thread: OpenThread, patch: ThreadDraft) => setDrafts(withDraft(thread, ticket.pending_actions, drafts, patch));
  const notifySession = (ask?: "triage") => rpc("cook.notifySession", { spaceId, folder: ticket.folder, sessionId: session?.id, ask });
  const tellSession = async () => {
    setSessionNotTold(true);
    await notifySession();
    setSessionNotTold(false);
  };
  const send = () =>
    act(async () => {
      try {
        for (const change of changes) await rpc("cook.addAction", { spaceId, folder: ticket.folder, ...change });
        setDrafts({});
      } finally {
        reloadTicket();
      }
      if (session) await tellSession();
    });
  const askToTriage = () => act(() => notifySession("triage"), "The session was asked to triage.");

  return (
    <>
      {query.error && (
        <div className="ck-warn ck-tr-flush" role="alert">
          <CircleAlert size={14} strokeWidth={1.75} />
          <span>{query.error}</span>
        </div>
      )}
      {query.loading && <p className="ck-placeholder">Reading the review threads from GitHub…</p>}
      {query.data && pullRequests.length === 0 && <p className="ck-placeholder">This ticket has no pull request yet.</p>}
      {pullRequests.map((pullRequest) => (
        <PullRequestCard key={`${pullRequest.repo}#${pullRequest.number}`} pullRequest={pullRequest} ticket={ticket} drafts={drafts} changeDraft={changeDraft} askToTriage={session ? askToTriage : undefined} />
      ))}
      <div className="ck-tr-bar">
        <button className="btn primary" disabled={changes.length === 0} onClick={send}>
          Send to session
        </button>
        <span className="ck-tr-note">{changesLabel(changes)}</span>
        {sessionNotTold && (
          <>
            <span className="ck-tr-note">The changes are saved, but the session was not told.</span>
            <button className="btn" onClick={() => act(tellSession)}>
              Tell the session again
            </button>
          </>
        )}
        {ticket.pending_actions.length > 0 && <span className="ck-tr-note">{ticket.pending_actions.length} sent, waiting for the session</span>}
        {ticket.sessions.length > 1 && (
          <select aria-label="Session" value={session?.id} onChange={(e) => setChosenSessionId(e.target.value)}>
            {ticket.sessions.map((s) => (
              <option key={s.id} value={s.id}>
                {s.title}
              </option>
            ))}
          </select>
        )}
        <span className="ck-spacer" />
        <button className="icon-btn" aria-label="Refresh threads" onClick={refresh}>
          <RefreshCw size={14} strokeWidth={1.75} />
        </button>
      </div>
      {ticket.sessions.length === 0 && <p className="ck-tr-note">No session works in this ticket folder. The changes are saved, and the next session you open here reads them.</p>}
    </>
  );
}

function PullRequestCard({ pullRequest, ticket, drafts, changeDraft, askToTriage }: { pullRequest: PullRequestThreads; ticket: TicketDetail; drafts: ThreadDrafts; changeDraft: (thread: OpenThread, patch: ThreadDraft) => void; askToTriage?: () => void }) {
  const untriaged = pullRequest.threads.filter(isUntriaged).length;
  const count = pullRequest.threads.length;
  return (
    <section className="ck-tr-card" aria-label={`${pullRequest.repo} #${pullRequest.number}`}>
      <header className="ck-tr-card-head">
        <b>{pullRequest.repo}</b>
        <span className="ck-tr-number">#{pullRequest.number}</span>
        {!pullRequest.error && (
          <span className="ck-tr-note">
            {count} unresolved {count === 1 ? "thread" : "threads"}
          </span>
        )}
      </header>
      {pullRequest.error && (
        <div className="ck-tr-warn" role="alert">
          <CircleAlert size={14} strokeWidth={1.75} />
          <span>Could not read the threads: {pullRequest.error}</span>
        </div>
      )}
      {untriaged > 0 && (
        <div className="ck-tr-warn" role="status">
          <CircleAlert size={14} strokeWidth={1.75} />
          <span>
            <b>
              {untriaged} {untriaged === 1 ? "thread is" : "threads are"} not triaged yet.
            </b>
          </span>
          <span className="ck-spacer" />
          <button className="btn" disabled={!askToTriage} onClick={askToTriage}>
            Ask the session to triage
          </button>
        </div>
      )}
      {pullRequest.threads.map((thread) => (
        <ThreadRow key={thread.id} thread={thread} ticket={ticket} drafts={drafts} changeDraft={changeDraft} />
      ))}
    </section>
  );
}

function ThreadRow({ thread, ticket, drafts, changeDraft }: { thread: OpenThread; ticket: TicketDetail; drafts: ThreadDrafts; changeDraft: (thread: OpenThread, patch: ThreadDraft) => void }) {
  const verdict = shownVerdict(thread, ticket.pending_actions, drafts);
  const failures = ticket.failed_actions.filter((a) => a.target === thread.id);
  const where = `${thread.author} on ${lineLabel(thread)}`;
  const replyState = isWaitingForSession(thread, ticket.pending_actions) ? "waiting for the session" : thread.reply_posted ? "posted" : thread.reply ? "not posted" : "";
  return (
    <div className="ck-tr-thread">
      <div className="ck-tr-top">
        <span className="ck-tr-author">{thread.author}</span>
        <span className="ck-tr-where" title={thread.path}>
          {lineLabel(thread)}
        </span>
        <span className="ck-spacer" />
        {thread.severity && <span aria-label="Severity">{thread.severity}</span>}
      </div>
      <div className="ck-tr-excerpt">{thread.excerpt}</div>
      {isUntriaged(thread) ? (
        <span className="ck-tr-note">Not triaged yet: the session proposes a verdict on its next triage turn.</span>
      ) : (
        <>
          <div className="ck-tr-controls">
            <span className="ck-tr-seg" role="group" aria-label={`Verdict for ${where}`}>
              {verdicts.map((v) => (
                <button key={v.id} className={clsx(verdict === v.id && "on")} aria-pressed={verdict === v.id} onClick={() => changeDraft(thread, { verdict: v.id })}>
                  {v.label}
                </button>
              ))}
            </span>
            <span className="ck-tr-note">
              {thread.reason}
              {thread.fix_sha && <code> {thread.fix_sha.slice(0, 7)}</code>}
            </span>
          </div>
          {failures.map((failure) => (
            <div key={failure.kind} className="ck-tr-failed" role="alert">
              The session could not apply your {failure.kind === "set_verdict" ? "verdict" : "reply"}: {failure.note ?? "no reason given"}
            </div>
          ))}
          <div className="ck-tr-reply">
            <textarea rows={1} aria-label={`Reply to ${where}`} placeholder="No reply text yet" value={shownReply(thread, ticket.pending_actions, drafts)} onChange={(e) => changeDraft(thread, { reply: e.target.value })} />
            <span className={clsx("ck-tr-note", thread.reply_posted && "posted")}>{replyState}</span>
          </div>
        </>
      )}
    </div>
  );
}

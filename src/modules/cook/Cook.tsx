import clsx from "clsx";
import { CircleAlert, Ticket } from "lucide-react";
import { useEffect, useState } from "react";
import { rpc } from "../../api";
import { ago } from "../../lib";
import { useQuery } from "../../store";
import { PullRequestTab } from "./PullRequestTab";
import { ReviewTab } from "./ReviewTab";
import { TriageTab } from "./TriageTab";
import { cookChanged, isStageFilter, pullRequestLabel, stageLabel, stages, tabCounts, tabs, ticketsInStage, type StageFilter, type TabId } from "./model";
import type { ThreadDrafts } from "./triage";
import type { Stage, TicketDetail, TicketSummary } from "./types";

interface Props {
  spaceId: string;
  state: Record<string, unknown>;
  setState: (patch: Record<string, unknown>) => void;
}

function StageChip({ stage }: { stage: Stage }) {
  return <span className={clsx("ck-stage", stage)}>{stage}</span>;
}

export function Cook({ spaceId, state, setState }: Props) {
  useEffect(() => {
    rpc("cook.watch", { spaceId }).catch(() => {});
    return () => void rpc("cook.unwatch", { spaceId }).catch(() => {});
  }, [spaceId]);

  const list = useQuery<TicketSummary[]>("cook.tickets", { spaceId }, { live: false, reloadOn: cookChanged(spaceId) });
  const tickets = list.data ?? [];
  const filter: StageFilter = isStageFilter(state.stage) ? state.stage : "all";
  const shown = ticketsInStage(tickets, filter);
  const selected = shown.find((t) => t.folder === state.folder) ?? shown[0];

  return (
    <section className="ck" aria-label="Tickets">
      <div className="ck-list">
        <header className="ck-head" data-tauri-drag-region>
          <h2>Tickets</h2>
          <span className="ck-count">{tickets.length}</span>
        </header>
        <div className="ck-filters">
          {(["all", ...stages] as StageFilter[]).map((s) => (
            <button key={s} className={clsx("ck-chip", filter === s && "on")} aria-pressed={filter === s} onClick={() => setState({ stage: s })}>
              {s === "all" ? "All" : stageLabel(s)} <span>{ticketsInStage(tickets, s).length}</span>
            </button>
          ))}
        </div>
        <div className="ck-rows" role="listbox" aria-label="Tickets">
          {shown.map((t) => (
            <button key={t.folder} role="option" aria-selected={t.folder === selected?.folder} className={clsx("ck-row", t.folder === selected?.folder && "on")} onClick={() => setState({ folder: t.folder })}>
              <span className="ck-row-top">
                <span className="ck-key">{t.key ?? t.folder}</span>
                {t.error && (
                  <span className="ck-error-icon" role="img" aria-label="Unreadable file">
                    <CircleAlert size={13} strokeWidth={1.75} />
                  </span>
                )}
                {t.stage && <StageChip stage={t.stage} />}
              </span>
              <span className="ck-row-title">{t.title}</span>
              <span className="ck-row-meta">{pullRequestLabel(t.pull_request_count)}</span>
            </button>
          ))}
          {list.error && (
            <div className="ck-warn" role="alert">
              <CircleAlert size={14} strokeWidth={1.75} />
              <span>{list.error}</span>
            </div>
          )}
          {list.data && tickets.length === 0 && (
            <div className="ck-zero">
              <Ticket size={18} strokeWidth={1.5} />
              <b>No tickets yet</b>
              A ticket shows here once let-him-cook writes its .cook folder in a ticket folder of this space.
            </div>
          )}
          {tickets.length > 0 && shown.length === 0 && <div className="ck-zero">No ticket in this stage.</div>}
        </div>
        <footer className="ck-foot">
          Read from <code>&lt;ws&gt;/&lt;branch&gt;/.cook/</code>
        </footer>
      </div>
      <div className="ck-detail">{selected ? <Detail key={selected.folder} spaceId={spaceId} summary={selected} /> : <div className="ck-zero big">Pick a ticket to see where it stands.</div>}</div>
    </section>
  );
}

function Detail({ spaceId, summary }: { spaceId: string; summary: TicketSummary }) {
  const query = useQuery<TicketDetail>("cook.ticket", { spaceId, folder: summary.folder }, { live: false, reloadOn: cookChanged(spaceId) });
  const [tab, setTab] = useState<TabId>("review");
  const [triageDrafts, setTriageDrafts] = useState<ThreadDrafts>({});
  const ticket = query.data;
  const counts = ticket && tabCounts(ticket);

  return (
    <>
      <header className="ck-detail-head">
        <h3>{summary.title}</h3>
        <div className="ck-detail-sub">
          <span className="ck-key">{summary.key ?? summary.folder}</span>
          {summary.stage && <StageChip stage={summary.stage} />}
          <span>{pullRequestLabel(summary.pull_request_count)}</span>
          <span className="ck-spacer" />
          {summary.updated_at && <span title={summary.updated_at}>updated {ago(Date.parse(summary.updated_at))}</span>}
        </div>
      </header>
      {ticket?.errors.map((message) => (
        <div key={message} className="ck-warn" role="alert">
          <CircleAlert size={14} strokeWidth={1.75} />
          <span>{message}</span>
        </div>
      ))}
      <div className="ck-tabs" role="tablist">
        {tabs.map((t) => (
          <button key={t.id} role="tab" aria-selected={tab === t.id} className={clsx("ck-tab", tab === t.id && "on")} onClick={() => setTab(t.id)}>
            {t.label} {counts && <span>{counts[t.id]}</span>}
          </button>
        ))}
      </div>
      <div className="ck-pane" role="tabpanel" aria-label={tabs.find((t) => t.id === tab)?.label}>
        {ticket && tab === "review" && <ReviewTab spaceId={spaceId} ticket={ticket} />}
        {ticket && tab === "pr" && <PullRequestTab spaceId={spaceId} ticket={ticket} />}
        {ticket && tab === "triage" && <TriageTab spaceId={spaceId} ticket={ticket} drafts={triageDrafts} setDrafts={setTriageDrafts} reloadTicket={query.reload} />}
      </div>
    </>
  );
}

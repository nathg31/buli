import clsx from "clsx";
import { ClipboardList, MessageCircleQuestion } from "lucide-react";
import { useState } from "react";
import { rpc } from "../api";
import { choiceQuestions, joinAnswer, type ChoiceQuestion } from "../lib";
import { useStore } from "../store";
import type { JournalItem } from "../types";
import { Markdown } from "./Markdown";

export function ChoiceQuestions({ questions, onSend }: { questions: ChoiceQuestion[]; onSend: (answers: Record<string, string>) => void }) {
  const [picked, setPicked] = useState<Record<string, string[]>>({});
  const [own, setOwn] = useState<Record<string, string>>({});
  const answers = Object.fromEntries(questions.map((q) => [q.question, joinAnswer(q.options.map((o) => o.label).filter((label) => picked[q.question]?.includes(label)), own[q.question] ?? "")]));
  const pick = (q: ChoiceQuestion, label: string) => {
    const now = picked[q.question] ?? [];
    const next = q.multiSelect ? (now.includes(label) ? now.filter((l) => l !== label) : [...now, label]) : now[0] === label ? [] : [label];
    setPicked({ ...picked, [q.question]: next });
    if (!q.multiSelect) setOwn({ ...own, [q.question]: "" });
  };
  const write = (q: ChoiceQuestion, text: string) => {
    setOwn({ ...own, [q.question]: text });
    if (!q.multiSelect && text) setPicked({ ...picked, [q.question]: [] });
  };
  return (
    <>
      {questions.map((q) => (
        <div key={q.question} className="ask-choice">
          <div className="ask-head">
            {q.header && <b>{q.header}</b>}
            {q.multiSelect && <span className="ask-status">Pick any</span>}
          </div>
          <p className="ask-q">{q.question}</p>
          <div className="ask-options">
            {q.options.map((o) => (
              <button key={o.label} className={clsx("ask-opt", picked[q.question]?.includes(o.label) && "on")} aria-pressed={picked[q.question]?.includes(o.label) ?? false} onClick={() => pick(q, o.label)}>
                {o.label}
                {o.description && <small>{o.description}</small>}
              </button>
            ))}
          </div>
          <div className="ask-reply">
            <input value={own[q.question] ?? ""} onChange={(e) => write(q, e.target.value)} placeholder="Or write your own answer…" aria-label={`Your own answer to: ${q.question}`} />
          </div>
        </div>
      ))}
      <div className="ask-actions">
        <button className="btn sm primary" disabled={!Object.values(answers).every(Boolean)} onClick={() => onSend(answers)}>
          Send answers
        </button>
      </div>
    </>
  );
}

export function PlanChoices({ onApprove, onAskChanges, className = "ask-actions" }: { onApprove: () => void; onAskChanges: (note: string) => void; className?: string }) {
  const [changing, setChanging] = useState(false);
  const [note, setNote] = useState("");
  if (!changing)
    return (
      <div className={className}>
        <button className="btn sm primary" onClick={onApprove}>
          Approve plan
        </button>
        <button className="btn sm" onClick={() => setChanging(true)}>
          Ask for changes
        </button>
      </div>
    );
  return (
    <div className="ask-reply">
      <input autoFocus value={note} onChange={(e) => setNote(e.target.value)} placeholder="What should change?" aria-label="What should change?" onKeyDown={(e) => e.key === "Enter" && note.trim() && onAskChanges(note.trim())} />
      <button className="btn sm primary" disabled={!note.trim()} onClick={() => onAskChanges(note.trim())}>
        Send changes
      </button>
    </div>
  );
}

export function ChoiceCard({ it }: { it: JournalItem }) {
  const { act } = useStore();
  const p = it.payload;
  const answers = (p.answers ?? {}) as Record<string, string>;
  return (
    <div className={clsx("ask-card", p.status)} data-seq={it.seq} role="group" aria-label="Questions from Claude">
      <div className="ask-head">
        <MessageCircleQuestion size={14} strokeWidth={1.75} />
        Claude is asking
        {p.status === "denied" && <span className="ask-status">Declined</span>}
        {p.status === "expired" && <span className="ask-status">Expired</span>}
      </div>
      {p.status === "pending" ? (
        <ChoiceQuestions questions={choiceQuestions(p.input)} onSend={(chosen) => act(rpc("permission.answer", { id: p.requestId, allow: true, answers: chosen }))} />
      ) : (
        choiceQuestions(p.input).map((q) => (
          <div key={q.question} className="ask-choice">
            <p className="ask-q">{q.question}</p>
            {answers[q.question] && (
              <div className="ask-answer">
                <span>Your answer</span> {answers[q.question]}
              </div>
            )}
          </div>
        ))
      )}
    </div>
  );
}

export function PlanCard({ it }: { it: JournalItem }) {
  const { act } = useStore();
  const p = it.payload;
  const answer = (allow: boolean, message?: string) => act(rpc("permission.answer", { id: p.requestId, allow, message }));
  return (
    <div className={clsx("ask-card", p.status)} data-seq={it.seq} role="group" aria-label="Plan to approve">
      <div className="ask-head">
        <ClipboardList size={14} strokeWidth={1.75} />
        Plan to approve
        {p.status === "allowed" && <span className="ask-status">Approved</span>}
        {p.status === "denied" && <span className="ask-status">Changes asked</span>}
        {p.status === "expired" && <span className="ask-status">Expired</span>}
      </div>
      <Markdown className="ask-q md" text={String(p.input?.plan ?? "")} />
      {p.note && (
        <div className="ask-answer">
          <span>Your changes</span> {p.note}
        </div>
      )}
      {p.status === "pending" && <PlanChoices onApprove={() => answer(true)} onAskChanges={(note) => answer(false, note)} />}
    </div>
  );
}

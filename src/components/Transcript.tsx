import { ExcerptChip } from "./ExcerptChip";
import clsx from "clsx";
import { ChevronRight, FilePen, FileText, LayoutTemplate, ListChecks, Search, ShieldQuestion, Terminal, Wrench } from "lucide-react";
import { memo, useEffect, useMemo, useState } from "react";
import { rpc, statPaths } from "../api";
import { choiceTool, duration, groupTranscript, layoutQuestion, planTool, type ToolStep } from "../lib";
import { useStore } from "../store";
import { phases, type Attachment, type Excerpt, type JournalItem, type Remember } from "../types";
import { AttachmentChip } from "./AttachmentChip";
import { ChoiceCard, PlanCard } from "./InteractiveCards";
import { Markdown } from "./Markdown";

const toolIcon = { read: FileText, edit: FilePen, bash: Terminal, search: Search, other: Wrench, note: Wrench, asked: ShieldQuestion };

export const Transcript = memo(function Transcript({ items, busy = true, onOpenArtifact, onResume }: { items: JournalItem[]; busy?: boolean; onOpenArtifact: (id: string | undefined, kind: string) => void; onResume: () => void }) {
  const blocks = groupTranscript(items);
  // The row of work still in progress: the last one, with nothing after it but requests waiting on the user.
  let live = -1;
  if (busy)
    for (let i = blocks.length - 1; i >= 0; i--) {
      const b = blocks[i];
      if (b.type === "tools") {
        live = i;
        break;
      }
      if (!(b.item.kind === "permission" && b.item.payload.status === "pending")) break;
    }
  const missing = useMissing(items);
  return (
    <>
      {blocks.map((b, i) => {
        if (b.type === "tools") return <ToolsBlock key={`t${b.seq}`} steps={b.steps} last={i === live} />;
        return <Row key={b.item.seq} it={b.item} missing={missing} onOpenArtifact={onOpenArtifact} onResume={onResume} />;
      })}
    </>
  );
});

/** Paths attached to sent messages that are no longer on disk (moved, deleted, purged). Checked once per set of paths. */
function useMissing(items: JournalItem[]): Set<string> {
  const key = useMemo(() => {
    const paths = new Set<string>();
    for (const it of items) if (it.kind === "user") for (const a of (it.payload.attachments ?? []) as Attachment[]) paths.add(a.path);
    return [...paths].sort().join("\n");
  }, [items]);
  const [missing, setMissing] = useState<Set<string>>(() => new Set());
  useEffect(() => {
    if (!key) return;
    const paths = key.split("\n");
    let live = true;
    statPaths(paths)
      .then((found) => {
        const there = new Set(found.map((f) => f.path));
        if (live) setMissing(new Set(paths.filter((p) => !there.has(p))));
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [key]);
  return missing;
}

/** "Ran pnpm test" → "Running pnpm test", for the step in progress. */
const progressive = (label: string) =>
  label.replace(/^(Ran|Wrote|Read|Edited|Searched|Looked|Updated) /, (_, v: string) => `${{ Ran: "Running", Wrote: "Writing", Read: "Reading", Edited: "Editing", Searched: "Searching", Looked: "Looking", Updated: "Updating" }[v]} `);

/** Everything Claude did in one go, as a single row: the step in progress and a clock; the steps on demand. */
function ToolsBlock({ steps, last }: { steps: ToolStep[]; last: boolean }) {
  const actions = steps.filter((s) => s.kind !== "note" && s.kind !== "asked");
  const asked = steps.length - actions.length - steps.filter((s) => s.kind === "note").length;
  const running = last && actions.some((s) => s.status === "running");
  const [open, setOpen] = useState(false);
  const [detail, setDetail] = useState<string>();
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (!running) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [running]);
  const errors = actions.filter((s) => s.status === "error").length;
  const current = [...actions].reverse().find((s) => s.status === "running") ?? actions[actions.length - 1] ?? steps[steps.length - 1];
  const start = steps[0].ts;
  const end = running ? now : Math.max(...steps.map((s) => s.endTs ?? s.ts));
  return (
    <div className={clsx("tools-block", running && "running")} data-seq={steps[0].seq} data-asked={asked}>
      <button className="tools-head" onClick={() => setOpen(!open)} aria-expanded={open}>
        {running ? <span className="spin-dot" /> : <ListChecks size={14} strokeWidth={1.75} />}
        <span className="tools-label">{running ? progressive(current.label) : current.label}</span>
        {!running && (
          <span className="steps-n">
            {actions.length} step{actions.length === 1 ? "" : "s"}
            {errors > 0 && ` · ${errors} failed`}
          </span>
        )}
        <span className="count">{duration(Math.max(0, end - start))}</span>
        <ChevronRight size={13} className={open ? "chev open" : "chev"} />
      </button>
      {open && (
        <div className="tools-body">
          {steps.map((s) => {
            if (s.kind === "note")
              return (
                <div key={s.id} className="tool-note">
                  {s.arg}
                </div>
              );
            if (s.kind === "asked")
              return (
                <div key={s.id} className={clsx("tool-note asked", s.status)}>
                  <ShieldQuestion size={13} strokeWidth={1.75} />
                  {s.label}
                </div>
              );
            const I = toolIcon[s.kind];
            const shown = detail === s.id;
            return (
              <div key={s.id} className={clsx("tool-step", s.status)}>
                <button className="tool" onClick={() => setDetail(shown ? undefined : s.id)} aria-expanded={shown}>
                  {s.status === "running" && running ? <span className="spin-dot" /> : <I size={13} strokeWidth={1.75} />}
                  <span className="label">{s.status === "running" && running ? progressive(s.label) : s.label}</span>
                  {s.status === "error" && <span className="failed">failed</span>}
                  <ChevronRight size={12} className={shown ? "chev open" : "chev"} />
                </button>
                {shown && (
                  <pre className="tool-detail">
                    <b>{s.name}</b> {s.arg}
                  </pre>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

function Row({ it, missing, onOpenArtifact, onResume }: { it: JournalItem; missing: Set<string>; onOpenArtifact: (id: string | undefined, kind: string) => void; onResume: () => void }) {
  const p = it.payload;
  const { act } = useStore();
  switch (it.kind) {
    case "user": {
      const att = (p.attachments ?? []) as Attachment[];
      return (
        <div className="m-user" data-seq={it.seq}>
          {p.text}
          {(p.excerpts?.length ?? 0) > 0 && (
            <div className="m-excerpts" aria-label="Code excerpts">
              {(p.excerpts as Excerpt[]).map((e, i) => (
                <ExcerptChip key={i} e={e} />
              ))}
            </div>
          )}
          {att.length > 0 && (
            <div className={clsx("m-attachments", !p.text && "only")} aria-label="Attached files">
              {att.map((a) =>
                missing.has(a.path) ? (
                  <AttachmentChip key={a.path} a={a} compact missing />
                ) : (
                  <AttachmentChip key={a.path} a={a} compact onOpen={() => act(rpc("files.reveal", { abs: a.path }))} />
                ),
              )}
            </div>
          )}
        </div>
      );
    }
    case "text":
      return (
        <div className={clsx("m-text", p.streaming && "streaming")} data-seq={it.seq}>
          <Markdown text={p.text ?? ""} />
        </div>
      );
    case "system":
      return (
        <div className="m-system" data-seq={it.seq}>
          <span>{p.text}</span>
          {p.resume && (
            <button className="btn sm" onClick={onResume}>
              Resume
            </button>
          )}
        </div>
      );
    case "error":
      return (
        <div className="m-error" data-seq={it.seq} role="alert">
          {p.text}
        </div>
      );
    case "result":
      return (
        <div className="files-row" data-seq={it.seq}>
          <span className="d">
            {p.status === "interrupted" ? "Stopped" : p.status === "error" ? "Failed" : "Done"}
            {p.durationMs ? ` in ${duration(p.durationMs)}` : ""}
            {typeof p.cost === "number" && p.cost > 0 ? ` · $${p.cost.toFixed(2)}` : ""}
          </span>
        </div>
      );
    case "artifact": {
      const I = p.kind === "design" ? LayoutTemplate : FileText;
      return (
        <button className="art-ref" data-seq={it.seq} onClick={() => onOpenArtifact(p.artifactId, p.kind)}>
          <span className="ic">
            <I size={14} strokeWidth={1.75} />
          </span>
          <span>
            <div className="t">{p.title}</div>
            <div className="s">{[p.group, p.note].filter(Boolean).join(" · ")}</div>
          </span>
          <span className="open">Open</span>
        </button>
      );
    }
    case "gate": {
      const label = phases.find((x) => x.id === p.phase)?.label ?? p.phase;
      const text = p.status === "requested" ? `${label} is ready for your approval` : p.status === "approved" ? `${label} approved${p.committed ? " · artifacts committed" : ""}` : `Changes requested on ${label}${p.note ? ` — ${p.note}` : ""}`;
      return (
        <div className={clsx("m-system", p.status === "requested" && "strong")} data-seq={it.seq}>
          <span>{text}</span>
        </div>
      );
    }
    case "permission":
      if (p.tool === choiceTool) return <ChoiceCard it={it} />;
      if (p.tool === planTool) return <PlanCard it={it} />;
      return <PermissionCard it={it} />;
    case "question":
      return <QuestionCard it={it} />;
    default:
      return null;
  }
}

function PermissionCard({ it }: { it: JournalItem }) {
  const { act } = useStore();
  const p = it.payload;
  const input = p.input ?? {};
  const detail = input.command ?? input.file_path ?? input.url ?? input.pattern ?? p.description ?? "";
  const answer = (allow: boolean, remember?: "rules" | "edits" | "auto") => act(rpc("permission.answer", { id: p.requestId, allow, remember }));
  const done = p.status === "allowed" ? (p.remembered === "rules" ? "Always allowed" : p.remembered === "edits" ? "Allowed, edits accepted" : "Allowed") : p.status === "denied" ? "Denied" : "Expired";
  return (
    <div className={clsx("ask-card", p.status)} data-seq={it.seq} role="group" aria-label="Permission request">
      <div className="ask-head">
        <ShieldQuestion size={14} strokeWidth={1.75} />
        Claude wants to use <b>{p.tool}</b>
        {p.status !== "pending" ? <span className="ask-status">{done}</span> : p.clickLabel && <span className="ask-status">{p.clickLabel}</span>}
      </div>
      {detail && <pre className="ask-detail">{String(detail)}</pre>}
      {input.content && typeof input.content === "string" && <pre className="ask-detail dim">{input.content.slice(0, 600)}</pre>}
      {p.status === "pending" && <PermissionChoices remember={p.remember} gated={Boolean(p.clickLabel)} answer={answer} />}
    </div>
  );
}

/** Allow once, allow and remember (when Claude offers something to remember), or deny. */
export function PermissionChoices({ remember, gated, answer, className = "ask-actions" }: { remember?: Remember; gated?: boolean; answer: (allow: boolean, remember?: "rules" | "edits" | "auto") => void; className?: string }) {
  const rules = remember?.rules ?? [];
  return (
    <>
      <div className={clsx(className, "wrap")}>
        <button className="btn sm primary" onClick={() => answer(true)}>
          Allow once
        </button>
        {rules.length > 0 && (
          <button className="btn sm" onClick={() => answer(true, "rules")}>
            Always allow
          </button>
        )}
        {remember?.edits && (
          <button className="btn sm" onClick={() => answer(true, "edits")}>
            Allow all edits
          </button>
        )}
        {!gated && (
          <button className="btn sm" onClick={() => answer(true, "auto")} title="Switches this session to Auto: Claude works without asking, and its safety checks stop what looks risky">
            Don’t ask again
          </button>
        )}
        <button className="btn sm" onClick={() => answer(false)}>
          Deny
        </button>
      </div>
      {rules.length > 0 && (
        <p className="ask-hint">
          Always allow keeps {rules.map((r, i) => (
            <span key={r}>
              {i > 0 && ", "}
              <code>{r}</code>
            </span>
          ))}{" "}
          for every session of this project. You can remove it in Settings.
        </p>
      )}
      {remember?.edits && <p className="ask-hint">Allow all edits lets this session change files without asking. Commands still ask.</p>}
    </>
  );
}

function QuestionCard({ it }: { it: JournalItem }) {
  const { act } = useStore();
  const p = it.payload;
  const [text, setText] = useState("");
  const answer = (a: string) => a.trim() && act(rpc("question.answer", { id: p.id, answer: a.trim() }));
  return (
    <div className={clsx("ask-card", p.answer ? "answered" : "pending")} data-seq={it.seq} role="group" aria-label="Question from Claude">
      <div className="ask-head">Claude is asking</div>
      <Markdown className="ask-q md" text={layoutQuestion(p.text ?? "")} />
      {p.answer ? (
        <div className="ask-answer">
          <span>Your answer</span> {p.answer}
        </div>
      ) : (
        <>
          <div className="ask-options">
            {(p.options ?? []).map((o: string, i: number) => (
              <button key={o} className="ask-opt" onClick={() => answer(o)}>
                <span className="n">{i + 1}</span>
                {o}
              </button>
            ))}
          </div>
          <div className="ask-reply">
            <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Or write your own answer…" aria-label="Your answer" onKeyDown={(e) => e.key === "Enter" && answer(text)} />
            <button className="btn sm primary" disabled={!text.trim()} onClick={() => answer(text)}>
              Send
            </button>
          </div>
        </>
      )}
    </div>
  );
}

import clsx from "clsx";
import { ArrowUpRight, Check, CircleAlert, FileCheck2, GitMerge, Inbox, MessageCircleQuestion, Palette, RotateCw, ShieldQuestion, Sparkles, Wrench } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { rpc } from "../api";
import { choiceQuestions, choiceTool, layoutQuestion, planTool, relTime } from "../lib";
import { useQuery, useStore } from "../store";
import type { Artifact, AttentionItem, AttentionKind, Family, Phase, Project } from "../types";
import { familyIcons } from "./Avatar";
import { ChoiceQuestions, PlanChoices } from "./InteractiveCards";
import { Markdown } from "./Markdown";
import { PermissionChoices } from "./Transcript";

const kindIcon: Record<AttentionKind, typeof Inbox> = {
  permission: ShieldQuestion,
  question: MessageCircleQuestion,
  error: CircleAlert,
  gate: FileCheck2,
  merge: GitMerge,
  design: Palette,
  read: Sparkles,
};
const kindLabel: Record<AttentionKind, string> = {
  permission: "Permission needed",
  question: "Claude is asking",
  error: "Failed",
  gate: "Phase to approve",
  merge: "Review to approve",
  design: "Design to approve",
  read: "Answer ready",
};

const attentionIcon = (it: AttentionItem) => (it.permission?.tool === choiceTool ? MessageCircleQuestion : it.permission?.tool === planTool ? FileCheck2 : kindIcon[it.kind]);
const attentionLabel = (it: AttentionItem) => (it.permission?.clickLabel ?? (it.permission?.tool === choiceTool ? "Claude is asking" : it.permission?.tool === planTool ? "Plan to approve" : kindLabel[it.kind]));

/** Everything that is blocked on you, across the project — each item can be resolved right here. */
export function ReviewInbox({ project, families, onOpen }: { project: Project; families: Family[]; onOpen: (sessionId: string, phase?: Phase) => void }) {
  const q = useQuery<AttentionItem[]>("attention.list", { projectId: project.id });
  const items = q.data ?? [];
  const [space, setSpace] = useState<string>("all");
  const shown = items.filter((i) => space === "all" || i.session.familyId === space);
  const [selId, setSelId] = useState<string>();
  const sel = shown.find((i) => i.id === selId) ?? shown[0];
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    listRef.current?.querySelector(".ib-row.on")?.scrollIntoView({ block: "nearest" });
  }, [sel?.id]);

  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement;
      if (t.tagName === "TEXTAREA" || t.tagName === "INPUT" || document.querySelector(".overlay")) return;
      const i = shown.findIndex((x) => x.id === sel?.id);
      if (e.key === "ArrowDown" || e.key === "j") {
        e.preventDefault();
        setSelId(shown[Math.min(shown.length - 1, i + 1)]?.id);
      }
      if (e.key === "ArrowUp" || e.key === "k") {
        e.preventDefault();
        setSelId(shown[Math.max(0, i - 1)]?.id);
      }
      if (e.key === "Enter" && sel && !e.metaKey) onOpen(sel.session.id, phaseFor(sel));
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  });

  // Keep the selection on the neighbour when the current item is resolved.
  const advance = () => {
    const i = shown.findIndex((x) => x.id === sel?.id);
    setSelId((shown[i + 1] ?? shown[i - 1])?.id);
  };

  const spaces = families.filter((f) => items.some((i) => i.session.familyId === f.id));

  return (
    <section className="inbox" aria-label="Needs review">
      <div className="ib-list">
        <header className="ib-head" data-tauri-drag-region>
          <h2>Needs review</h2>
          <span className="ib-count">{items.length}</span>
        </header>
        <div className="ib-filters">
          <button className={clsx("ib-chip", space === "all" && "on")} onClick={() => setSpace("all")}>
            All <span>{items.length}</span>
          </button>
          {spaces.map((f) => {
            const I = familyIcons[f.icon] ?? familyIcons.folder;
            return (
              <button key={f.id} className={clsx("ib-chip", space === f.id && "on")} onClick={() => setSpace(f.id)}>
                <I size={12} strokeWidth={1.75} />
                {f.name} <span>{items.filter((i) => i.session.familyId === f.id).length}</span>
              </button>
            );
          })}
        </div>
        <div className="ib-rows" ref={listRef} role="listbox" aria-label="Items waiting on you">
          {shown.map((it) => {
            const I = attentionIcon(it);
            return (
              <button key={it.id} role="option" aria-selected={it.id === sel?.id} className={clsx("ib-row", it.id === sel?.id && "on", it.kind)} onClick={() => setSelId(it.id)}>
                <span className="ib-ic">
                  <I size={14} strokeWidth={1.75} />
                </span>
                <span className="ib-main">
                  <span className="ib-top">
                    <span className="ib-title">{it.session.title}</span>
                    <span className="ib-age">{relTime(it.session.updatedAt)}</span>
                  </span>
                  <span className="ib-ask">{it.ask}</span>
                  <span className="ib-meta">
                    {attentionLabel(it)} · {it.session.familyName} · {it.session.sectionStage ? `v${it.session.sectionTitle}` : it.session.sectionTitle}
                  </span>
                </span>
              </button>
            );
          })}
          {q.data && shown.length === 0 && (
            <div className="ib-zero">
              <Check size={18} />
              <b>All clear</b>
              Nothing is waiting on you{space !== "all" ? " in this space" : ""}.
            </div>
          )}
        </div>
        <div className="ib-keys">
          <kbd>↑↓</kbd> move <kbd>↵</kbd> open session
        </div>
      </div>

      <div className="ib-detail">
        {sel ? (
          <Detail key={sel.id} it={sel} onOpen={() => onOpen(sel.session.id, phaseFor(sel))} advance={advance} />
        ) : (
          <div className="ib-zero big">
            <Inbox size={22} strokeWidth={1.5} />
            <b>Inbox zero</b>
            Every session is moving on its own.
          </div>
        )}
      </div>
    </section>
  );
}

const phaseFor = (it: AttentionItem): Phase | undefined => (it.kind === "merge" ? "review" : it.kind === "design" ? "design" : (it.session.phase ?? undefined));

function Detail({ it, onOpen, advance }: { it: AttentionItem; onOpen: () => void; advance: () => void }) {
  const { act } = useStore();
  const [text, setText] = useState("");
  const [changing, setChanging] = useState(false);
  const I = attentionIcon(it);
  const sid = it.session.id;
  /** Run an action; on success move on to the next item. */
  const go = async (p: Promise<unknown>, ok?: string) => {
    const r = await act(p.then(() => true), ok);
    if (r) advance();
  };

  return (
    <div className="ib-d">
      <header className="ib-d-head">
        <span className={clsx("ib-kind", it.kind)}>
          <I size={13} strokeWidth={1.75} /> {attentionLabel(it)}
        </span>
        <h3>{it.session.title}</h3>
        <div className="ib-d-sub">
          {it.session.familyName} · {it.session.sectionStage ? `v${it.session.sectionTitle}` : it.session.sectionTitle}
          {it.session.branch && (
            <>
              {" "}
              · <span className="mono">{it.session.branch}</span>
            </>
          )}
          <button className="ib-open" onClick={onOpen}>
            Open session <ArrowUpRight size={12} />
          </button>
        </div>
      </header>

      <div className="ib-d-body">
        {it.kind === "permission" && it.permission?.tool === choiceTool && (
          <ChoiceQuestions questions={choiceQuestions(it.permission.input)} onSend={(answers) => go(rpc("permission.answer", { id: it.permission!.id, allow: true, answers }), "Answers sent — Claude resumed")} />
        )}

        {it.kind === "permission" && it.permission?.tool === planTool && (
          <>
            <div className="ib-quote">
              <Sparkles size={13} />
              <Markdown className="ib-md ib-q" text={String(it.permission.input.plan ?? "")} />
            </div>
            <PlanChoices
              className="ib-actions"
              onApprove={() => go(rpc("permission.answer", { id: it.permission!.id, allow: true }), "Plan approved — Claude continues")}
              onAskChanges={(note) => go(rpc("permission.answer", { id: it.permission!.id, allow: false, message: note }), "Changes sent — Claude revises the plan")}
            />
          </>
        )}

        {it.kind === "permission" && it.permission && it.permission.tool !== choiceTool && it.permission.tool !== planTool && (
          <>
            <p className="ib-p">
              Claude wants to use <b>{it.permission.tool}</b>.
            </p>
            <pre className="ib-log">{String(it.permission.input.command ?? it.permission.input.file_path ?? it.permission.description ?? JSON.stringify(it.permission.input, null, 2))}</pre>
            <PermissionChoices
              className="ib-actions"
              remember={it.permission.remember}
              gated={Boolean(it.permission.clickLabel)}
              answer={(allow, remember) => go(rpc("permission.answer", { id: it.permission!.id, allow, remember }), !allow ? "Denied" : remember === "rules" ? "Always allowed in this project" : remember === "edits" ? "Edits allowed for this session" : remember === "auto" ? "This session no longer asks" : "Allowed — Claude continues")}
            />
          </>
        )}

        {it.kind === "question" && it.question && (
          <>
            <div className="ib-quote">
              <Sparkles size={13} />
              <Markdown className="ib-md ib-q" text={layoutQuestion(it.question.text)} />
            </div>
            <div className="ask-options">
              {it.question.options.map((o, i) => (
                <button key={o} className="ask-opt" onClick={() => go(rpc("question.answer", { id: it.question!.id, answer: o }), "Answer sent — Claude resumed")}>
                  <span className="n">{i + 1}</span>
                  {o}
                </button>
              ))}
            </div>
            <ReplyBox placeholder="Or write your own answer…" value={text} onChange={setText} onSend={() => go(rpc("question.answer", { id: it.question!.id, answer: text.trim() }), "Answer sent — Claude resumed")} label="Send answer" />
          </>
        )}

        {it.kind === "error" && it.error && (
          <>
            <p className="ib-p">{it.error.summary}</p>
            {it.error.log.length > 0 && (
              <div className="ib-log">
                {it.error.log.map((l, i) => (
                  <div key={i}>{l}</div>
                ))}
              </div>
            )}
            <div className="ib-actions">
              <button className="btn sm primary" onClick={() => go(rpc("session.send", { id: sid, text: "The last turn failed. Look at what went wrong, fix it, and continue." }), "Claude is retrying")}>
                <RotateCw size={12} /> Ask Claude to fix and retry
              </button>
              <button className="btn sm" onClick={() => go(rpc("session.update", { id: sid, status: "idle" }), "Dismissed")}>
                Dismiss
              </button>
            </div>
          </>
        )}

        {it.kind === "gate" && (
          <>
            {(it.artifacts ?? []).map((a) => (
              <DocPreview key={a.id} a={a} />
            ))}
            {(it.artifacts ?? []).length === 0 && <p className="ib-p muted">Claude asked for approval without saving a document for this phase. Open the session to see the conversation.</p>}
            {changing ? (
              <ReplyBox placeholder="What should change?" value={text} onChange={setText} onSend={() => go(rpc("gate.requestChanges", { sessionId: sid, note: text.trim() }), "Changes requested")} label="Send to Claude" autoFocus />
            ) : (
              <div className="ib-actions">
                <button className="btn sm primary" onClick={() => go(rpc("gate.approve", { sessionId: sid }), "Approved — next phase started")}>
                  <Check size={12} strokeWidth={2} /> Approve
                </button>
                <button className="btn sm" onClick={() => setChanging(true)}>
                  Request changes
                </button>
              </div>
            )}
          </>
        )}

        {it.kind === "merge" && it.review && <MergeDetail it={it} go={go} />}

        {it.kind === "design" && it.artifact && (
          <>
            <div className="ib-frame">
              <iframe title={it.artifact.title} srcDoc={it.artifact.versions.at(-1)?.content ?? ""} sandbox="" />
            </div>
            <p className="ib-note">
              <b>v{it.artifact.versions.at(-1)?.v}</b> {it.artifact.versions.at(-1)?.note}
            </p>
            {changing ? (
              <ReplyBox placeholder="What should change?" value={text} onChange={setText} onSend={() => go(rpc("artifact.setStatus", { id: it.artifact!.id, status: "changes", note: text.trim() }), "Change request sent")} label="Send to Claude" autoFocus />
            ) : (
              <div className="ib-actions">
                <button className="btn sm primary" onClick={() => go(rpc("artifact.setStatus", { id: it.artifact!.id, status: "approved" }), `Approved “${it.artifact!.title}”`)}>
                  <Check size={12} strokeWidth={2} /> Approve
                </button>
                <button className="btn sm" onClick={() => setChanging(true)}>
                  Request changes
                </button>
              </div>
            )}
          </>
        )}

        {it.kind === "read" && (
          <>
            <div className="ib-quote">
              <Sparkles size={13} />
              <div className="ib-md">
                <Markdown text={it.reply ?? "Claude finished this session."} />
              </div>
            </div>
            <ReplyBox
              placeholder="Follow up…"
              value={text}
              onChange={setText}
              onSend={() => go(rpc("session.send", { id: sid, text: text.trim() }), "Follow-up sent")}
              label="Send"
              extra={
                <>
                  <button className="btn sm" onClick={() => go(rpc("session.update", { id: sid, unread: false }), "Marked as read")}>
                    Mark as read
                  </button>
                  <button className="btn sm" onClick={() => go(rpc("session.update", { id: sid, status: "done", unread: false }), "Marked as done")}>
                    <Check size={12} strokeWidth={2} /> Done
                  </button>
                </>
              }
            />
          </>
        )}
      </div>
    </div>
  );
}

function DocPreview({ a }: { a: Artifact }) {
  const v = a.versions.at(-1);
  if (!v) return null;
  return (
    <article className="artifact">
      <header>
        <span className="af">{a.title}</span>
        <span className="spacer" />
        <span className="wait">v{v.v}</span>
      </header>
      <div className="ab">
        <Markdown text={v.content} />
      </div>
    </article>
  );
}

function MergeDetail({ it, go }: { it: AttentionItem; go: (p: Promise<unknown>, ok?: string) => Promise<void> }) {
  const { act } = useStore();
  const r = it.review!;
  const sid = it.session.id;
  const results = r.e2e?.results ?? [];
  const e2eFail = results.filter((t) => t.result === "fail").length;
  const high = r.findings.filter((f) => f.severity === "high").length;
  const done = r.manual.filter((m) => m.doneAt).length;
  const left = r.manual.length - done;
  const [openTest, setOpenTest] = useState<string | undefined>(r.manual.find((m) => !m.doneAt)?.id);
  const e2eText = !r.e2e ? "E2E not run" : r.e2e.status === "running" ? "E2E running" : r.e2e.status === "skipped" ? "E2E not set up" : r.e2e.status === "stopped" ? "E2E skipped" : results.length ? `E2E ${results.filter((t) => t.result === "pass").length}/${results.length}` : `E2E ${r.e2e.status}`;

  return (
    <>
      <div className="ib-stats">
        <span className={e2eFail || r.e2e?.status === "failed" ? "bad" : r.e2e?.status === "passed" ? "ok" : "warn"}>{e2eText}</span>
        <span className={high ? "bad" : "ok"}>
          {r.hasReport ? `${r.findings.length} findings` : "No report yet"}
          {high > 0 && ` · ${high} high`}
        </span>
        <span className={left ? "warn" : "ok"}>
          Manual {done}/{r.manual.length}
        </span>
      </div>

      {(e2eFail > 0 || high > 0) && (
        <div className="ib-warn">
          <span>
            {e2eFail > 0 && `${e2eFail} e2e test failing. `}
            {high > 0 && `${high} high-severity finding: ${r.findings.find((f) => f.severity === "high")!.title}.`}
          </span>
          <button className="btn sm" onClick={() => go(rpc("session.send", { id: sid, text: "Fix the high-severity review findings and any failing end-to-end test, then update the review report." }), "Sent to Claude")}>
            <Wrench size={12} /> Ask Claude to fix
          </button>
        </div>
      )}

      {r.manual.length > 0 && (
        <div className="ib-tests">
          {r.manual.map((m, i) => {
            const isDone = !!m.doneAt;
            const open = openTest === m.id;
            return (
              <div key={m.id} className={clsx("ib-test", isDone && "done")}>
                <div className="ib-test-head">
                  <button className={clsx("check-box", isDone && "on")} role="checkbox" aria-checked={isDone} aria-label={`${m.title} — ${isDone ? "done" : "to do"}`} onClick={() => act(rpc("manual.toggle", { id: m.id }))}>
                    {isDone && <Check size={11} strokeWidth={2.5} />}
                  </button>
                  <button className="ib-test-title" onClick={() => setOpenTest(open ? undefined : m.id)} aria-expanded={open}>
                    <span className="num">#{i + 1}</span>
                    <span className="tt">{m.title}</span>
                    {m.platform && (
                      <span className="plat" title={m.platform}>
                        {m.platform}
                      </span>
                    )}
                  </button>
                </div>
                {open && (
                  <ol className="ib-steps">
                    {m.steps.map((s) => (
                      <li key={s}>{s}</li>
                    ))}
                    <li className="exp">Expect: {m.expect.join(" ")}</li>
                  </ol>
                )}
              </div>
            );
          })}
        </div>
      )}

      <div className="ib-actions">
        <button className="btn sm primary" disabled={left > 0} onClick={() => go(rpc("gate.approve", { sessionId: sid }), "Review approved — moving to Summary")} title={left ? "Finish the manual tests first" : ""}>
          <Check size={12} strokeWidth={2} /> Approve review
        </button>
        {left > 0 && (
          <span className="ib-hint">
            {left} manual test{left > 1 ? "s" : ""} left
          </span>
        )}
      </div>
    </>
  );
}

function ReplyBox({ value, onChange, onSend, placeholder, label, extra, autoFocus }: { value: string; onChange: (v: string) => void; onSend: () => void; placeholder: string; label: string; extra?: React.ReactNode; autoFocus?: boolean }) {
  return (
    <div className="ib-reply">
      <textarea
        rows={3}
        value={value}
        autoFocus={autoFocus}
        placeholder={placeholder}
        aria-label={placeholder}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && e.metaKey && !e.ctrlKey && value.trim()) {
            e.preventDefault();
            onSend();
          }
        }}
      />
      <div className="ib-reply-bar">
        {extra}
        <span className="spacer" />
        <span className="ib-hint">⌘↵</span>
        <button className="btn sm primary" disabled={!value.trim()} onClick={onSend}>
          {label}
        </button>
      </div>
    </div>
  );
}

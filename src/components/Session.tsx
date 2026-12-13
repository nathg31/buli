import clsx from "clsx";
import { Archive, ArchiveRestore, Check, ChevronDown, Diff, FileText, Paperclip, FolderGit2, FolderSearch, GitBranch, ListTree, Lock, MessageSquare, Milestone, PanelRight, Pencil, Plus, Trash2, Zap } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { rpc } from "../api";
import { onAttach } from "../attachBus";
import { buildCommands } from "../commands";
import { duration, liveActivity, waitingLabel } from "../lib";
import { archiveSession, restoreSession } from "../sessionActions";
import { useJournal, useQuery, useStore } from "../store";
import { useFileDrop } from "../useFileDrop";
import { phases, stageLabel, threadLabel, type Artifact, type Attachment, type Family, type FileChange, type Phase, type Review, type Section, type Session, type SessionInfo, type Thread } from "../types";
import { openSide } from "../sideBus";
import { ContextRow, ContextView, useContextUsage } from "./ContextView";
import { ArtifactViewer } from "./ArtifactViewer";
import { familyIcons } from "./Avatar";
import { Composer, type ComposerDrop } from "./Composer";
import { DeleteSessionDialog } from "./DeleteSessionDialog";
import { useModules } from "../modules/host";
import { Markdown } from "./Markdown";
import { CodeReview } from "./ManualReview";
import { ReviewView } from "./ReviewView";
import { SummaryView } from "./SummaryView";
import { Transcript } from "./Transcript";

const placeholders: Record<Phase, string> = {
  plan: "Describe the idea or problem — Claude asks questions, then drafts intent.md",
  design: "Add constraints — Claude writes spec.md and mockups",
  build: "Ask for a change — Claude proposes plan.md before touching code",
  review: "Reply to a review finding or request a fix",
  summary: "Edit the summary or ask for a release-note version",
};


const docKind: Partial<Record<Phase, Artifact["kind"]>> = { plan: "intent", design: "spec", build: "plan" };


export function SessionView({
  ws,
  family,
  section,
  rightOpen,
  onToggleRight,
  onFamily,
  onDesignMode,
  onDeleted,
  jump,
  autoFocus,
  onOpenFile,
}: {
  ws: Session;
  family: Family;
  section: Section;
  rightOpen: boolean;
  onToggleRight: () => void;
  onFamily: () => void;
  onDesignMode?: (on: boolean) => void;
  onDeleted: () => void;
  /** Open the issue this session was started from. */
  /** Open on a phase and flash a message (from search or the inbox). */
  jump?: { phase?: Phase | null; seq?: number; n: number };
  /** Just created: put the cursor in the message box. */
  autoFocus?: boolean;
  /** Open a file of this session's checkout in the IDE, at a line. */
  onOpenFile?: (path: string, line?: number) => void;
}) {
  const { act, toast } = useStore();
  // `dev`: a session that moves through the phases. A fast-track one in a Development space has
  // none (phase null): a plain conversation, still in its checkout.
  const repo = family.kind === "dev";
  const dev = repo && ws.phase != null;
  const archived = ws.archivedAt != null;
  const current: Phase = ws.phase ?? "plan";
  const currentIdx = phases.findIndex((p) => p.id === current);
  const [selected, setSelected] = useState<Phase>(current);
  /** A follow-up conversation shown instead of a phase; null = the phase tabs. */
  const [thread, setThread] = useState<string | null>(null);
  const [renamingThread, setRenamingThread] = useState<{ id: string; text: string } | null>(null);
  const [artId, setArtId] = useState<string>();
  /** A document or mockup opened from the conversation, shown beside it without leaving the phase. */
  const [peek, setPeek] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [prefill, setPrefill] = useState<{ text: string; n: number }>();
  const [popover, setPopover] = useState<null | "details" | "more">(null);
  /** With the side panel closed, the details sit in a narrow panel beside the conversation. */
  const [dock, setDockState] = useState(() => localStorage.getItem("buli.detailsDock") === "1");
  const setDock = (on: boolean) => {
    localStorage.setItem("buli.detailsDock", on ? "1" : "0");
    setDockState(on);
  };
  const [renaming, setRenaming] = useState<string | null>(null);
  const [changing, setChanging] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [now, setNow] = useState(Date.now());
  const scroller = useRef<HTMLDivElement>(null);
  const chatCol = useRef<HTMLDivElement>(null);
  const dropApi = useRef<ComposerDrop | null>(null);
  const stick = useRef(true);
  const FIcon = familyIcons[family.icon] ?? familyIcons.folder;

  const { items, ready } = useJournal(ws.id);
  const info = useQuery<SessionInfo>("session.get", { id: ws.id });
  const arts = useQuery<Artifact[]>(dev ? "artifacts.list" : null, { sessionId: ws.id });
  const review = useQuery<Review>(dev && current === "review" ? "review.get" : null, { sessionId: ws.id });
  const artifacts = arts.data ?? [];
  const designs = artifacts.filter((a) => a.kind === "design" || a.kind === "spec");
  const threadsQ = useQuery<Thread[]>(dev ? "thread.list" : null, { sessionId: ws.id });
  const threads = threadsQ.data ?? [];
  const inThread = dev && !!thread;
  const readOnly = !!ws.worktreeRemovedAt;

  // The simulator panel's Screenshot button hands its picture to this session's message box.
  useEffect(
    () =>
      onAttach(ws.id, (files) => {
        if (!dropApi.current) return false;
        dropApi.current.addAttachments(files);
        return true;
      }),
    [ws.id],
  );

  useEffect(() => setSelected(current), [current]);
  useEffect(() => setPeek(false), [ws.id]);
  const designOpen = dev && selected === "design" && !inThread;
  const viewerOpen = designOpen || (dev && peek);
  // The side panel is only there in Development spaces: elsewhere the details can always dock.
  const sideShown = repo && rightOpen;
  const docked = dock && !sideShown && !viewerOpen;
  // The manual code review, opened over the session from the Review phase.
  // Kept per session (and the file shown in it), so coming back from another project or space
  // finds it open where it was left. Moving to another phase closes it.
  const crKey = `buli.codeReview.${ws.id}`;
  const [codeReview, setCodeReviewState] = useState<{ path?: string } | null>(() => {
    try {
      return current === "review" ? (JSON.parse(localStorage.getItem(crKey) ?? "null") as { path?: string } | null) : null;
    } catch {
      return null;
    }
  });
  const setCodeReview = useCallback(
    (v: { path?: string } | null) => {
      setCodeReviewState(v);
      if (v) localStorage.setItem(crKey, JSON.stringify(v));
      else localStorage.removeItem(crKey);
    },
    [crKey],
  );
  useEffect(() => {
    if (selected !== "review") setCodeReview(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected]);
  // Wide views take the right panel's room too.
  useEffect(() => {
    onDesignMode?.(viewerOpen || !!codeReview);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [viewerOpen, !!codeReview]);
  useEffect(() => () => onDesignMode?.(false), []); // eslint-disable-line react-hooks/exhaustive-deps

  // Opening a session marks it read.
  useEffect(() => {
    if (ws.unread > 0) rpc("session.update", { id: ws.id, unread: false }).catch(() => {});
  }, [ws.id, ws.unread]);

  const pendingPermission = items.find((i) => i.kind === "permission" && i.payload.status === "pending");
  const busy = ws.status === "running" || !!pendingPermission;
  useEffect(() => {
    if (!busy) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [busy]);

  const log = useMemo(
    () => (!dev ? items : thread ? items.filter((i) => i.thread === thread) : items.filter((i) => !i.thread && (i.phase ?? "plan") === selected)),
    [items, dev, selected, thread],
  );
  // One conversation of the session runs at a time: the one the agent last talked in.
  const activeConv = ws.activeThread ?? null;
  const viewConv = inThread ? thread : null;
  const otherRunning = busy && activeConv !== viewConv;
  const convLabel = (id: string | null) => (id ? threadLabel(threads.find((t) => t.id === id) ?? { n: 0, title: "a follow-up" }) : "Summary");
  const viewingActive = inThread ? activeConv === thread : !activeConv && selected === current;

  // Follow the conversation unless the user scrolled up.
  useEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [log, busy]);
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    stick.current = true;
    // Reports read top-down; conversations from the latest message.
    el.scrollTop = !thread && (selected === "review" || selected === "summary") ? 0 : el.scrollHeight;
  }, [selected, thread, ready]);

  useEffect(() => {
    if (!jump) return;
    if (jump.phase && dev) setSelected(jump.phase);
    // A hit inside a follow-up opens that follow-up.
    setThread((jump.seq && items.find((i) => i.seq === jump.seq)?.thread) || null);
    if (!jump.seq) return;
    const t = window.setTimeout(() => {
      const el = scroller.current?.querySelector(`[data-seq="${jump.seq}"]`);
      if (!el) return;
      stick.current = false;
      el.scrollIntoView({ block: "center" });
      el.classList.remove("flash");
      void (el as HTMLElement).offsetWidth;
      el.classList.add("flash");
    }, 180);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [jump?.n, ready]);

  // A menu or popover of the title bar closes on any click outside it (seen first, in the capture
  // phase, so nothing can swallow it), on Escape, and when the window loses focus (a click in the
  // in-app browser or another app).
  const popEl = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!popover) return;
    const outside = (e: PointerEvent) => !popEl.current?.contains(e.target as Node) && setPopover(null);
    const key = (e: KeyboardEvent) => e.key === "Escape" && setPopover(null);
    const blur = () => setPopover(null);
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("keydown", key);
    window.addEventListener("blur", blur);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("keydown", key);
      window.removeEventListener("blur", blur);
    };
  }, [popover]);

  const send = (text: string, _options?: unknown, attachments?: Attachment[], whenBusy?: "interrupt" | "queue") => {
    stick.current = true;
    if (!thread) setSelected(current);
    act(rpc("session.send", { id: ws.id, text, ...(attachments?.length ? { attachments } : {}), ...(whenBusy ? { whenBusy } : {}), ...(thread ? { thread } : {}) }));
  };
  const dragging = useFileDrop(
    chatCol,
    {
      onPaths: (paths) => dropApi.current?.addPaths(paths),
      onFiles: (files) => dropApi.current?.addFiles(files),
      onFolder: () => toast("Folders can only be attached in the desktop app."),
    },
    !!info.data,
  );
  const newFollowUp = async () => {
    const r = await act(rpc<{ id: string }>("thread.create", { sessionId: ws.id }));
    if (!r) return;
    await threadsQ.reload();
    setSelected("summary");
    setThread(r.id);
  };
  const renameThread = async () => {
    const r = renamingThread;
    setRenamingThread(null);
    if (r) await act(rpc("thread.rename", { id: r.id, title: r.text }));
  };
  const plusReason = readOnly ? "The worktree was removed" : current !== "summary" ? "Available once the session reaches Summary" : "New follow-up on this branch";
  const stop = () => act(rpc("session.interrupt", { id: ws.id }));
  const resume = () => act(rpc("session.resume", { id: ws.id }));
  const command = (name: string) => {
    if (name === "clear") act(rpc("session.clear", { id: ws.id }), "Context cleared");
  };

  const commands = useMemo(() => buildCommands(info.data?.meta?.slashCommands, info.data?.meta?.terminalSlashCommands, info.data?.customCommands), [info.data?.meta, info.data?.customCommands]);
  const filesProvider = repo ? () => rpc<{ paths: string[] }>("files.tree", { spaceId: family.id, checkoutId: ws.workspace === "worktree" ? ws.id : "main" }).then((r) => r.paths) : undefined;

  const selIdx = phases.findIndex((p) => p.id === selected);
  const selDef = phases[selIdx];
  const state = (i: number) => (i < currentIdx || ws.status === "done" ? "done" : i === currentIdx ? "current" : "todo");
  const doc = dev ? artifacts.find((a) => a.kind === docKind[selected]) : undefined;
  const gate = info.data?.gates.find((g) => g.phase === current);
  const manualLeft = review.data ? review.data.manual.filter((m) => !m.doneAt).length : 0;
  const sectionName = section.stage ? `v${section.title}` : section.title;
  const lastUser = [...items].reverse().find((i) => i.kind === "user");
  const elapsed = duration(lastUser ? Math.max(0, now - lastUser.ts) : 0);

  const rename = async () => {
    const t = (renaming ?? "").trim();
    setRenaming(null);
    if (t && t !== ws.title) await act(rpc("session.update", { id: ws.id, title: t }));
  };
  const approve = async () => {
    const r = await act(rpc<{ phase: string; done?: boolean }>("gate.approve", { sessionId: ws.id }));
    if (r?.done) toast("Session closed");
  };
  const requestChanges = async () => {
    const note = (changing ?? "").trim();
    setChanging(null);
    await act(rpc("gate.requestChanges", { sessionId: ws.id, note }));
  };

  // Something to approve: the phase's document (or the review report) exists, or Claude asked.
  const gateReady =
    gate?.status === "requested" || gate?.status === "changes" || (current === "review" ? !!review.data?.hasReport : artifacts.some((a) => a.phase === current));
  const gateText = !dev
    ? ""
    : ws.status === "done"
      ? "This session is closed."
      : !gateReady
        ? `Nothing to approve yet — Claude writes ${phases[currentIdx].artifact === "review" ? "the review" : phases[currentIdx].artifact} first.`
      : current === "review" && manualLeft > 0
        ? `${manualLeft} manual test${manualLeft > 1 ? "s" : ""} left before you can approve.`
        : gate?.status === "requested"
          ? `Claude says ${selDef.label} is ready for your approval.`
          : gate?.status === "changes"
            ? "Changes requested — waiting for Claude's revision."
            : current === "summary"
              ? "Read it once, then close the session."
              : `Approve when you're happy with ${phases[currentIdx].artifact === "review" ? "the review" : phases[currentIdx].artifact}.`;

  const empty = ready && log.length === 0 && !busy;

  return (
    <section className="center">
      <header className="header" data-tauri-drag-region>
        <div className="sess-title" onMouseDown={(e) => e.stopPropagation()}>
          {renaming !== null ? (
            <input
              className="crumb-rename"
              autoFocus
              value={renaming}
              placeholder="Name this session"
              aria-label="Session title"
              onChange={(e) => setRenaming(e.target.value)}
              onFocus={(e) => e.currentTarget.select()}
              onBlur={rename}
              onKeyDown={(e) => {
                if (e.key === "Enter") rename();
                if (e.key === "Escape") setRenaming(null);
              }}
            />
          ) : (
            <button className={clsx("crumb cur", ws.provisional === 1 && "provisional")} onClick={() => setRenaming(ws.provisional === 1 ? "" : ws.title)} title={ws.provisional === 1 ? "Named after your first message — click to name it now" : "Rename"}>
              {ws.title}
            </button>
          )}
          <div className="pop-wrap" ref={popover === "more" ? popEl : undefined}>
            <button className={clsx("icon-btn sm", popover === "more" && "on")} title="Session actions" aria-label="More actions" aria-haspopup="menu" aria-expanded={popover === "more"} onClick={() => setPopover(popover === "more" ? null : "more")}>
              <ChevronDown size={14} />
            </button>
            {popover === "more" && (
              <div className="menu sess-menu" role="menu">
                <button
                  className="menu-item"
                  role="menuitem"
                  onClick={() => {
                    setPopover(null);
                    setRenaming(ws.provisional === 1 ? "" : ws.title);
                  }}
                >
                  <Pencil size={13} /> Rename
                </button>
                <button
                  className="menu-item"
                  role="menuitem"
                  onClick={() => {
                    setPopover(null);
                    act(rpc("session.update", { id: ws.id, status: ws.status === "done" ? "idle" : "done" }), ws.status === "done" ? "Session reopened" : "Marked as done");
                  }}
                >
                  <Check size={13} /> {ws.status === "done" ? "Reopen" : "Mark as done"}
                </button>
                {(ws.worktreePath || ws.cwd || ws.repoPath) && (
                  <button
                    className="menu-item"
                    role="menuitem"
                    onClick={() => {
                      setPopover(null);
                      act(rpc("files.reveal", { abs: ws.worktreePath ?? ws.cwd ?? ws.repoPath }), "Shown in Finder");
                    }}
                  >
                    <FolderSearch size={13} /> Show folder in Finder
                  </button>
                )}
                <div className="menu-sep" />
                <button
                  className="menu-item"
                  role="menuitem"
                  onClick={() => {
                    setPopover(null);
                    if (archived) restoreSession(act, ws);
                    else archiveSession(act, ws);
                  }}
                >
                  {archived ? <ArchiveRestore size={13} /> : <Archive size={13} />} {archived ? "Restore" : "Archive"}
                </button>
                <button
                  className="menu-item danger"
                  role="menuitem"
                  onClick={() => {
                    setPopover(null);
                    setConfirmDelete(true);
                  }}
                >
                  <Trash2 size={13} /> Delete session…
                </button>
              </div>
            )}
          </div>
          {archived && (
            <span className="archived-pill">
              <Archive size={11} /> Archived
            </span>
          )}
        </div>
        <span className="spacer" />
        <div className="tools" onMouseDown={(e) => e.stopPropagation()}>
          <div className="pop-wrap" ref={popover === "details" ? popEl : undefined}>
            <button
              className={clsx("icon-btn", (popover === "details" || docked) && "on")}
              title="Session details"
              aria-label="Session details"
              aria-haspopup={sideShown ? "dialog" : undefined}
              aria-expanded={sideShown ? popover === "details" : docked}
              onClick={() => (sideShown ? setPopover(popover === "details" ? null : "details") : setDock(!dock))}
            >
              <ListTree size={15} strokeWidth={1.75} />
            </button>
            {popover === "details" && sideShown && (
              <SessionDetails
                ws={ws}
                family={family}
                FIcon={FIcon}
                sectionName={sectionName}
                stage={section.stage && section.stage !== "shipped" ? stageLabel[section.stage] : undefined}
                mode={repo && !dev ? "fast" : dev ? "phases" : null}
                onFamily={() => {
                  setPopover(null);
                  onFamily();
                }}
                onLeave={() => setPopover(null)}
              />
            )}
          </div>
          {ws.branch && (
            <button className={rightOpen ? "icon-btn on" : "icon-btn"} onClick={onToggleRight} title="Toggle right panel" aria-label="Toggle right panel" aria-pressed={rightOpen}>
              <PanelRight size={15} strokeWidth={1.75} />
            </button>
          )}
        </div>
      </header>

      {dev && (
        <div className="phasebar" role="tablist" aria-label="Phases">
          {phases.map((p, i) => (
            <div key={p.id} className="phase-wrap">
              {i > 0 && <span className={clsx("phase-line", (i <= currentIdx || ws.status === "done") && "done")} />}
              <button
                role="tab"
                aria-selected={!thread && selected === p.id}
                className={clsx("phase", state(i), !thread && selected === p.id && "sel")}
                onClick={() => {
                  setThread(null);
                  setSelected(p.id);
                }}
                data-phase={p.id}
                data-state={state(i)}
              >
                <PhaseGlyph state={state(i)} n={i + 1} />
                <span className="pl">{p.label}</span>
              </button>
            </div>
          ))}
          <span className="phase-sep" />
          <div className="followups">
            {threads.map((t) =>
              renamingThread?.id === t.id ? (
                <input
                  key={t.id}
                  className="followup-rename"
                  autoFocus
                  value={renamingThread.text}
                  aria-label="Follow-up title"
                  onChange={(e) => setRenamingThread({ id: t.id, text: e.target.value })}
                  onBlur={renameThread}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") renameThread();
                    if (e.key === "Escape") setRenamingThread(null);
                  }}
                />
              ) : (
                <button
                  key={t.id}
                  role="tab"
                  aria-selected={thread === t.id}
                  className={clsx("followup", thread === t.id && "sel")}
                  title={`${threadLabel(t)} — double-click to rename`}
                  data-thread={t.id}
                  onClick={() => {
                    setSelected("summary");
                    setThread(t.id);
                  }}
                  onDoubleClick={() => setRenamingThread({ id: t.id, text: t.title ?? "" })}
                >
                  <MessageSquare size={13} strokeWidth={1.75} />
                  <span className="fl">{threadLabel(t)}</span>
                  {!!t.running && <span className="run-dot" aria-label="Running" />}
                </button>
              ),
            )}
          </div>
          <button className="icon-btn followup-add" onClick={newFollowUp} disabled={current !== "summary" || readOnly} title={plusReason} aria-label="New follow-up">
            <Plus size={14} strokeWidth={1.75} />
          </button>
        </div>
      )}

      <div className={clsx("session-body", viewerOpen && "split")}>
        <div className="chat-col" ref={chatCol}>
          {dragging && (
            <div className="drop-overlay" aria-live="polite">
              <div className="drop-zone">
                <span className="drop-icon">
                  <Paperclip size={18} />
                </span>
                <b>Drop to attach</b>
                <span>Files and folders are passed to Claude by path</span>
              </div>
            </div>
          )}
          <div
            className="transcript"
            ref={scroller}
            onScroll={(e) => {
              const el = e.currentTarget;
              stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
            }}
          >
            <div className="transcript-inner">
              {inThread && (
                <div className="phase-intro">
                  <div className="pi-title">
                    Follow-up
                    {ws.branch && <span className="pi-file">{ws.branch}</span>}
                  </div>
                  <p>Claude starts fresh with this session's summary, intent and spec. No phases: it can edit code directly.</p>
                </div>
              )}
              {dev && !inThread && (
                <div className="phase-intro">
                  <div className="pi-title">
                    {selDef.label}
                    {selDef.artifact !== "review" && <span className="pi-file">{selDef.artifact}</span>}
                  </div>
                  <p>{selDef.goal}</p>
                </div>
              )}

              {dev && !inThread && selIdx > currentIdx && ws.status !== "done" && (
                <div className="locked">
                  <Lock size={14} />
                  Starts once “{phases[selIdx - 1].gate}” is done in {phases[selIdx - 1].label}.
                </div>
              )}

              {dev && !inThread && selected === "review" && selIdx <= currentIdx && <ReviewView ws={ws} family={family} onFix={(t) => send(t, undefined, undefined, "queue")} onOpenCodeReview={(path) => setCodeReview({ path })} onOpenFile={onOpenFile} readOnly={current !== "review"} />}
              {dev && !inThread && selected === "summary" && selIdx <= currentIdx && <SummaryView ws={ws} busy={busy} onClose={current === "summary" ? approve : undefined} />}
              {dev && !inThread && doc && !designOpen && <DocCard a={doc} />}

              {!dev && empty && (
                <div className="general-empty">
                  <h3>{ws.title}</h3>
                  <p>
                    {family.name} · {sectionName}
                  </p>
                </div>
              )}

              {dev && log.length > 0 && <div className="log-label">Conversation</div>}
              <Transcript
                items={log}
                busy={busy && selected === current}
                onResume={resume}
                onOpenArtifact={(id, kind) => {
                  // Reports are views of their phase; documents and mockups open beside the conversation.
                  if (kind === "review" || kind === "summary") {
                    setThread(null);
                    return setSelected(kind);
                  }
                  const target = artifacts.find((a) => a.id === id) ?? artifacts.find((a) => a.kind === kind);
                  if (!target) return toast("This document is not available any more.");
                  setArtId(target.id);
                  if (!designOpen) setPeek(true);
                }}
              />
              {info.data?.interrupted && !busy && !archived && !log.some((i) => i.kind === "system" && i.payload.resume) && viewingActive && (
                <div className="m-system">
                  <span>The last turn was interrupted.</span>
                  <button className="btn sm" onClick={resume}>
                    Resume
                  </button>
                </div>
              )}
              {busy && viewingActive && (
                <div className="working" role="status">
                  <span className="bar" />
                  {pendingPermission ? waitingLabel(pendingPermission.payload.tool) : `${liveActivity(log)} · ${elapsed}`}
                </div>
              )}
            </div>
          </div>

          {dev && !archived && !inThread && selected === current && current !== "summary" && ws.status !== "done" && (
            <div className="gate">
              {changing !== null ? (
                <div className="gate-inner">
                  <input
                    className="gate-input"
                    autoFocus
                    value={changing}
                    placeholder={`What should change in ${selDef.label}?`}
                    aria-label="Requested changes"
                    onChange={(e) => setChanging(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") requestChanges();
                      if (e.key === "Escape") setChanging(null);
                    }}
                  />
                  <button className="btn sm" onClick={() => setChanging(null)}>
                    Cancel
                  </button>
                  <button className="btn sm primary" onClick={requestChanges}>
                    Send to Claude
                  </button>
                </div>
              ) : (
                <div className="gate-inner">
                  <span className="gate-text">
                    <b>Approval gate</b>
                    {gateText}
                  </span>
                  <span className="spacer" />
                  {gateReady && doc && !viewerOpen && (
                    <button
                      className="btn sm"
                      onClick={() => {
                        setArtId(doc.id);
                        setPeek(true);
                      }}
                    >
                      View {doc.title}
                    </button>
                  )}
                  {gateReady && (
                    <>
                      <button className="btn sm" onClick={() => setChanging("")}>
                        Request changes
                      </button>
                      <button className="btn sm primary" onClick={approve} disabled={busy || (current === "review" && manualLeft > 0)} title={busy ? "Claude is still working" : undefined}>
                        {phases[currentIdx].gate}
                      </button>
                    </>
                  )}
                </div>
              )}
            </div>
          )}

          <div className="composer-wrap">
            {archived ? (
              <div className="archived-banner" role="status">
                <Archive size={14} />
                <span>
                  <b>This session is archived.</b> Restore it to continue the conversation.
                </span>
                <button className="btn sm primary" onClick={() => restoreSession(act, ws)}>
                  Restore
                </button>
              </div>
            ) : info.data ? (
              <Composer
                key={ws.id}
                session={ws}
                initialDraft={info.data.draft}
                initialAttachments={info.data.draftAttachments}
                queue={info.data.queue}
                dropApi={dropApi}
                autoFocus={autoFocus}
                onSend={send}
                onCommand={command}
                commands={commands}
                busy={busy && !otherRunning}
                onStop={stop}
                disabled={readOnly}
                blocked={
                  otherRunning ? (
                    <>
                      Claude is working in{" "}
                      <button
                        className="link"
                        onClick={() => {
                          setThread(activeConv);
                          if (!activeConv) setSelected(current);
                        }}
                      >
                        {convLabel(activeConv)}
                      </button>
                      . Wait for it to finish or stop it to write here.
                    </>
                  ) : undefined
                }
                prefill={prefill}
                files={filesProvider}
                placeholder={
                  readOnly
                    ? "Worktree removed — this session is read-only."
                    : inThread
                      ? "Ask for a fix or a change on this branch"
                      : ws.status === "done"
                        ? "This session is closed — send a message to reopen it"
                        : dev
                          ? placeholders[current]
                          : "Write a message…  / for a command"
                }
                context={family.context ? { label: `${family.name} context`, text: family.context } : undefined}
                extra={repo && !dev && ws.branch && !readOnly ? <ChangesChip ws={ws} /> : undefined}
              />
            ) : (
              <div className="composer skeleton" />
            )}
          </div>
        </div>
        {viewerOpen && (
          <ArtifactViewer
            artifacts={designOpen ? designs : artifacts}
            onClose={designOpen ? undefined : () => setPeek(false)}
            selectedId={artId}
            onSelect={setArtId}
            expanded={expanded}
            onToggleExpand={() => setExpanded((e) => !e)}
            onDiscuss={(t) => {
              setExpanded(false);
              setPrefill({ text: t, n: Date.now() });
            }}
            readOnly={!designOpen || current !== "design" || ws.status === "done" || archived}
          />
        )}
        {docked && (
          <SessionDetails
            docked
            ws={ws}
            family={family}
            FIcon={FIcon}
            sectionName={sectionName}
            stage={section.stage && section.stage !== "shipped" ? stageLabel[section.stage] : undefined}
            mode={repo && !dev ? "fast" : dev ? "phases" : null}
            onFamily={onFamily}
          />
        )}
        {codeReview && <CodeReview ws={ws} initialPath={codeReview.path} readOnly={current !== "review"} onCurrent={(path) => setCodeReview({ path })} onFix={(t) => send(t, undefined, undefined, "queue")} onClose={() => setCodeReview(null)} />}
      </div>

      {confirmDelete && <DeleteSessionDialog session={ws} onClose={() => setConfirmDelete(false)} onDeleted={onDeleted} />}
    </section>
  );
}

function PhaseGlyph({ state, n }: { state: string; n: number }) {
  if (state === "done")
    return (
      <svg width="16" height="16" viewBox="0 0 16 16">
        <circle cx="8" cy="8" r="7.5" fill="var(--fg)" />
        <path d="m5.2 8.2 1.9 1.9 3.8-4" stroke="var(--bg)" strokeWidth="1.5" fill="none" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  return <span className={clsx("pg", state)}>{n}</span>;
}

/** A phase document (intent.md, spec.md, plan.md) with its versions. */
function DocCard({ a }: { a: Artifact }) {
  const [v, setV] = useState(a.versions.length - 1);
  useEffect(() => setV(a.versions.length - 1), [a.versions.length]);
  const ver = a.versions[Math.min(v, a.versions.length - 1)];
  if (!ver) return null;
  return (
    <article className="artifact" aria-label={a.title}>
      <header>
        <FileText size={13} strokeWidth={1.75} />
        <span className="af">{a.title}</span>
        {a.versions.length > 1 && (
          <span className="vw-versions">
            {a.versions.map((x, i) => (
              <button key={x.v} className={clsx(i === v && "on")} onClick={() => setV(i)}>
                v{x.v}
              </button>
            ))}
          </span>
        )}
        <span className="spacer" />
        {a.status === "approved" ? <span className="ok">Approved · committed to intent/</span> : <span className="wait">Awaiting approval</span>}
      </header>
      <div className="ab">
        <Markdown text={ver.content} />
      </div>
    </article>
  );
}

/** Fast track: what the session changed, in the message box's bar; opens the Changes tab. */
function ChangesChip({ ws }: { ws: Session }) {
  const q = useQuery<FileChange[]>("git.changes", { sessionId: ws.id });
  const files = q.data ?? [];
  if (!files.length) return null;
  const add = files.reduce((n, f) => n + f.add, 0);
  const del = files.reduce((n, f) => n + f.del, 0);
  return (
    <button className="cbtn changes-chip" onClick={() => openSide(ws.id, { kind: "changes", focus: true })} title="Open the changes in the side panel  ⇧⌘D">
      <Diff size={13} />
      {files.length} file{files.length === 1 ? "" : "s"}
      <span className="sd-stat">
        <span className="add">+{add}</span> <span className="del">−{del}</span>
      </span>
    </button>
  );
}

/**
 * Where the session stands, out of the title bar: its space and release, how it runs (phases or
 * fast track), its checkout (worktree or the repo's current branch), the issues it came from, and
 * what it changed.
 */
function SessionDetails({ ws, family, FIcon, sectionName, stage, mode, onFamily, onLeave, docked }: {
  ws: Session;
  family: Family;
  FIcon: typeof Zap;
  sectionName: string;
  stage?: string;
  mode: "fast" | "phases" | null;
  onFamily: () => void;
  /** Called before a row navigates away (closes the popover). */
  onLeave?: () => void;
  /** Shown as a narrow panel beside the conversation rather than as a popover. */
  docked?: boolean;
}) {
  const ctx = useContextUsage(ws);
  const { modules, ctx: moduleCtx } = useModules();
  const { toast } = useStore();
  const copy = (text: string, what: string) => navigator.clipboard.writeText(text).then(() => toast(`${what} copied`), () => toast(`Could not copy the ${what.toLowerCase()}`));
  const [ctxOpen, setCtxOpen] = useState(false);
  const changesQ = useQuery<FileChange[]>(ws.branch && !ws.worktreeRemovedAt ? "git.changes" : null, { sessionId: ws.id }, { live: false });
  const changes = changesQ.data ?? [];
  const add = changes.reduce((n, f) => n + f.add, 0);
  const del = changes.reduce((n, f) => n + f.del, 0);
  const folder = ws.workspace === "worktree" ? ws.worktreePath : ws.cwd ?? ws.repoPath;
  const cls = docked ? "sess-details docked" : "menu pop-right sess-details";
  return (
    <div className={cls} role={docked ? "complementary" : "dialog"} aria-label="Session details">
      <div className="sd-row">
        <FIcon size={14} strokeWidth={1.75} />
        <button className="sd-link" onClick={onFamily} title={`Go to ${family.name}`}>
          {family.name}
        </button>
        <span className="muted">
          · {sectionName}
          {stage ? ` · ${stage}` : ""}
        </span>
      </div>
      {mode && (
        <div className="sd-row">
          {mode === "fast" ? <Zap size={14} strokeWidth={1.75} /> : <Milestone size={14} strokeWidth={1.75} />}
          <span>{mode === "fast" ? "Fast track" : "Development phases"}</span>
          {mode === "phases" && <span className="muted">· {ws.phase ?? ""}</span>}
        </div>
      )}
      {ws.branch && (
        <>
          <div className="menu-sep" />
          {folder && (
            <button className="sd-row sd-btn" title={`${folder}\nClick to copy the path`} aria-label="Copy the folder path" onClick={() => copy(folder, "Path")}>
              <FolderGit2 size={14} strokeWidth={1.75} />
              <span className="sd-ellipsis">
                {ws.workspace === "worktree" ? "Worktree" : "Repository checkout"} <span className="muted">· {folder.replace(/^\/Users\/[^/]+/, "~")}</span>
              </span>
            </button>
          )}
          <button
            className="sd-row sd-btn branch"
            title={`${ws.branch}\nClick to copy the branch name`}
            aria-label="Copy the branch name"
            onClick={() => copy(ws.branch!, "Branch name")}
          >
            <GitBranch size={14} strokeWidth={1.75} />
            <span className="mono sd-ellipsis">{ws.branch}</span>
            <span className="muted">{ws.workspace === "local" ? "· current" : ws.base ? `· from ${ws.base}` : ""}</span>
          </button>
        </>
      )}
      <div className="menu-sep" />
      <ContextRow c={ctx.data} open={ctxOpen} onToggle={() => setCtxOpen((o) => !o)} />
      {ctxOpen && <ContextView q={ctx} />}
      {modules.map((m) => m.SessionDetails && <m.SessionDetails key={m.id} session={ws} ctx={moduleCtx} onLeave={onLeave} />)}
      {ws.branch && changesQ.data && (
        <>
          <div className="menu-sep" />
          <button
            className="sd-row sd-btn"
            title="Open the changes in the side panel  ⇧⌘D"
            onClick={() => {
              onLeave?.();
              openSide(ws.id, { kind: "changes", focus: true });
            }}
          >
            <Diff size={14} strokeWidth={1.75} />
            <span>
              {changes.length} file{changes.length === 1 ? "" : "s"} changed
            </span>
            <span className="sd-stat">
              <span className="add">+{add}</span> <span className="del">−{del}</span>
            </span>
          </button>
        </>
      )}
    </div>
  );
}

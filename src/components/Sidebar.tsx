import clsx from "clsx";
import { Archive, Check, ChevronRight, ChevronsUpDown, Inbox, LayoutGrid, ListFilter, Moon, PanelLeft, Plus, Search, Settings, SlidersHorizontal, SquarePen, Sun, Zap } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { rpc } from "../api";
import { archiveSession, withChildrenUnderParent, closeSession, isArchived, liveSessions, matchesFilter, moveSession, placeSession, renameSession, restoreSession, sectionCounts, sidebarOrder, dropPosition, sessionFilterLabel as filterLabel, type SessionFilter as Filter } from "../sessionActions";
import { useModules } from "../modules/host";
import { activeModules } from "../modules/registry";
import type { BuliModule } from "../modules/types";
import { useStore } from "../store";
import { useSwipePages } from "../useSwipePages";
import { stageLabel, type Family, type Project, type Section, type Session, type Stage } from "../types";
import { familyIcons, Ring, StatusIcon } from "./Avatar";
import { DeleteSessionDialog } from "./DeleteSessionDialog";
import { NewSpace } from "./NewSpace";
import { SessionContextMenu, type Destination, type SessionMenuAt } from "./SessionContextMenu";
import type { SettingsTab } from "./Settings";

/** The screen shown: one of the app's own, or the id of a module. */
export type Mode = "session" | "home" | "inbox" | "autos" | (string & {});

/** What the sidebar shows of a project: the space it is on and the screen open there. */
export interface ProjectPane {
  project: Project;
  families: Family[];
  family: Family | undefined;
  sections: Section[];
  sessions: Session[];
  mode: Mode;
  sessionId?: string;
}

interface Props extends ProjectPane {
  /** Another project as it would show on arriving in it, to slide it in during a swipe. */
  paneOf: (project: Project) => ProjectPane;
  inboxCount: number;
  onProject: (id: string) => void;
  onNewProject: () => void;
  onFamily: (id: string) => void;
  onSelect: (id: string) => void;
  /** A session was deleted from the sidebar (the app leaves it if it was open). */
  onSessionDeleted: (id: string) => void;
  onMode: (m: Mode) => void;
  onSearch: () => void;
  onNewSession: (sectionId?: string) => void;
  onSettings: (tab: SettingsTab) => void;
  onHide: () => void;
}

/** A session being dragged in the sidebar, and where it would land. */
interface SessionDrag {
  id: string;
  title: string;
  x: number;
  y: number;
  to?: { sectionId: string; beforeId: string | null };
}

const stageOrder: Record<Stage, number> = { current: 0, next: 1, planned: 2, shipped: 3 };

export function Sidebar(p: Props) {
  const { snap, act } = useStore();
  const { family, sessions } = p;
  // Kept here rather than in a project's pane, so they survive going to another project and back.
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());
  const [showShipped, setShowShipped] = useState(false);
  const toggle = (id: string) =>
    setCollapsed((c) => {
      const n = new Set(c);
      n.has(id) ? n.delete(id) : n.add(id);
      return n;
    });

  // Swiping sideways anywhere on the sidebar slides to the previous or next project.
  const aside = useRef<HTMLElement>(null);
  const track = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);
  const at = snap.projects.findIndex((x) => x.id === p.project.id);
  const prev = snap.projects[at - 1];
  const next = snap.projects[at + 1];
  const { swiping, toward } = useSwipePages({ area: aside, track, prev: prev?.id, next: next?.id, disabled: dragging, onPage: p.onProject });
  const landing = toward ? snap.projects.find((x) => x.id === toward) : undefined;
  const panes: { side: "prev" | "cur" | "next"; view: ProjectPane }[] = [{ side: "cur", view: p }];
  if (swiping && prev) panes.unshift({ side: "prev", view: p.paneOf(prev) });
  if (swiping && next) panes.push({ side: "next", view: p.paneOf(next) });

  const running = sessions.filter((s) => s.status === "running").length;
  const { modules, ctx } = useModules();
  const moduleNav = (m: BuliModule) => {
    const on = p.mode === m.id;
    const count = family && m.nav.badge ? m.nav.badge(snap, family) : 0;
    return (
      <RailButton key={m.id} label={m.nav.label} hint={m.nav.hint} note={count > 0 ? `${count} open` : undefined} on={on} badge={count} onClick={() => (on && m.nav.toggle ? ctx.close() : ctx.open(m.id))}>
        <m.icon size={17} strokeWidth={1.75} />
      </RailButton>
    );
  };
  const autosOn = snap.automations.filter((a) => a.familyId === family?.id && a.enabled).length;
  const quota = snap.usage.windows.find((w) => w.window === "five_hour") ?? snap.usage.windows.find((w) => w.window === "seven_day");
  const claudeReady = snap.agents.find((a) => a.id === "claude")?.status === "ready";
  const theme = snap.settings.theme;

  return (
    <aside className="sidebar" ref={aside}>
      <div className="sb-head" data-tauri-drag-region>
        <ProjectSwitcher project={landing ?? p.project} onProject={p.onProject} onNew={p.onNewProject} />
        <button className="icon-btn" title="Hide sidebar  ⌘B" aria-label="Hide sidebar" onClick={p.onHide}>
          <PanelLeft size={15} strokeWidth={1.75} />
        </button>
      </div>
      <div className="sb-body">
        <nav className="sb-rail" aria-label="Navigation">
          <RailButton label="Overview" hint="⇧⌘O" note={running > 0 ? `${running} active` : undefined} on={p.mode === "home"} dot={running > 0} onClick={() => p.onMode("home")}>
            <LayoutGrid size={17} strokeWidth={1.75} />
          </RailButton>
          {modules.filter((m) => m.nav.slot === "top").map(moduleNav)}
          <RailButton label="Needs review" hint="⇧⌘R" note={p.inboxCount > 0 ? `${p.inboxCount} waiting` : undefined} on={p.mode === "inbox"} badge={p.inboxCount} onClick={() => p.onMode("inbox")}>
            <Inbox size={17} strokeWidth={1.75} />
          </RailButton>
          <span className="rail-sep" />
          {modules.filter((m) => m.nav.slot === "tools").map(moduleNav)}
          <RailButton label="Automations" hint="⇧⌘A" note={autosOn > 0 ? `${autosOn} on` : undefined} on={p.mode === "autos"} onClick={() => p.onMode("autos")}>
            <Zap size={17} strokeWidth={1.75} />
          </RailButton>
          <span className="spacer" />
          <RailButton label={theme === "light" ? "Dark theme" : "Light theme"} hint="⇧⌘L" onClick={() => act(rpc("settings.set", { key: "theme", value: theme === "light" ? "dark" : "light" }))}>
            {theme === "light" ? <Moon size={17} strokeWidth={1.75} /> : <Sun size={17} strokeWidth={1.75} />}
          </RailButton>
          <RailButton label="Settings" hint="⌘," onClick={() => p.onSettings("agents")}>
            <Settings size={17} strokeWidth={1.75} />
          </RailButton>
        </nav>
        <div className={clsx("sb-main", swiping && "swiping")}>
          <div className="sb-track" ref={track}>
            {/* Keyed by project: the pane that slid in stays the same one once it is the open project. */}
            {panes.map(({ side, view }) => (
              <div key={view.project.id} className={clsx("sb-pane", side)} inert={side !== "cur"}>
                <SpacePane {...p} {...view} collapsed={collapsed} onToggle={toggle} showShipped={showShipped} onShowShipped={() => setShowShipped((s) => !s)} onDragging={setDragging} />
              </div>
            ))}
          </div>

          {(!claudeReady || quota) && (
            <div className="sb-foot">
              {claudeReady && quota ? (
                <button className="foot-usage" onClick={() => p.onSettings("usage")} title="Claude Code usage">
                  <span className="fu-top">
                    <span>
                      <b>Claude</b> · {quota.window === "five_hour" ? "session" : "week"}
                    </span>
                    <span>{Math.round(quota.utilization * 100)}%</span>
                  </span>
                  <span className="fu-bar">
                    <i style={{ width: `${Math.min(100, quota.utilization * 100)}%` }} />
                  </span>
                </button>
              ) : !claudeReady ? (
                <button className="foot-connect" onClick={() => p.onSettings("agents")}>
                  Connect Claude Code →
                </button>
              ) : null}
            </div>
          )}
        </div>
      </div>
    </aside>
  );
}

interface PaneProps extends Props {
  collapsed: Set<string>;
  onToggle: (sectionId: string) => void;
  showShipped: boolean;
  onShowShipped: () => void;
  /** A session is being dragged to another place. */
  onDragging: (on: boolean) => void;
}

/** A project's spaces, and the sections and sessions of the one it is on. */
function SpacePane(p: PaneProps) {
  const { snap, act } = useStore();
  const { family, sections, sessions } = p;
  const mine = family ? sections.filter((s) => s.familyId === family.id) : [];
  const isRelease = family?.kind === "dev";
  const active = isRelease ? mine.filter((s) => s.stage !== "shipped").sort((a, b) => stageOrder[a.stage ?? "planned"] - stageOrder[b.stage ?? "planned"]) : mine;
  const shipped = isRelease ? mine.filter((s) => s.stage === "shipped") : [];
  const current = mine.find((s) => s.stage === "current");
  // Where a session can be moved: the open sections of the project's spaces of the same kind
  // (a development session needs a development space), current release first.
  const destinations: Destination[] = p.families
    .filter((f) => f.kind === family?.kind)
    .map((f) => ({
      family: f,
      sections: sections.filter((s) => s.familyId === f.id && s.stage !== "shipped").sort((a, b) => stageOrder[a.stage ?? "planned"] - stageOrder[b.stage ?? "planned"]),
    }))
    .filter((d) => d.sections.length > 0);

  const [creating, setCreating] = useState(false);
  const [editingSpace, setEditingSpace] = useState(false);
  const [draft, setDraft] = useState("");

  const submit = async () => {
    const t = draft.trim();
    setDraft("");
    setCreating(false);
    if (t && family) await act(rpc("section.create", { familyId: family.id, title: t }));
  };

  // Dragging a session: to another place in its section, or into another open section of the space.
  const [drag, setDrag] = useState<SessionDrag>();
  const dragged = useRef(false);
  const ordered = (sectionId: string) => sidebarOrder(sessions.filter((s) => s.sectionId === sectionId));
  const droppable = new Set(destinations.flatMap((d) => d.sections.map((s) => s.id)));
  const startDrag = (e: React.PointerEvent, s: Session) => {
    if (e.button !== 0 || isArchived(s) || !droppable.has(s.sectionId)) return;
    const from = { x: e.clientX, y: e.clientY };
    let moving = false;
    let target: SessionDrag["to"];
    /** Where the pointer would drop it: above the row under it (or below, on its lower half), or on top of a section from its header. */
    const at = (x: number, y: number): SessionDrag["to"] => {
      const el = document.elementFromPoint(x, y);
      const sec = el?.closest<HTMLElement>(".sec[data-section-id]");
      const sectionId = sec?.dataset.sectionId;
      if (!sec || !sectionId || !droppable.has(sectionId)) return undefined;
      const rows = [...sec.querySelectorAll<HTMLElement>(".nav[data-session-id]")].filter((r) => r.dataset.sessionId !== s.id);
      if (el?.closest(".sec-head")) return { sectionId, beforeId: ordered(sectionId).find((o) => o.id !== s.id)?.id ?? null };
      const below = rows.find((r) => {
        const b = r.getBoundingClientRect();
        return y < b.top + b.height / 2;
      });
      return { sectionId, beforeId: below?.dataset.sessionId ?? null };
    };
    const move = (m: PointerEvent) => {
      if (!moving && Math.hypot(m.clientX - from.x, m.clientY - from.y) < 5) return;
      if (!moving) {
        moving = true;
        dragged.current = true;
        document.body.classList.add("sb-dragging");
        p.onDragging(true);
      }
      target = at(m.clientX, m.clientY);
      setDrag({ id: s.id, title: s.title, x: m.clientX, y: m.clientY, to: target });
    };
    const stop = (drop: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", key);
      document.body.classList.remove("sb-dragging");
      p.onDragging(false);
      setDrag(undefined);
      // After the click this pointerup may produce.
      setTimeout(() => (dragged.current = false), 0);
      if (!drop || !moving || !target) return;
      const list = ordered(target.sectionId).filter((o) => o.id !== s.id);
      const position = dropPosition(list, target.beforeId);
      // Dropped where it already was.
      const index = target.beforeId === null ? list.length : list.findIndex((o) => o.id === target!.beforeId);
      if (target.sectionId === s.sectionId && index === ordered(s.sectionId).findIndex((o) => o.id === s.id)) return;
      const d = destinations.find((x) => x.sections.some((y) => y.id === target!.sectionId));
      const sec = d?.sections.find((y) => y.id === target!.sectionId);
      placeSession(act, s, { sectionId: target.sectionId, position, label: sec ? (sec.stage ? `v${sec.title}` : sec.title) : "another section" });
    };
    const up = () => stop(true);
    const cancel = () => stop(false);
    const key = (k: KeyboardEvent) => k.key === "Escape" && stop(false);
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", key);
  };

  const block = (sec: Section) => (
    <SectionBlock
      key={sec.id}
      sec={sec}
      sessions={ordered(sec.id)}
      drag={drag}
      dragged={dragged}
      onDragStart={startDrag}
      collapsed={p.collapsed.has(sec.id)}
      onToggle={() => p.onToggle(sec.id)}
      activeId={p.mode === "session" ? p.sessionId : undefined}
      onSelect={p.onSelect}
      onDeleted={p.onSessionDeleted}
      onAdd={() => p.onNewSession(sec.id)}
      destinations={destinations}
    />
  );

  const famSessions = liveSessions(sessions).filter((s) => mine.some((m) => m.id === s.sectionId));
  const { ctx } = useModules();
  const listed = activeModules(snap.settings.modules, family).filter((m) => m.nav.slot === "list");
  /** A module listed under New session, its count on the right. */
  const moduleRow = (m: BuliModule) => {
    const on = p.mode === m.id;
    const count = family && m.nav.badge ? m.nav.badge(snap, family) : 0;
    return (
      <button key={m.id} className={clsx("nav", on && "active")} aria-current={on ? "page" : undefined} onClick={() => (on && m.nav.toggle ? ctx.close() : ctx.open(m.id))}>
        <m.icon size={15} strokeWidth={1.75} />
        <span className="grow">{m.nav.label}</span>
        {count > 0 && <span className="meta">{count}</span>}
      </button>
    );
  };

  return (
    <>
      {drag && (
        <div className="sb-ghost" style={{ left: drag.x + 12, top: drag.y + 6 }} aria-hidden>
          {drag.title}
        </div>
      )}
        <div className="sb-spaces">
          <FamilyTabs families={p.families} family={family} onFamily={p.onFamily} sections={sections} sessions={sessions} projectId={p.project.id} />
        </div>
        {family && (
          <div className="fam-title">
            {family.name}
            {isRelease && !family.repoPath ? (
              <button className="fam-addrepo" onMouseDown={(e) => e.stopPropagation()} onClick={() => setEditingSpace(true)}>
                Add repository
              </button>
            ) : (
              <span>{isRelease ? [family.repo, current && `v${current.title}`].filter(Boolean).join(" · ") || "Development" : `${mine.length} section${mine.length === 1 ? "" : "s"}`}</span>
            )}
            <button
              className={clsx("icon-btn sm fam-settings", editingSpace && "on")}
              title={family.context ? `Space context:\n${family.context}` : "Space settings"}
              aria-label="Space settings"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={() => setEditingSpace((e) => !e)}
            >
              <SlidersHorizontal size={13} strokeWidth={1.75} />
              {family.context && <i className="ctx-dot" />}
            </button>
            {editingSpace && (
              <NewSpace
                key={family.id}
                initial={family}
                canDelete={p.families.length > 1}
                onClose={() => setEditingSpace(false)}
                onSave={async (f) => {
                  const ok = await act(rpc("space.update", { id: family.id, ...f }).then(() => true), "Space saved");
                  if (ok) setEditingSpace(false);
                }}
                onDelete={async () => {
                  setEditingSpace(false);
                  const next = p.families.find((x) => x.id !== family.id);
                  await act(rpc("space.delete", { id: family.id }), `“${family.name}” deleted`);
                  if (next) p.onFamily(next.id);
                }}
              />
            )}
          </div>
        )}

        <div className="sb-scroll">
          <button className="nav" onClick={() => p.onNewSession((current ?? mine[0])?.id)} disabled={!family}>
            <SquarePen size={15} strokeWidth={1.75} />
            <span className="grow">New session</span>
            <kbd>⌘N</kbd>
          </button>
          {listed.map(moduleRow)}
          <button className="nav" onClick={p.onSearch}>
            <Search size={15} strokeWidth={1.75} />
            <span className="grow">Search</span>
            <kbd>⌘K</kbd>
          </button>

          <div className="group-label">
            {isRelease ? "Releases" : "Sections"}
            <span className="spacer" />
            <button className="icon-btn sm" title={isRelease ? "New release" : "New section"} aria-label={isRelease ? "New release" : "New section"} onClick={() => setCreating(true)}>
              <Plus size={13} />
            </button>
          </div>

          {active.map(block)}

          {creating ? (
            <div className="sec-create">
              <Plus size={13} />
              <input
                autoFocus
                value={draft}
                aria-label={isRelease ? "New release version" : "New section name"}
                placeholder={isRelease ? "Version number, e.g. 1.6.0" : "Section name"}
                onChange={(e) => setDraft(e.target.value)}
                onBlur={submit}
                onKeyDown={(e) => {
                  if (e.key === "Enter") submit();
                  if (e.key === "Escape") {
                    setDraft("");
                    setCreating(false);
                  }
                }}
              />
              <kbd>↵</kbd>
            </div>
          ) : (
            <button className="nav add-row" onClick={() => setCreating(true)}>
              <Plus size={14} />
              <span className="grow">{isRelease ? "New release" : "New section"}</span>
            </button>
          )}

          {shipped.length > 0 && (
            <>
              <button className="group-label" onClick={() => p.onShowShipped()}>
                <ChevronRight size={12} className={clsx("chev", p.showShipped && "open")} />
                Shipped
                <span className="spacer" />
                <span className="sec-count">{shipped.length}</span>
              </button>
              {p.showShipped && shipped.map(block)}
            </>
          )}
          {family && famSessions.length === 0 && (
            <div className="sb-hint">
              No session yet in {family.name}. Press <kbd>⌘N</kbd> to start one.
            </div>
          )}
        </div>
    </>
  );
}

/** An icon of the rail, with a tooltip on its right: name, a line of status, the shortcut. */
function RailButton({ label, hint, note, on, badge = 0, dot, onClick, children }: { label: string; hint?: string; note?: string; on?: boolean; badge?: number; dot?: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button className={clsx("rail-btn", on && "on")} aria-label={label} aria-keyshortcuts={hint ? keysAria(hint) : undefined} aria-current={on ? "page" : undefined} onClick={onClick}>
      {children}
      {badge > 0 ? <span className="rail-badge">{badge > 99 ? "99+" : badge}</span> : dot ? <span className="rail-dot" /> : null}
      <span className="rail-tip" role="tooltip">
        <span className="rt-label">
          {label}
          {note && <span className="rt-note">{note}</span>}
        </span>
        {hint && (
          <span className="rt-keys">
            {[...hint].map((k, i) => (
              <kbd key={i}>{k}</kbd>
            ))}
          </span>
        )}
      </span>
    </button>
  );
}

/** "⇧⌘O" → "Shift+Meta+O", for assistive tech. */
const keysAria = (hint: string) => [...hint].map((k) => ({ "⇧": "Shift", "⌘": "Meta", "⌥": "Alt", "⌃": "Control" })[k] ?? k.toUpperCase()).join("+");

function FamilyTabs({ families, family, onFamily, sections, sessions, projectId }: { families: Family[]; family: Family | undefined; onFamily: (id: string) => void; sections: Section[]; sessions: Session[]; projectId: string }) {
  const { act } = useStore();
  const [creating, setCreating] = useState(false);
  const live = (fid: string) => {
    const ids = new Set(sections.filter((s) => s.familyId === fid).map((s) => s.id));
    return sessions.some((s) => ids.has(s.sectionId) && s.status === "running");
  };
  return (
    <div className="fam-tabs" role="tablist" aria-label="Spaces">
      {families.map((f) => {
        const I = familyIcons[f.icon] ?? familyIcons.folder;
        return (
          <button key={f.id} role="tab" aria-selected={f.id === family?.id} aria-label={f.name} className={clsx("fam-tab", f.id === family?.id && "on")} onClick={() => onFamily(f.id)} title={f.name}>
            <I size={15} strokeWidth={1.75} />
            {live(f.id) && <span className="live" />}
          </button>
        );
      })}
      <button className={clsx("fam-tab add", creating && "on")} title="New space" aria-label="New space" onMouseDown={(e) => e.stopPropagation()} onClick={() => setCreating((c) => !c)}>
        <Plus size={14} strokeWidth={1.75} />
      </button>
      {creating && (
        <NewSpace
          projectId={projectId}
          onClose={() => setCreating(false)}
          onSave={async (f) => {
            const r = await act(rpc<{ id: string }>("space.create", { projectId, ...f }));
            if (r) {
              setCreating(false);
              onFamily(r.id);
            }
          }}
        />
      )}
    </div>
  );
}

function ProjectSwitcher({ project, onProject, onNew }: { project: Project; onProject: (id: string) => void; onNew: () => void }) {
  const { snap } = useStore();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", esc);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", esc);
    };
  }, [open]);

  const running = (pid: string) => {
    const famIds = new Set(snap.families.filter((f) => f.projectId === pid).map((f) => f.id));
    const secIds = new Set(snap.sections.filter((x) => famIds.has(x.familyId)).map((x) => x.id));
    return snap.sessions.filter((x) => secIds.has(x.sectionId) && x.status === "running").length;
  };

  return (
    <div ref={ref} className={clsx("proj", open && "open")}>
      <button className="proj-btn" aria-label="Switch project" onClick={() => setOpen((o) => !o)}>
        <ProjectMark name={project.name} icon={project.icon} />
        <span className="proj-name">{project.name}</span>
        <ChevronsUpDown size={13} className="proj-chev" />
      </button>
      {open && (
        <div className="menu proj-menu" role="menu">
          <div className="menu-label">Projects</div>
          {snap.projects.map((pr, i) => {
            const r = running(pr.id);
            return (
              <button
                key={pr.id}
                role="menuitem"
                className={clsx("menu-item", pr.id === project.id && "cur")}
                onClick={() => {
                  onProject(pr.id);
                  setOpen(false);
                }}
              >
                <ProjectMark name={pr.name} icon={pr.icon} small />
                <span className="pm-text">
                  {pr.name}
                  {pr.org && <span>{pr.org}</span>}
                </span>
                <span className="r">
                  {pr.id === project.id ? <Check size={13} /> : r > 0 ? <span className="pm-live">{r} running</span> : null}
                  {i < 9 && <kbd className="pm-key">⌘{i + 1}</kbd>}
                </span>
              </button>
            );
          })}
          <div className="menu-sep" />
          <button
            className="menu-item"
            role="menuitem"
            style={{ color: "var(--fg-2)" }}
            onClick={() => {
              setOpen(false);
              onNew();
            }}
          >
            <Plus size={14} style={{ margin: "0 3px" }} />
            New project
          </button>
        </div>
      )}
    </div>
  );
}

export function ProjectMark({ name, icon, small }: { name: string; icon?: string | null; small?: boolean }) {
  if (icon) {
    return (
      <span className={clsx("proj-mark img", small && "sm")}>
        <img src={icon} alt="" draggable={false} />
      </span>
    );
  }
  return <span className={clsx("proj-mark", small && "sm")}>{name.trim().charAt(0).toUpperCase() || "?"}</span>;
}

/** Reads an image file into a square PNG data URL, cropped to the center, small enough to keep in the database. */
export function projectIconFromFile(file: File, size = 128): Promise<string> {
  return new Promise((resolve, reject) => {
    if (!file.type.startsWith("image/")) return reject(new Error("Choose an image file"));
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      URL.revokeObjectURL(url);
      const w = img.naturalWidth || size;
      const h = img.naturalHeight || size;
      const side = Math.min(w, h);
      const canvas = document.createElement("canvas");
      canvas.width = size;
      canvas.height = size;
      const ctx = canvas.getContext("2d");
      if (!ctx) return reject(new Error("Could not read the image"));
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(img, (w - side) / 2, (h - side) / 2, side, side, 0, 0, size, size);
      resolve(canvas.toDataURL("image/png"));
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error("Could not read the image"));
    };
    img.src = url;
  });
}

function SectionBlock({
  sec,
  sessions: all,
  collapsed,
  onToggle,
  activeId,
  onSelect,
  onDeleted,
  onAdd,
  destinations,
  drag,
  dragged,
  onDragStart,
}: {
  destinations: Destination[];
  drag?: SessionDrag;
  dragged: React.MutableRefObject<boolean>;
  onDragStart: (e: React.PointerEvent, s: Session) => void;
  sec: Section;
  sessions: Session[];
  collapsed: boolean;
  onToggle: () => void;
  activeId?: string;
  onSelect: (id: string) => void;
  onDeleted: (id: string) => void;
  onAdd: () => void;
}) {
  const { act } = useStore();
  const [menu, setMenu] = useState(false);
  const [filter, setFilter] = useState<Filter>("all");
  const [renaming, setRenaming] = useState<string | null>(null);
  const [ctx, setCtx] = useState<{ id: string; at: SessionMenuAt } | null>(null);
  const [renamingSession, setRenamingSession] = useState<{ id: string; text: string } | null>(null);
  const [deleting, setDeleting] = useState<Session | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const counts = sectionCounts(all);
  const sessions = liveSessions(all);
  const done = counts.done;
  const isRelease = !!sec.stage;
  const shown = withChildrenUnderParent(all.filter((s) => matchesFilter(s, filter)));
  const ctxSession = ctx ? all.find((s) => s.id === ctx.id) : undefined;
  const closeCtx = useCallback(() => setCtx(null), []);
  const dropHere = drag?.to?.sectionId === sec.id;
  const dropBefore = dropHere ? drag!.to!.beforeId : undefined;

  // The Archived view empties itself once the last archived session is restored or deleted.
  useEffect(() => {
    if (filter === "archived" && counts.archived === 0) setFilter("all");
  }, [filter, counts.archived]);

  const saveSessionTitle = (s: Session) => {
    const typed = renamingSession?.text ?? null;
    setRenamingSession(null);
    renameSession(act, s, typed);
  };

  useEffect(() => {
    if (!menu) return;
    const close = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setMenu(false);
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [menu]);

  const rename = async () => {
    const t = (renaming ?? "").trim();
    setRenaming(null);
    if (t && t !== sec.title) await act(rpc("section.update", { id: sec.id, title: t }));
  };

  return (
    <div className={clsx("sec", dropHere && "drop-target")} ref={ref} data-section={sec.title} data-section-id={sec.id}>
      <div className={clsx("sec-head", menu && "menu-open")} onClick={onToggle}>
        <ChevronRight size={12} className={clsx("chev", !collapsed && "open")} />
        {renaming !== null ? (
          <input
            className="sec-rename"
            autoFocus
            value={renaming}
            aria-label="Section name"
            onClick={(e) => e.stopPropagation()}
            onChange={(e) => setRenaming(e.target.value)}
            onBlur={rename}
            onKeyDown={(e) => {
              if (e.key === "Enter") rename();
              if (e.key === "Escape") setRenaming(null);
            }}
          />
        ) : (
          <span className={clsx("sec-title", isRelease && "ver")}>{isRelease ? `v${sec.title}` : sec.title}</span>
        )}
        {isRelease && sec.stage !== "shipped" && <span className="sec-tag">{stageLabel[sec.stage!]}</span>}
        {filter !== "all" && <span className="sec-tag">· {filterLabel[filter]}</span>}
        <span className="sec-right">
          <span className="sec-actions" onClick={(e) => e.stopPropagation()}>
            <button className={clsx("icon-btn sm", (menu || filter !== "all") && "on")} title="Filter and section options" aria-label={`Options for ${sec.title}`} onClick={() => setMenu((m) => !m)}>
              <ListFilter size={13} />
            </button>
            <button className="icon-btn sm" title="New session in this section" aria-label={`New session in ${sec.title}`} onClick={onAdd}>
              <Plus size={14} />
            </button>
          </span>
          {isRelease && sec.stage !== "shipped" ? (
            <span className="ring" title={`${done}/${sessions.length} done`}>
              <Ring value={done} total={sessions.length} />
            </span>
          ) : (
            <span className="sec-count">{sessions.length}</span>
          )}
        </span>
        {menu && (
          <div className="menu sec-menu" role="menu" onClick={(e) => e.stopPropagation()}>
            <div className="menu-label">Show</div>
            {(Object.keys(filterLabel) as Filter[])
              .filter((f) => f !== "archived" || counts.archived > 0)
              .map((f) => (
              <button
                key={f}
                role="menuitemradio"
                aria-checked={filter === f}
                className="menu-item"
                onClick={() => {
                  setFilter(f);
                  setMenu(false);
                }}
              >
                <span style={{ width: 14 }}>{filter === f && <Check size={13} />}</span>
                {filterLabel[f]}
                {f === "archived" && <span className="r">{counts.archived}</span>}
              </button>
            ))}
            {isRelease && (
              <>
                <div className="menu-sep" />
                <div className="menu-label">Stage</div>
                {(Object.keys(stageLabel) as Stage[]).map((st) => (
                  <button
                    key={st}
                    role="menuitemradio"
                    aria-checked={sec.stage === st}
                    className="menu-item"
                    onClick={() => {
                      setMenu(false);
                      act(rpc("section.update", { id: sec.id, stage: st }));
                    }}
                  >
                    <span style={{ width: 14 }}>{sec.stage === st && <Check size={13} />}</span>
                    {stageLabel[st]}
                  </button>
                ))}
              </>
            )}
            <div className="menu-sep" />
            <button
              className="menu-item"
              role="menuitem"
              onClick={() => {
                setMenu(false);
                setRenaming(sec.title);
              }}
            >
              <span style={{ width: 14 }} />
              Rename
            </button>
            <button
              className="menu-item danger"
              role="menuitem"
              onClick={() => {
                setMenu(false);
                act(rpc("section.delete", { id: sec.id }), "Section deleted");
              }}
            >
              <span style={{ width: 14 }} />
              Delete section
            </button>
          </div>
        )}
      </div>
      {!collapsed && (
        <div className={clsx("sec-items", dropHere && dropBefore === null && "drop-end")}>
          {shown.map((s) =>
            renamingSession?.id === s.id ? (
              <div key={s.id} className="nav editing" data-session={s.title}>
                {isArchived(s) ? <Archive size={14} className="archived-ico" /> : <StatusIcon status={s.status} />}
                <input
                  className="sec-rename"
                  autoFocus
                  onFocus={(e) => e.currentTarget.select()}
                  value={renamingSession.text}
                  aria-label="Session title"
                  onChange={(e) => setRenamingSession({ id: s.id, text: e.target.value })}
                  onBlur={() => saveSessionTitle(s)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") saveSessionTitle(s);
                    if (e.key === "Escape") setRenamingSession(null);
                  }}
                />
              </div>
            ) : (
              <button
                key={s.id}
                className={clsx("nav", shown.some((o) => o.id === s.parentSessionId) && "nested", activeId === s.id && "active", s.unread > 0 && !isArchived(s) && "unread", isArchived(s) && "archived", ctx?.id === s.id && "ctx", drag?.id === s.id && "lifted", dropBefore === s.id && "drop-before")}
                onPointerDown={(e) => onDragStart(e, s)}
                onClick={() => !dragged.current && onSelect(s.id)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setCtx({ id: s.id, at: { x: e.clientX, y: e.clientY } });
                }}
                onKeyDown={(e) => {
                  if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
                    e.preventDefault();
                    const r = e.currentTarget.getBoundingClientRect();
                    setCtx({ id: s.id, at: { x: r.left + 24, y: r.bottom + 2 } });
                  }
                }}
                title={s.branch ?? s.title}
                data-session={s.title}
                data-session-id={s.id}
              >
                {isArchived(s) ? <Archive size={14} className="archived-ico" /> : <StatusIcon status={s.status} />}
                <span className={clsx("grow", s.provisional === 1 && "provisional")}>{s.title}</span>
              </button>
            ),
          )}
          {shown.length === 0 && (
            <div className="sec-empty">
              {sessions.length === 0 ? "Empty ·" : "Nothing matches ·"}
              {sessions.length === 0 ? <button onClick={onAdd}>create a session</button> : <button onClick={() => setFilter("all")}>show all</button>}
            </div>
          )}
        </div>
      )}
      {ctx && ctxSession && (
        <SessionContextMenu
          at={ctx.at}
          archived={isArchived(ctxSession)}
          onClose={closeCtx}
          onRename={() => setRenamingSession({ id: ctxSession.id, text: ctxSession.title })}
          onArchive={() => archiveSession(act, ctxSession)}
          onRestore={() => restoreSession(act, ctxSession)}
          onDelete={() => setDeleting(ctxSession)}
          destinations={destinations}
          currentSectionId={ctxSession.sectionId}
          onMove={(to) => moveSession(act, ctxSession, to)}
          onCloseSession={!ctxSession.phase && ctxSession.status !== "done" && !isArchived(ctxSession) ? () => closeSession(act, ctxSession) : undefined}
        />
      )}
      {deleting && <DeleteSessionDialog session={deleting} onClose={() => setDeleting(null)} onDeleted={onDeleted} />}
    </div>
  );
}

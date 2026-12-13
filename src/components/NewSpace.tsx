import clsx from "clsx";
import { Check, FolderOpen, GitBranch, MessageSquare } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { isTauri, pickFolder } from "../api";
import { useStore } from "../store";
import { DEFAULT_WORKTREE_COPY, phases, type Family, type FamilyIcon } from "../types";
import { familyIcons } from "./Avatar";
import { SentryProjectSelect } from "./SentryProjectSelect";

const iconChoices: FamilyIcon[] = ["code", "server", "globe", "mobile", "desktop", "rocket", "idea", "megaphone", "book", "users", "briefcase", "palette"];

export interface SpaceInput {
  name: string;
  kind: Family["kind"];
  icon: FamilyIcon;
  repoPath?: string;
  context: string;
  /** Only sent when the project is connected to Sentry; empty clears the choice. */
  sentryProject?: string;
  /** Development spaces: files copied into new worktrees; null follows the project. */
  worktreeCopy?: string | null;
}

/** Popover to create a space, or edit one when `initial` is given. */
export function NewSpace({
  onSave,
  onClose,
  onDelete,
  initial,
  canDelete,
  projectId: newIn,
}: {
  onSave: (f: SpaceInput) => void;
  onClose: () => void;
  onDelete?: () => void;
  initial?: Family;
  canDelete?: boolean;
  /** The project a new space is created in. */
  projectId?: string;
}) {
  const editing = !!initial;
  const [name, setName] = useState(initial?.name ?? "");
  const [kind, setKind] = useState<Family["kind"]>(initial?.kind ?? "dev");
  const [repo, setRepo] = useState(initial?.repoPath ?? "");
  const [icon, setIcon] = useState<FamilyIcon>(initial?.icon ?? "code");
  const [context, setContext] = useState(initial?.context ?? "");
  const [sentryProject, setSentryProject] = useState(initial?.sentryProject ?? "");
  const { snap } = useStore();
  const projectId = initial?.projectId ?? newIn;
  const projectCopy = snap.projects.find((p) => p.id === projectId)?.worktreeCopy ?? DEFAULT_WORKTREE_COPY;
  const [ownCopy, setOwnCopy] = useState(initial?.worktreeCopy != null);
  const [copy, setCopy] = useState(initial?.worktreeCopy ?? projectCopy);
  const sentry = snap.integrations.find((i) => i.projectId === initial?.projectId && i.kind === "sentry" && i.status === "connected" && i.config.org);
  const showSentry = editing && kind === "dev" && !!sentry;
  const [confirmDelete, setConfirmDelete] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const down = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && onClose();
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", down);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", down);
      window.removeEventListener("keydown", key);
    };
  }, [onClose]);

  // An existing space keeps its type: releases stay where they are.
  const locked = (k: Family["kind"]) => editing && k !== initial!.kind;
  const valid = !!name.trim();
  const submit = () => {
    if (!valid) return;
    onSave({ name: name.trim(), kind, icon, repoPath: repo.trim(), context: context.trim(), ...(showSentry ? { sentryProject } : {}), ...(kind === "dev" ? { worktreeCopy: ownCopy ? copy : null } : {}) });
  };

  return (
    <div
      className="newspace"
      ref={ref}
      role="dialog"
      aria-label={editing ? "Space settings" : "New space"}
      onKeyDown={(e) => {
        if (e.key === "Enter" && (e.target as HTMLElement).tagName === "INPUT") submit();
      }}
    >
      <div className="ns-title">{editing ? "Space settings" : "New space"}</div>

      <label className="ns-field">
        <span>Name</span>
        <input autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="e.g. Web app, Sales, Ops" />
      </label>

      <div className="ns-field">
        <span>Type</span>
        <div className="ns-types">
          <button className={clsx("ns-type", kind === "dev" && "on")} onClick={() => setKind("dev")} aria-pressed={kind === "dev"} disabled={locked("dev")}>
            <span className="ns-type-head">
              <GitBranch size={14} strokeWidth={1.75} />
              Development
              {kind === "dev" && <Check size={13} className="ns-check" />}
            </span>
            <span className="ns-type-desc">Releases, branches and PRs. Sessions go through {phases.map((p) => p.label).join(" → ")}.</span>
          </button>
          <button className={clsx("ns-type", kind === "general" && "on")} onClick={() => setKind("general")} aria-pressed={kind === "general"} disabled={locked("general")}>
            <span className="ns-type-head">
              <MessageSquare size={14} strokeWidth={1.75} />
              General
              {kind === "general" && <Check size={13} className="ns-check" />}
            </span>
            <span className="ns-type-desc">Free-form sections. Sessions are plain conversations, no phases.</span>
          </button>
        </div>
      </div>

      <label className="ns-field">
        <span>
          Repository folder <em className="ns-opt">optional</em>
        </span>
        <div className="ns-inline">
          <input value={repo} onChange={(e) => setRepo(e.target.value)} placeholder="~/code/my-repo" className="mono-input" aria-label="Repository folder" />
          {isTauri() && (
            <button
              className="btn sm"
              type="button"
              onClick={async () => {
                const p = await pickFolder();
                if (p) setRepo(p);
              }}
            >
              <FolderOpen size={12} /> Browse
            </button>
          )}
        </div>
        <span className="ns-hint">
          {kind === "dev"
            ? "A local git repository. Worktrees are created inside it, in .worktrees/. You can add it later; sessions need one."
            : "Any folder: a git repository, or a plain folder holding several. Sessions run in it, so Claude reads its code, CLAUDE.md and skills — and changes files only when asked."}
        </span>
      </label>

      {kind === "dev" && (
        <div className="ns-field">
          <span>Files copied into new worktrees</span>
          <label className="ns-same">
            <input type="checkbox" checked={!ownCopy} onChange={(e) => setOwnCopy(!e.target.checked)} />
            Same as the project{!ownCopy && <code>{projectCopy.split("\n").join(", ") || "nothing"}</code>}
          </label>
          {ownCopy && (
            <textarea className="mono-input wt-copy-ns" rows={3} value={copy} onChange={(e) => setCopy(e.target.value)} placeholder="Nothing is copied" spellCheck={false} aria-label="Files copied into new worktrees" />
          )}
          <span className="ns-hint">Files git doesn't track, like .env, copied from the repository into each session's worktree. One pattern per line, as in .gitignore.</span>
        </div>
      )}

      {showSentry && initial && (
        <div className="ns-field">
          <span>Sentry project</span>
          <SentryProjectSelect projectId={initial.projectId} value={sentryProject} onChange={setSentryProject} />
          <span className="ns-hint">Issues from this Sentry project show up in Issues &amp; feedback, and sessions of this space can query it.</span>
        </div>
      )}

      <label className="ns-field">
        <span>
          Context for Claude <em className="ns-opt">optional</em>
        </span>
        <textarea
          rows={4}
          value={context}
          onChange={(e) => setContext(e.target.value)}
          placeholder={
            kind === "dev"
              ? "e.g. Focus on apps/web/src — that's where the core lives. Don't touch packages/shared without asking. Run tests with pnpm test:web."
              : "e.g. Audience is small-business owners. Tone: calm and direct. Always write in English."
          }
        />
        <span className="ns-hint">Given to Claude at the start of every new session in this space. Sessions already started keep the context they began with.</span>
      </label>

      <div className="ns-field">
        <span>Icon</span>
        <div className="ns-icons">
          {iconChoices.map((i) => {
            const I = familyIcons[i];
            return (
              <button key={i} className={clsx("ns-icon", icon === i && "on")} onClick={() => setIcon(i)} aria-label={`Icon ${i}`} aria-pressed={icon === i}>
                <I size={14} strokeWidth={1.75} />
              </button>
            );
          })}
        </div>
      </div>

      <div className="ns-foot">
        {editing && onDelete && canDelete && (
          <button className={clsx("btn sm", confirmDelete && "danger-btn")} onClick={() => (confirmDelete ? onDelete() : setConfirmDelete(true))}>
            {confirmDelete ? "Confirm delete" : "Delete space"}
          </button>
        )}
        <span className="spacer" />
        <button className="btn sm" onClick={onClose}>
          Cancel
        </button>
        <button className="btn sm primary" disabled={!valid} onClick={submit}>
          {editing ? "Save" : "Create space"}
        </button>
      </div>
    </div>
  );
}

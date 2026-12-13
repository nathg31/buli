import { rpc } from "./api";
import type { ToastAction } from "./store";
import type { Session } from "./types";

type Act = <T>(p: Promise<T> | (() => Promise<T>), ok?: string, action?: ToastAction) => Promise<T | undefined>;

// ------------------------------------------------------------------ pure helpers (tested)

export type SessionFilter = "all" | "active" | "needs" | "done" | "archived";
export const sessionFilterLabel: Record<SessionFilter, string> = { all: "All sessions", active: "Active", needs: "Waiting on you", done: "Done", archived: "Archived" };

export const isArchived = (s: Pick<Session, "archivedAt">) => s.archivedAt != null;

/** Sessions that appear in lists and counts: everything but the archived ones. */
export const liveSessions = <S extends Pick<Session, "archivedAt">>(list: S[]): S[] => list.filter((s) => !isArchived(s));

/** Archived sessions only match the "archived" filter; every other filter leaves them out. */
export function matchesFilter(s: Pick<Session, "status" | "archivedAt">, f: SessionFilter): boolean {
  if (f === "archived") return isArchived(s);
  if (isArchived(s)) return false;
  return f === "all" || (f === "active" && s.status !== "done") || (f === "needs" && (s.status === "review" || s.status === "error")) || (f === "done" && s.status === "done");
}

/** What a section header shows: counts never include archived sessions. */
export function sectionCounts(list: Pick<Session, "status" | "archivedAt">[]) {
  const live = liveSessions(list);
  return { total: live.length, done: live.filter((s) => s.status === "done").length, archived: list.length - live.length };
}

/** The title to save, or null when nothing should be sent (empty or unchanged). */
export function nextTitle(current: string, typed: string | null): string | null {
  const t = (typed ?? "").trim();
  return t && t !== current ? t : null;
}

/** A section's sessions in the order they are listed: where they were put, newest first otherwise. */
export function sidebarOrder<S extends Pick<Session, "position" | "createdAt">>(list: S[]): S[] {
  return [...list].sort((a, b) => (a.position ?? 0) - (b.position ?? 0) || b.createdAt - a.createdAt);
}

export function withChildrenUnderParent<S extends Pick<Session, "id" | "parentSessionId">>(list: S[]): S[] {
  const listedIds = new Set(list.map((s) => s.id));
  const withDescendants = (s: S): S[] => [s, ...list.filter((c) => c.parentSessionId === s.id).flatMap(withDescendants)];
  return list.filter((s) => !s.parentSessionId || !listedIds.has(s.parentSessionId)).flatMap(withDescendants);
}

/**
 * The position that puts a session just above `beforeId` in `list` (a section's sessions in their
 * order, without the one moved), or at the end when `beforeId` is null.
 */
export function dropPosition(list: Pick<Session, "id" | "position">[], beforeId: string | null): number {
  const i = beforeId == null ? -1 : list.findIndex((s) => s.id === beforeId);
  if (i < 0) return list.length ? (list[list.length - 1].position ?? 0) + 1 : 0;
  const next = list[i].position ?? 0;
  return i === 0 ? next - 1 : ((list[i - 1].position ?? 0) + next) / 2;
}

// ------------------------------------------------------------------ actions

export function restoreSession(act: Act, s: Pick<Session, "id" | "title">) {
  return act(rpc("session.restore", { id: s.id }), `“${s.title}” restored`);
}

/** Closes a session without phases: Claude stops, it shows as done. A new message reopens it. */
export function closeSession(act: Act, s: Pick<Session, "id" | "title">) {
  return act(rpc("session.close", { id: s.id }), `“${s.title}” closed`);
}

export function archiveSession(act: Act, s: Pick<Session, "id" | "title">) {
  return act(rpc("session.archive", { id: s.id }), `“${s.title}” archived`, { label: "Undo", run: () => void act(rpc("session.restore", { id: s.id })) });
}

/** Into another section, of this space or another one; the toast offers to put it back. */
export function moveSession(act: Act, s: Pick<Session, "id" | "title" | "sectionId">, to: { sectionId: string; label: string }) {
  return act(rpc("session.update", { id: s.id, sectionId: to.sectionId }), `“${s.title}” moved to ${to.label}`, { label: "Undo", run: () => void act(rpc("session.update", { id: s.id, sectionId: s.sectionId })) });
}

/** Dropped somewhere in the sidebar: another place in its section, or into another one (the toast offers to put it back). */
export function placeSession(act: Act, s: Pick<Session, "id" | "title" | "sectionId" | "position">, to: { sectionId: string; position: number; label: string }) {
  const p = rpc("session.update", { id: s.id, sectionId: to.sectionId, position: to.position });
  if (to.sectionId === s.sectionId) return act(p);
  return act(p, `“${s.title}” moved to ${to.label}`, { label: "Undo", run: () => void act(rpc("session.update", { id: s.id, sectionId: s.sectionId, position: s.position })) });
}

export function renameSession(act: Act, s: Pick<Session, "id" | "title">, typed: string | null) {
  const t = nextTitle(s.title, typed);
  return t ? act(rpc("session.update", { id: s.id, title: t })) : Promise.resolve(undefined);
}

import { describe, expect, it, vi } from "vitest";
import { archiveSession, withChildrenUnderParent, liveSessions, matchesFilter, nextTitle, renameSession, sectionCounts, type SessionFilter } from "../sessionActions";
import type { Session } from "../types";

vi.mock("../api", () => ({ rpc: vi.fn((method: string, params: unknown) => Promise.resolve({ method, params })) }));

type S = Pick<Session, "status" | "archivedAt">;
const s = (status: Session["status"], archivedAt: number | null = null): S => ({ status, archivedAt });

describe("session filters", () => {
  const list = [s("idle"), s("done"), s("review"), s("error"), s("running"), s("done", 10), s("idle", 20)];
  const count = (f: SessionFilter) => list.filter((x) => matchesFilter(x, f)).length;

  it("leaves archived sessions out of every regular filter", () => {
    expect(count("all")).toBe(5);
    expect(count("active")).toBe(4);
    expect(count("needs")).toBe(2);
    expect(count("done")).toBe(1);
  });

  it("the archived filter shows only archived sessions, whatever their status", () => {
    expect(count("archived")).toBe(2);
    expect(list.filter((x) => matchesFilter(x, "archived")).map((x) => x.status)).toEqual(["done", "idle"]);
  });

  it("section counts and the done ring ignore archived sessions", () => {
    expect(sectionCounts(list)).toEqual({ total: 5, done: 1, archived: 2 });
    expect(sectionCounts([])).toEqual({ total: 0, done: 0, archived: 0 });
    expect(liveSessions(list)).toHaveLength(5);
  });
});

describe("rename", () => {
  it("ignores empty or unchanged titles and trims the rest", () => {
    expect(nextTitle("Fix it", "")).toBeNull();
    expect(nextTitle("Fix it", "   ")).toBeNull();
    expect(nextTitle("Fix it", null)).toBeNull();
    expect(nextTitle("Fix it", " Fix it ")).toBeNull();
    expect(nextTitle("Fix it", "  Fix the meter ")).toBe("Fix the meter");
  });

  it("only calls the daemon when the title changes", async () => {
    const act = vi.fn((p: unknown) => Promise.resolve(p));
    await renameSession(act as never, { id: "s1", title: "Old" }, "Old");
    expect(act).not.toHaveBeenCalled();
    await renameSession(act as never, { id: "s1", title: "Old" }, "New");
    expect(act).toHaveBeenCalledTimes(1);
    expect(await act.mock.calls[0][0]).toEqual({ method: "session.update", params: { id: "s1", title: "New" } });
  });
});

describe("archive", () => {
  it("archives with an Undo that restores the same session", async () => {
    const act = vi.fn((p: unknown) => Promise.resolve(p));
    await archiveSession(act as never, { id: "s1", title: "Drag and drop" });
    const [p, ok, action] = act.mock.calls[0] as unknown as [Promise<unknown>, string, { label: string; run: () => void }];
    expect(await p).toEqual({ method: "session.archive", params: { id: "s1" } });
    expect(ok).toBe("“Drag and drop” archived");
    expect(action.label).toBe("Undo");
    action.run();
    expect(await act.mock.calls[1][0]).toEqual({ method: "session.restore", params: { id: "s1" } });
  });
});

describe("children under their parent", () => {
  const row = (id: string, parentSessionId: string | null = null) => ({ id, parentSessionId });
  const ids = (list: { id: string }[]) => list.map((x) => x.id);

  it("lists each child right after its parent, grandchildren after the child, other sessions keep their place", () => {
    const list = [row("a"), row("a1", "a"), row("b"), row("a2", "a"), row("a1x", "a1")];
    expect(ids(withChildrenUnderParent(list))).toEqual(["a", "a1", "a1x", "a2", "b"]);
  });

  it("keeps a child whose parent is not in the list, at its own place", () => {
    expect(ids(withChildrenUnderParent([row("b"), row("orphan", "gone"), row("a")]))).toEqual(["b", "orphan", "a"]);
  });
});

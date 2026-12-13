import { describe, expect, it, vi } from "vitest";
import { capability } from "../modules/host";
import { activeModules, moduleOn } from "../modules/registry";
import type { BuliModule, ModuleCtx } from "../modules/types";
import type { Family } from "../types";

// The registry is tested with stand-ins: the real modules pull in the whole UI.
vi.mock("../modules/ide", () => ({ ide: fake("ide") }));
vi.mock("../modules/git", () => ({ git: fake("git") }));
vi.mock("../modules/issues", () => ({ issues: fake("issues") }));
vi.mock("../modules/todos", () => ({ todos: fake("todos", { spaces: "all" }) }));
vi.mock("../modules/services", () => ({ services: fake("services", { spaces: "all" }) }));
vi.mock("../modules/cook", () => ({ cook: fake("cook", { spaces: "all" }) }));

function fake(id: string, extra: Partial<BuliModule> = {}): BuliModule {
  return { id, name: id, description: "", icon: (() => null) as unknown as BuliModule["icon"], Screen: () => null, nav: { label: id, slot: "tools" }, ...extra };
}

const dev = { id: "sp1", kind: "dev" } as Family;
const general = { id: "sp2", kind: "general" } as Family;
const ctx = { mode: "home" } as ModuleCtx;

describe("which modules are on", () => {
  it("every module is on until the user turns it off", () => {
    expect(moduleOn(undefined, "git")).toBe(true);
    expect(moduleOn({}, "git")).toBe(true);
    expect(moduleOn({ git: false }, "git")).toBe(false);
    expect(moduleOn({ git: false }, "ide")).toBe(true);
  });

  it("a Development space gets the modules that are on, in the registry's order", () => {
    expect(activeModules(undefined, dev).map((m) => m.id)).toEqual(["ide", "git", "issues", "todos", "services", "cook"]);
    expect(activeModules({ git: false }, dev).map((m) => m.id)).toEqual(["ide", "issues", "todos", "services", "cook"]);
    expect(activeModules({ ide: false, git: false, issues: false, todos: false, services: false, cook: false }, dev)).toEqual([]);
  });

  it("other spaces get only the modules made for every space", () => {
    expect(activeModules(undefined, general).map((m) => m.id)).toEqual(["todos", "services", "cook"]);
    expect(activeModules({ todos: false }, general).map((m) => m.id)).toEqual(["services", "cook"]);
    expect(activeModules({ todos: false, services: false, cook: false }, general)).toEqual([]);
    const all = [fake("a"), fake("b", { spaces: "all" }), fake("c", { spaces: "dev" })];
    expect(activeModules(undefined, general, all).map((m) => m.id)).toEqual(["b"]);
    expect(activeModules(undefined, dev, all).map((m) => m.id)).toEqual(["a", "b", "c"]);
  });

  it("no space gets none", () => {
    expect(activeModules(undefined, undefined)).toEqual([]);
  });
});

describe("capabilities", () => {
  it("is callable when a module that is on provides it", () => {
    const run = vi.fn();
    const mods = [fake("git"), fake("ide", { provides: { "editor.open": run } })];
    const open = capability(mods, ctx, "editor.open");
    open?.({ checkout: "main", path: "src/a.ts", line: 3 });
    expect(run).toHaveBeenCalledWith(ctx, { checkout: "main", path: "src/a.ts", line: 3 });
  });

  it("is undefined when its module is off, so the caller hides the link", () => {
    const all = [fake("ide", { provides: { "editor.open": vi.fn() } }), fake("git")];
    expect(capability(activeModules({ ide: false }, dev, all), ctx, "editor.open")).toBeUndefined();
    expect(capability(activeModules({}, dev, all), ctx, "editor.open")).toBeTypeOf("function");
  });
});

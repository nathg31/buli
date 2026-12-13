import { describe, expect, it } from "vitest";

/**
 * The module boundary, checked on the source: a module never imports another one, the app only
 * reaches modules through the registry, and the daemon only through `modules::ALL`.
 */

// Path (from `src/`) → source text.
const sources = Object.fromEntries(
  Object.entries(import.meta.glob<string>("../**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }))
    // The tests themselves (`./x.test.ts` from here) are not part of the app.
    .filter(([path]) => path.startsWith("../"))
    .map(([path, text]) => [path.slice(3), text] as const),
);
const rust = Object.fromEntries(Object.entries(import.meta.glob<string>("../../crates/buli-daemon/src/**/*.rs", { query: "?raw", import: "default", eager: true })).map(([path, text]) => [path.replace(/^.*\/crates\/buli-daemon\/src\//, ""), text] as const));

/** `ide` for a file of the IDE module; undefined for the contract files and everything outside. */
function moduleOf(path: string): string | undefined {
  const m = /^modules\/([^/]+)\//.exec(path);
  return m?.[1];
}

/** The relative imports of a file as paths from `src/`, without extension; a folder stands for its index. */
function imports(path: string): string[] {
  const dir = path.split("/").slice(0, -1);
  return [...sources[path].matchAll(/(?:from|import)\s+"(\.[^"]+)"/g)].map((m) => {
    const out = [...dir];
    for (const part of m[1].split("/")) {
      if (part === "..") out.pop();
      else if (part !== ".") out.push(part);
    }
    const p = out.join("/");
    return `${p}/index.tsx` in sources || `${p}/index.ts` in sources ? `${p}/index` : p;
  });
}

const files = Object.keys(sources);
const moduleIds = [...new Set(files.map(moduleOf).filter((m): m is string => !!m))].sort();

describe("module boundaries", () => {
  it("finds the sources and the modules", () => {
    expect(files).toContain("App.tsx");
    expect(Object.keys(rust)).toContain("api.rs");
    expect(moduleIds).toEqual(["cook", "git", "ide", "issues", "services", "todos"]);
  });

  it("a module never imports another module", () => {
    const bad = files.flatMap((f) => {
      const mine = moduleOf(f);
      if (!mine) return [];
      return imports(f)
        .filter((i) => {
          const theirs = moduleOf(i);
          return theirs && theirs !== mine;
        })
        .map((i) => `${f} → ${i}`);
    });
    expect(bad).toEqual([]);
  });

  it("the app reaches modules only through the registry, the host and the contract", () => {
    const allowed = new Set(["modules/registry", "modules/host", "modules/types"]);
    const bad = files.flatMap((f) => {
      // The registry is where modules are listed; the modules themselves are checked above.
      if (moduleOf(f) || f === "modules/registry.ts") return [];
      return imports(f)
        .filter((i) => i.startsWith("modules/") && !allowed.has(i))
        .map((i) => `${f} → ${i}`);
    });
    expect(bad).toEqual([]);
  });

  it("the contract and the host do not know any module", () => {
    for (const f of ["modules/types.ts", "modules/host.tsx"]) expect(imports(f).filter((i) => moduleOf(i))).toEqual([]);
  });

  it("the daemon names its modules only inside modules/", () => {
    const bad = Object.keys(rust).filter((f) => !f.startsWith("modules/") && /modules::(ide|git_tree|issues|todos|services|cook)\b/.test(rust[f]));
    expect(bad).toEqual([]);
  });
});

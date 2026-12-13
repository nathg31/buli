import { describe, expect, it } from "vitest";
import { ago, choiceQuestions, dateLabel, duration, findMarks, formatBytes, groupTranscript, joinAnswer, parseInline, parseMarkdown, relTime, slug, splitName, stepLabel, tokens, toolArg, toolLabel, toolPrefixesFromText, waitingLabel } from "../lib";
import type { JournalItem } from "../types";

const row = (seq: number, kind: JournalItem["kind"], payload: unknown): JournalItem => ({ sessionId: "s", seq, ts: 0, kind, phase: null, revision: 1, payload });

describe("time formatting", () => {
  const now = 1_800_000_000_000;
  it("relTime picks the right unit", () => {
    expect(relTime(now - 10_000, now)).toBe("now");
    expect(relTime(now - 5 * 60_000, now)).toBe("5m");
    expect(relTime(now - 3 * 3_600_000, now)).toBe("3h");
    expect(relTime(now - 2 * 86_400_000, now)).toBe("2d");
    expect(relTime(now - 21 * 86_400_000, now)).toBe("3w");
    expect(relTime(now - 120 * 86_400_000, now)).toBe("4mo");
  });
  it("relTime never goes negative for clocks slightly ahead", () => {
    expect(relTime(now + 5_000, now)).toBe("now");
  });
  it("ago reads as a sentence", () => {
    expect(ago(now - 10_000, now)).toBe("just now");
    expect(ago(now - 5 * 60_000, now)).toBe("5m ago");
  });
  it("duration", () => {
    expect(duration(4_200)).toBe("4s");
    expect(duration(125_000)).toBe("2m 05s");
    expect(duration(3_780_000)).toBe("1h 03m");
  });
  it("dateLabel names today, tomorrow and yesterday", () => {
    const ref = new Date(2026, 10, 27, 12, 0);
    expect(dateLabel(new Date(2026, 10, 27, 9, 30).getTime(), ref)).toMatch(/^Today /);
    expect(dateLabel(new Date(2026, 10, 28, 9, 30).getTime(), ref)).toMatch(/^Tomorrow /);
    expect(dateLabel(new Date(2026, 10, 26, 23, 59).getTime(), ref)).toMatch(/^Yesterday /);
    expect(dateLabel(new Date(2026, 10, 20, 9, 30).getTime(), ref)).not.toMatch(/Today|Tomorrow|Yesterday/);
  });
  it("tokens", () => {
    expect(tokens(950)).toBe("950");
    expect(tokens(12_400)).toBe("12 k");
    expect(tokens(3_250_000)).toBe("3.3 M");
  });
});

describe("slug", () => {
  it("strips accents, punctuation and edge dashes", () => {
    expect(slug("  Réparer l'été — vite! ")).toBe("reparer-l-ete-vite");
  });
  it("respects the max length without a trailing dash", () => {
    expect(slug("link todo to email thread", 10)).toBe("link-todo");
  });
});

describe("tools", () => {
  it("labels buli and other MCP tools readably", () => {
    expect(toolLabel("mcp__buli__save_artifact")).toBe("buli · save artifact");
    expect(toolLabel("Bash")).toBe("Bash");
  });
  it("summarises a call from its input", () => {
    expect(toolArg("Read", { file_path: "/a/b/c/d.ts" })).toBe("c/d.ts");
    expect(toolArg("Bash", { command: "pnpm test" })).toBe("pnpm test");
    expect(toolArg("Grep", { pattern: "foo", path: "/x/y/z" })).toBe("foo in y/z");
    expect(toolArg("X", undefined)).toBe("");
  });
});

describe("simulator steps", () => {
  it("says what Claude did on the simulator", () => {
    expect(stepLabel("mcp__buli__sim_tap", { x: 210.4, y: 640 })).toBe("Tapped at 210, 640");
    expect(stepLabel("mcp__buli__sim_tap", { x: 10, y: 20, hold_ms: 800 })).toBe("Long-pressed at 10, 20");
    expect(stepLabel("mcp__buli__sim_swipe", { x1: 360, y1: 1200, x2: 360, y2: 400 })).toBe("Swiped from 360, 1200 to 360, 400");
    expect(stepLabel("mcp__buli__sim_type", { text: "hello\nworld" })).toBe("Typed “hello↵world”");
    expect(stepLabel("mcp__buli__sim_press", { key: "home" })).toBe("Pressed home");
    expect(stepLabel("mcp__buli__sim_screenshot", {})).toBe("Looked at the simulator");
    expect(stepLabel("mcp__buli__sim_launch", { bundle_id: "com.example.orbit", relaunch: true })).toBe("Relaunched com.example.orbit");
    expect(stepLabel("mcp__buli__sim_open_url", { url: "orbit://inbox" })).toBe("Opened orbit://inbox on the simulator");
  });
  it("says what is coming while the call is still being written", () => {
    expect(stepLabel("mcp__buli__sim_tap", {})).toBe("Tapping the simulator");
    expect(stepLabel("mcp__buli__sim_type", undefined)).toBe("Typing on the simulator");
  });
  it("shows simulator calls as steps, unlike the other buli tools", () => {
    const blocks = groupTranscript([
      row(1, "user", { text: "check it" }),
      row(2, "tool_use", { id: "a", name: "mcp__buli__sim_tap", input: { x: 5, y: 6 } }),
      row(3, "tool_result", { toolUseId: "a", isError: false }),
      row(4, "tool_use", { id: "b", name: "mcp__buli__save_artifact", input: { kind: "plan" } }),
      row(5, "tool_result", { toolUseId: "b", isError: false }),
      row(6, "text", { text: "done" }),
    ]);
    const tools = blocks.find((b) => b.type === "tools");
    if (!tools || tools.type !== "tools") throw new Error("expected a tools block");
    expect(tools.steps.map((s) => s.label)).toEqual(["Tapped at 5, 6"]);
  });
});

describe("groupTranscript", () => {
  it("does not show the EnterPlanMode call as a step", () => {
    const blocks = groupTranscript([
      row(1, "user", { text: "plan it" }),
      row(2, "tool_use", { id: "a", name: "EnterPlanMode", input: {} }),
      row(3, "tool_result", { toolUseId: "a", isError: false }),
      row(4, "tool_use", { id: "b", name: "Read", input: { file_path: "/r/x.ts" } }),
    ]);
    const tools = blocks.find((b) => b.type === "tools");
    if (!tools || tools.type !== "tools") throw new Error("expected a tools block");
    expect(tools.steps.map((s) => s.id)).toEqual(["b"]);
  });
  it("collapses consecutive tool calls and attaches results", () => {
    const blocks = groupTranscript([
      row(1, "user", { text: "go" }),
      row(2, "tool_use", { id: "a", name: "Read", input: { file_path: "/r/x.ts" } }),
      row(3, "tool_result", { toolUseId: "a", isError: false }),
      row(4, "tool_use", { id: "b", name: "Bash", input: { command: "false" } }),
      row(5, "tool_result", { toolUseId: "b", isError: true }),
      row(6, "tool_use", { id: "c", name: "Write", input: { file_path: "/r/y.ts" } }),
      row(7, "text", { text: "done" }),
    ]);
    expect(blocks.map((b) => b.type)).toEqual(["item", "tools", "item"]);
    const tools = blocks[1];
    if (tools.type !== "tools") throw new Error("expected a tools block");
    expect(tools.steps.map((s) => [s.kind, s.status])).toEqual([
      ["read", "ok"],
      ["bash", "error"],
      ["edit", "running"],
    ]);
  });
  it("describes each step and folds what Claude says between two actions into the block", () => {
    const at = (seq: number, kind: JournalItem["kind"], payload: unknown): JournalItem => ({ ...row(seq, kind, payload), ts: seq * 1000 });
    const blocks = groupTranscript([
      at(1, "user", { text: "go" }),
      at(2, "text", { text: "Let me look." }),
      at(3, "tool_use", { id: "a", name: "Read", input: { file_path: "/r/src/lib.ts" } }),
      at(4, "tool_result", { toolUseId: "a" }),
      at(5, "text", { text: "Now the helpers." }),
      at(6, "tool_use", { id: "b", name: "Bash", input: { command: "pnpm test", description: "Run the unit tests" } }),
      at(9, "tool_result", { toolUseId: "b" }),
      at(10, "text", { text: "All green." }),
    ]);
    expect(blocks.map((b) => b.type)).toEqual(["item", "item", "tools", "item"]);
    const tools = blocks[2];
    if (tools.type !== "tools") throw new Error("expected a tools block");
    expect(tools.steps.map((s) => [s.kind, s.label])).toEqual([
      ["read", "Read lib.ts"],
      ["note", "Now the helpers."],
      ["bash", "Run the unit tests"],
    ]);
    expect([tools.steps[0].ts, tools.steps[2].endTs]).toEqual([3000, 9000]);
    // Text still being written is never folded away, and neither is text before a question.
    const live = groupTranscript([at(1, "tool_use", { id: "a", name: "Read" }), at(2, "text", { text: "Hm", streaming: true }), at(3, "tool_use", { id: "b", name: "Read" })]);
    expect(live.map((b) => b.type)).toEqual(["tools", "item", "tools"]);
    const asked = groupTranscript([at(1, "tool_use", { id: "a", name: "Read" }), at(2, "text", { text: "One question." }), at(3, "question", { id: "q" }), at(4, "tool_use", { id: "b", name: "Read" })]);
    expect(asked.map((b) => b.type)).toEqual(["tools", "item", "item", "tools"]);
  });
  it("keeps a pending permission request as a card and folds it in once answered", () => {
    const at = (seq: number, kind: JournalItem["kind"], payload: unknown): JournalItem => ({ ...row(seq, kind, payload), ts: seq * 1000 });
    const before = [at(1, "tool_use", { id: "a", name: "Bash", input: { command: "pnpm lint" } }), at(2, "permission", { requestId: "r", tool: "Bash", status: "pending" })];
    expect(groupTranscript(before).map((b) => b.type)).toEqual(["tools", "item"]);
    const after = groupTranscript([
      before[0],
      at(2, "permission", { requestId: "r", tool: "Bash", status: "allowed", remembered: "rules" }),
      at(3, "tool_result", { toolUseId: "a" }),
      at(4, "text", { text: "Next." }),
      at(5, "tool_use", { id: "b", name: "Write", input: { file_path: "/r/a.ts" } }),
      at(6, "permission", { requestId: "s", tool: "Write", status: "denied" }),
      at(7, "tool_result", { toolUseId: "b", isError: true }),
      at(8, "text", { text: "Done." }),
    ]);
    expect(after.map((b) => b.type)).toEqual(["tools", "item"]);
    const tools = after[0];
    if (tools.type !== "tools") throw new Error("expected a tools block");
    expect(tools.steps.map((s) => s.label)).toEqual(["Ran pnpm lint", "Always allowed · Bash", "Next.", "Wrote a.ts", "Denied · Write"]);
  });
  it("keeps answered questions and plans as cards, and shows no step for their tool calls", () => {
    const blocks = groupTranscript([
      row(1, "tool_use", { id: "a", name: "AskUserQuestion", input: {} }),
      row(2, "permission", { requestId: "r", tool: "AskUserQuestion", status: "allowed" }),
      row(3, "tool_use", { id: "b", name: "ExitPlanMode", input: {} }),
      row(4, "permission", { requestId: "s", tool: "ExitPlanMode", status: "denied" }),
      row(5, "tool_use", { id: "c", name: "Bash", input: { command: "ls" } }),
      row(6, "permission", { requestId: "t", tool: "Bash", status: "allowed" }),
    ]);
    expect(blocks.map((b) => (b.type === "item" ? b.item.payload.tool : "tools"))).toEqual(["AskUserQuestion", "ExitPlanMode", "tools"]);
  });
  it("says what a pending request waits for", () => {
    expect(waitingLabel("AskUserQuestion")).toBe("Waiting for your answer");
    expect(waitingLabel("ExitPlanMode")).toBe("Waiting for your approval");
    expect(waitingLabel("Bash")).toBe("Waiting for your permission");
  });
  it("joins several picks and a written answer with commas", () => {
    expect(joinAnswer(["Mon", "Wed"], "")).toBe("Mon, Wed");
    expect(joinAnswer(["Mon"], "  Friday  ")).toBe("Mon, Friday");
    expect(joinAnswer([], "   ")).toBe("");
  });
  it("reads the questions of a tool input, and nothing from anything else", () => {
    expect(choiceQuestions({ questions: [{ question: "Which?", options: [] }] }).map((q) => q.question)).toEqual(["Which?"]);
    expect(choiceQuestions({ questions: "nope" })).toEqual([]);
    expect(choiceQuestions(undefined)).toEqual([]);
  });
  it("says what is coming while a call is still being written", () => {
    expect(stepLabel("Bash", {})).toBe("Running a command");
    expect(stepLabel("Read", undefined)).toBe("Reading a file");
  });
  it("words steps from the tool and its target", () => {
    expect(stepLabel("Edit", { file_path: "/r/a/Sidebar.tsx", description: "x" })).toBe("Edited Sidebar.tsx");
    expect(stepLabel("Bash", { command: "cargo test\n-p buli-daemon" })).toBe("Ran cargo test");
    expect(stepLabel("Grep", { pattern: "useQuery" })).toBe("Searched for useQuery");
    expect(stepLabel("mcp__github__list_prs", { repo: "a/b" })).toBe("github list prs · a/b");
    expect(stepLabel("Task", { description: "Explore the codebase", prompt: "..." })).toBe("Explore the codebase");
  });
  it("leaves out Buli's own tools, which already show as artifacts, questions or gates", () => {
    const blocks = groupTranscript([row(1, "tool_use", { id: "a", name: "mcp__buli__save_artifact" }), row(2, "tool_result", { toolUseId: "a" }), row(3, "artifact", { id: "x" }), row(4, "tool_use", { id: "b", name: "mcp__github__list" })]);
    expect(blocks.map((b) => b.type)).toEqual(["item", "tools"]);
  });
  it("starts a new run after any other row", () => {
    const blocks = groupTranscript([row(1, "tool_use", { id: "a", name: "Read" }), row(2, "artifact", { id: "x" }), row(3, "tool_use", { id: "b", name: "Read" })]);
    expect(blocks.map((b) => b.type)).toEqual(["tools", "item", "tools"]);
  });
  it("hides Buli's own kickoff messages and empty finished text", () => {
    const blocks = groupTranscript([row(1, "user", { text: "[Buli · phase: Plan]", hidden: true }), row(2, "text", { text: "" }), row(3, "text", { text: "", streaming: true })]);
    expect(blocks).toHaveLength(1);
  });
});

describe("markdown", () => {
  it("parses inline code, strong, emphasis and links", () => {
    expect(parseInline("Run `pnpm test` **now**, *please* — see [docs](https://x.dev/a).")).toEqual([
      { t: "text", s: "Run " },
      { t: "code", s: "pnpm test" },
      { t: "text", s: " " },
      { t: "strong", s: "now" },
      { t: "text", s: ", " },
      { t: "em", s: "please" },
      { t: "text", s: " — see " },
      { t: "link", s: "docs", href: "https://x.dev/a" },
      { t: "text", s: "." },
    ]);
  });
  it("keeps snake_case intact", () => {
    expect(parseInline("call link_todo_to_email here")).toEqual([{ t: "text", s: "call link_todo_to_email here" }]);
  });
  it("never turns a javascript: link into a link", () => {
    expect(parseInline("[x](javascript:alert(1))").some((i) => i.t === "link")).toBe(false);
  });
  it("parses blocks", () => {
    const md = "# Title\n\nFirst line\nsecond line\n\n- a\n- b\n  more b\n\n1. one\n2) two\n\n```ts\nconst a = 1;\n# not a heading\n```\n\n---\n";
    const b = parseMarkdown(md);
    expect(b.map((x) => x.t)).toEqual(["h", "p", "ul", "ol", "code", "hr"]);
    expect(b[1]).toEqual({ t: "p", inl: [{ t: "text", s: "First line second line" }] });
    expect(b[2].t === "ul" && b[2].items).toHaveLength(2);
    expect(b[2].t === "ul" && b[2].items[1].map((i) => i.s).join("")).toBe("b more b");
    expect(b[3].t === "ol" && b[3].items).toHaveLength(2);
    expect(b[4]).toEqual({ t: "code", lang: "ts", s: "const a = 1;\n# not a heading" });
  });
  it("keeps formatting inside bold text", () => {
    expect(parseInline("**`Composer.tsx`** : ok")).toEqual([
      { t: "strong", s: "`Composer.tsx`", inl: [{ t: "code", s: "Composer.tsx" }] },
      { t: "text", s: " : ok" },
    ]);
  });
  it("nests indented list items, whatever their marker", () => {
    const b = parseMarkdown("- **Rust**\n  - one\n  - two\n    1. deep\n- TS\n\n- flat\n- list");
    expect(b.map((x) => x.t)).toEqual(["ul"]);
    expect(b[0].t === "ul" && b[0].depth).toEqual([0, 1, 1, 2, 0, 0, 0]);
    const flat = parseMarkdown("- a\n- b");
    expect(flat[0].t === "ul" && flat[0].depth).toBeUndefined();
  });
  it("parses tables", () => {
    const b = parseMarkdown("Before\n\n| Source | How |\n|---|---|\n| Drop | `onDragDropEvent` |\n| Attach | picker |\n\nAfter");
    expect(b.map((x) => x.t)).toEqual(["p", "table", "p"]);
    const t = b[1];
    expect(t.t === "table" && t.head.map((c) => c[0].s)).toEqual(["Source", "How"]);
    expect(t.t === "table" && t.rows).toHaveLength(2);
    expect(t.t === "table" && t.rows[0][1]).toEqual([{ t: "code", s: "onDragDropEvent" }]);
    // A lone pipe in prose is not a table.
    expect(parseMarkdown("a | b\nnext").map((x) => x.t)).toEqual(["p"]);
  });
  it("survives an unterminated code fence", () => {
    expect(parseMarkdown("```\nhalf")).toEqual([{ t: "code", lang: "", s: "half" }]);
  });
});

describe("findMarks", () => {
  it("finds words regardless of case and accents, and merges overlaps", () => {
    expect(findMarks("Été à l'ETE", ["ete"])).toEqual([
      [0, 3],
      [8, 11],
    ]);
    expect(findMarks("abcdef", ["abc", "bcd"])).toEqual([[0, 4]]);
    expect(findMarks("abc", ["", "zzz"])).toEqual([]);
  });
});

describe("attachment names", () => {
  it("splitName keeps the last 8 characters for middle truncation", () => {
    expect(splitName("login.tsx")).toEqual(["login.tsx", ""]);
    expect(splitName("Screenshot 2026-11-27 at 14.32.05.png")).toEqual(["Screenshot 2026-11-27 at 14.3", "2.05.png"]);
    expect(splitName("quarterly-revenue-final-v3.xlsx")).toEqual(["quarterly-revenue-final", "-v3.xlsx"]);
  });
  it("toolPrefixesFromText splits on commas and drops blanks", () => {
    expect(toolPrefixesFromText("mcp__betterstack, mcp__playwright ,, ")).toEqual(["mcp__betterstack", "mcp__playwright"]);
    expect(toolPrefixesFromText("  ")).toEqual([]);
  });
  it("formatBytes rounds like Finder", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(4_200)).toBe("4 KB");
    expect(formatBytes(812 * 1024)).toBe("812 KB");
    expect(formatBytes(1.2 * 1024 * 1024)).toBe("1.2 MB");
    expect(formatBytes(25 * 1024 * 1024)).toBe("25 MB");
  });
});

import { layoutQuestion } from "../lib";

describe("layoutQuestion", () => {
  it("splits a one-line question into points, choices and recommendations", () => {
    const q = "Five points. **1. Who drives it?** a) You, by hand. b) Claude. c) Both. → Reco: c). **2. Where?** a) In the session. b) Apart.";
    expect(layoutQuestion(q)).toBe(
      "Five points.\n\n**1. Who drives it?**\n- **a)** You, by hand.\n- **b)** Claude.\n- **c)** Both.\n\n→ Reco: c).\n\n**2. Where?**\n- **a)** In the session.\n- **b)** Apart.",
    );
  });
  it("leaves text that already has line breaks alone", () => {
    expect(layoutQuestion("Pick one:\n- a\n- b")).toBe("Pick one:\n- a\n- b");
    expect(layoutQuestion("Which file (a) or b)?")).toBe("Which file (a) or b)?");
  });
});

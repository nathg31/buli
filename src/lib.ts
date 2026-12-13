/** Pure helpers: time formatting, transcript grouping, a small Markdown parser. Unit-tested. */
import type { JournalItem } from "./types";

export function relTime(ms: number, now = Date.now()): string {
  const s = Math.max(0, Math.floor((now - ms) / 1000));
  if (s < 45) return "now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h}h`;
  const d = Math.round(h / 24);
  if (d < 14) return `${d}d`;
  const w = Math.round(d / 7);
  if (w < 9) return `${w}w`;
  return `${Math.round(d / 30)}mo`;
}

/** "just now" / "5m ago" — for sentences, where a bare "now ago" would read wrong. */
export function ago(ms: number, now = Date.now()): string {
  const t = relTime(ms, now);
  return t === "now" ? "just now" : `${t} ago`;
}

export function duration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

export function dateLabel(ms: number, now = new Date()): string {
  const d = new Date(ms);
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(d) - day(now)) / 86_400_000);
  if (diff === 0) return `Today ${time}`;
  if (diff === 1) return `Tomorrow ${time}`;
  if (diff === -1) return `Yesterday ${time}`;
  return `${d.toLocaleDateString([], { weekday: "short", day: "numeric", month: "short" })} ${time}`;
}

export function tokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)} M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)} k`;
  return String(n);
}

export function slug(s: string, max = 40): string {
  return s
    .toLowerCase()
    .normalize("NFD")
    .replace(/[̀-ͯ]/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "")
    .slice(0, max)
    .replace(/-$/, "");
}

/* ---------- Transcript ---------- */

export interface ToolStep {
  id: string;
  name: string;
  arg: string;
  /** What the step does, in words: "Read lib.ts", or the description Claude gave its command. */
  label: string;
  /** `note`: something Claude said between two actions. `asked`: a permission request you answered. */
  kind: "read" | "edit" | "bash" | "search" | "other" | "note" | "asked";
  status: "running" | "ok" | "error";
  seq: number;
  ts: number;
  /** When the step's result arrived. */
  endTs?: number;
}

export type TranscriptBlock =
  | { type: "item"; item: JournalItem }
  | { type: "tools"; seq: number; steps: ToolStep[] };

const toolKind = (name: string): ToolStep["kind"] => {
  if (/^(Read|NotebookRead)$/.test(name)) return "read";
  if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(name)) return "edit";
  if (/^(Bash|BashOutput|KillShell)$/.test(name)) return "bash";
  if (/^(Grep|Glob|WebSearch|WebFetch|ToolSearch)$/.test(name)) return "search";
  return "other";
};

/** One line describing what a tool call does, from its input. */
export function toolArg(_name: string, input: Record<string, unknown> | undefined): string {
  const i = input ?? {};
  const s = (k: string) => (typeof i[k] === "string" ? (i[k] as string) : "");
  const short = (p: string) => p.split("/").slice(-2).join("/");
  if (s("file_path")) return short(s("file_path"));
  if (s("command")) return s("command");
  if (s("pattern")) return s("path") ? `${s("pattern")} in ${short(s("path"))}` : s("pattern");
  if (s("query")) return s("query");
  if (s("url")) return s("url");
  if (s("title")) return s("title");
  if (s("kind")) return s("kind");
  if (s("phase")) return s("phase");
  if (s("question")) return s("question");
  if (s("description")) return s("description");
  const first = Object.values(i).find((v) => typeof v === "string") as string | undefined;
  return first ?? "";
}

export const toolLabel = (name: string) => name.replace(/^mcp__buli__/, "buli · ").replace(/^mcp__/, "").replace(/_+/g, " ");

const SIM_TOOL = /^mcp__buli__sim_/;

/** What Claude did on the iOS simulator, in words. */
function simLabel(name: string, i: Record<string, unknown>): string {
  const n = (k: string) => (typeof i[k] === "number" ? Math.round(i[k] as number) : "?");
  const s = (k: string) => (typeof i[k] === "string" ? (i[k] as string) : "");
  const short = (t: string) => (t.length > 40 ? `${t.slice(0, 40)}…` : t);
  switch (name.replace(SIM_TOOL, "")) {
    case "tap":
      if (typeof i.x !== "number") return "Tapping the simulator";
      return `${typeof i.hold_ms === "number" && i.hold_ms > 400 ? "Long-pressed" : "Tapped"} at ${n("x")}, ${n("y")}`;
    case "swipe":
      return typeof i.x1 === "number" ? `Swiped from ${n("x1")}, ${n("y1")} to ${n("x2")}, ${n("y2")}` : "Swiping on the simulator";
    case "type":
      return s("text") ? `Typed “${short(s("text").replace(/\n/g, "↵"))}”` : "Typing on the simulator";
    case "press":
      return s("key") ? `Pressed ${s("key")}` : "Pressing a key on the simulator";
    case "screenshot":
      return "Looked at the simulator";
    case "launch":
      return s("bundle_id") ? `${i.relaunch === true ? "Relaunched" : "Launched"} ${s("bundle_id")}` : "Launching an app on the simulator";
    case "open_url":
      return s("url") ? `Opened ${s("url")} on the simulator` : "Opening a URL on the simulator";
    case "connect":
      return "Connected a simulator";
    case "list":
      return "Listed the simulators";
  }
  return "Used the simulator";
}

export const choiceTool = "AskUserQuestion";
export const planTool = "ExitPlanMode";
const hasOwnCard = (tool: unknown) => tool === choiceTool || tool === planTool;

const answered = (it: JournalItem) => it.kind === "permission" && it.payload.status !== "pending" && !hasOwnCard(it.payload.tool);

export const waitingLabel = (tool: unknown) => (tool === choiceTool ? "Waiting for your answer" : tool === planTool ? "Waiting for your approval" : "Waiting for your permission");

export interface ChoiceQuestion {
  question: string;
  header?: string;
  multiSelect?: boolean;
  options: { label: string; description?: string }[];
}

export const choiceQuestions = (input: Record<string, unknown> | undefined): ChoiceQuestion[] => (Array.isArray(input?.questions) ? (input.questions as ChoiceQuestion[]) : []);

export const joinAnswer = (picked: string[], own: string) => [...picked, own.trim()].filter(Boolean).join(", ");

/** A step in words: Claude's own description when it gave one, else a phrase built from the tool and its target. */
export function stepLabel(name: string, input: Record<string, unknown> | undefined): string {
  const i = input ?? {};
  if (SIM_TOOL.test(name)) return simLabel(name, i);
  const s = (k: string) => (typeof i[k] === "string" ? (i[k] as string).trim() : "");
  const file = s("file_path").split("/").pop() ?? "";
  // While Claude is still writing a call, its input is empty: say what is coming, not half a phrase.
  const pending: Record<string, string> = { Read: "Reading a file", Edit: "Editing a file", MultiEdit: "Editing a file", Write: "Writing a file", Bash: "Running a command", Grep: "Searching", Glob: "Looking for files", WebSearch: "Searching the web", WebFetch: "Reading a page" };
  if (pending[name] && !(file || s("command") || s("pattern") || s("query") || s("url") || s("description"))) return pending[name];
  if (s("description") && !/^(Read|Edit|Write|MultiEdit)$/.test(name)) return s("description");
  switch (name) {
    case "Read":
    case "NotebookRead":
      return `Read ${file}`;
    case "Edit":
    case "MultiEdit":
    case "NotebookEdit":
      return `Edited ${file}`;
    case "Write":
      return `Wrote ${file}`;
    case "Bash":
      return `Ran ${s("command").split("\n")[0]}`;
    case "Grep":
      return `Searched for ${s("pattern")}`;
    case "Glob":
      return `Looked for files matching ${s("pattern")}`;
    case "WebSearch":
      return `Searched the web for ${s("query")}`;
    case "WebFetch":
      return `Read ${s("url").replace(/^https?:\/\//, "")}`;
    case "TodoWrite":
      return "Updated its task list";
  }
  const arg = toolArg(name, input).split("\n")[0];
  return arg ? `${toolLabel(name)} · ${arg}` : toolLabel(name);
}

/** Buli tools whose call is the work itself (a mockup, a spec): what Claude is doing while it writes one. */
const BULI_WORK: Record<string, (i: Record<string, unknown>) => string> = {
  save_design: (i) => (i.title ? `Drawing “${i.title}”` : "Drawing a mockup"),
  save_artifact: (i) => (i.title ? `Writing “${i.title}”` : i.kind ? `Writing the ${i.kind}` : "Writing a document"),
  report_review: () => "Writing the review",
  save_summary: () => "Writing the summary",
  add_manual_test: (i) => (i.title ? `Adding the test “${i.title}”` : "Adding a manual test"),
  ask_user: () => "Writing a question",
};

/**
 * What Claude is doing right now, in a few words, from the last rows of a running turn.
 * Fills the gaps the transcript leaves: buli tool calls have no row of their own until they land,
 * and between two steps Claude is thinking.
 */
export function liveActivity(items: JournalItem[]): string {
  for (let k = items.length - 1; k >= 0; k--) {
    const it = items[k];
    if (it.kind === "tool_result" || (it.kind === "text" && !it.payload.text && !it.payload.streaming)) return "Thinking";
    if (it.kind === "text") return it.payload.streaming ? "Writing" : "Thinking";
    if (it.kind !== "tool_use") return "Thinking";
    const name = String(it.payload.name ?? "");
    const buli = BULI_WORK[name.replace(/^mcp__buli__/, "")];
    const input = (it.payload.input ?? {}) as Record<string, unknown>;
    const label = name.startsWith("mcp__buli__") && buli ? buli(input) : stepLabel(name, it.payload.streaming ? {} : input);
    const chars = Number(it.payload.chars ?? 0);
    return chars >= 2000 ? `${label} · ${Math.round(chars / 1000)}k characters` : label;
  }
  return "Thinking";
}

/**
 * Turn journal rows into what the transcript shows. Everything Claude does between two things
 * worth reading on their own collapses into one block: tool calls, their results, and what Claude
 * says in passing between two actions. The text after the last action stays outside, as the reply.
 * buli tool calls that already produce their own row (artifacts, questions, gates) are not shown twice;
 * what Claude does on the simulator has no row of its own, so it is shown as a step.
 */
export function groupTranscript(items: JournalItem[]): TranscriptBlock[] {
  const results = new Map<string, JournalItem>();
  for (const it of items) if (it.kind === "tool_result") results.set(it.payload.toolUseId, it);
  const isTool = (it: JournalItem) => {
    const name = String(it.payload.name ?? "");
    return it.kind === "tool_use" && name !== "EnterPlanMode" && !hasOwnCard(name) && (!name.startsWith("mcp__buli__") || SIM_TOOL.test(name));
  };
  // moreWork[i]: an action follows row i before anything else that stands on its own.
  const moreWork: boolean[] = new Array(items.length).fill(false);
  let ahead = false;
  for (let i = items.length - 1; i >= 0; i--) {
    moreWork[i] = ahead;
    const it = items[i];
    if (isTool(it)) ahead = true;
    else if (it.kind !== "text" && it.kind !== "tool_result" && it.kind !== "tool_use" && !answered(it)) ahead = false;
  }
  const out: TranscriptBlock[] = [];
  let run: ToolStep[] | null = null;
  items.forEach((it, idx) => {
    if (it.kind === "tool_result") return;
    if (it.kind === "tool_use") {
      if (!isTool(it)) return;
      const res = results.get(it.payload.id);
      const step: ToolStep = {
        id: it.payload.id,
        name: toolLabel(it.payload.name ?? "tool"),
        arg: toolArg(it.payload.name ?? "", it.payload.input),
        label: stepLabel(it.payload.name ?? "tool", it.payload.input),
        kind: toolKind(it.payload.name ?? ""),
        status: res ? (res.payload.isError ? "error" : "ok") : "running",
        seq: it.seq,
        ts: it.ts,
        endTs: res?.ts,
      };
      if (!run) {
        run = [];
        out.push({ type: "tools", seq: it.seq, steps: run });
      }
      run.push(step);
      return;
    }
    if (it.kind === "text" && !it.payload.text && !it.payload.streaming) return;
    // Once answered, a permission request is part of the work it allowed, not a card of its own.
    if (answered(it)) {
      const p = it.payload;
      const verdict = p.status === "allowed" ? (p.remembered === "rules" ? "Always allowed" : p.remembered === "edits" ? "Allowed, edits accepted" : p.remembered === "auto" ? "Allowed, no more questions" : "Allowed once") : p.status === "denied" ? "Denied" : "Not answered";
      if (!run) {
        run = [];
        out.push({ type: "tools", seq: it.seq, steps: run });
      }
      run.push({ id: `asked-${it.seq}`, name: String(p.tool ?? ""), arg: "", label: `${verdict} · ${p.tool ?? "tool"}`, kind: "asked", status: p.status === "allowed" ? "ok" : "error", seq: it.seq, ts: it.ts, endTs: it.ts });
      return;
    }
    // A remark between two actions belongs to the work in progress, not to the answer.
    if (it.kind === "text" && run && moreWork[idx] && !it.payload.streaming) {
      const text = String(it.payload.text);
      run.push({ id: `note-${it.seq}`, name: "", arg: text, label: text.split("\n")[0], kind: "note", status: "ok", seq: it.seq, ts: it.ts, endTs: it.ts });
      return;
    }
    run = null;
    if (it.kind === "user" && it.payload.hidden) return;
    out.push({ type: "item", item: it });
  });
  return out;
}

/* ---------- Markdown (small, safe: produces a tree, never HTML strings) ---------- */

/** `inl` is set on bold / italic text that itself contains formatting, e.g. bold around code. */
export type Inline = { t: "text" | "code" | "strong" | "em"; s: string; inl?: Inline[] } | { t: "link"; s: string; href: string };
export type MdBlock =
  | { t: "h"; level: number; inl: Inline[] }
  | { t: "p"; inl: Inline[] }
  /** `depth` gives each item's nesting level (0 = top), when the list has nested items. */
  | { t: "ul" | "ol"; items: Inline[][]; depth?: number[]; /** First number of an ordered list that does not start at 1. */ start?: number }
  /** `s` is the quoted text without its `>` markers, as it should be copied. */
  | { t: "quote"; s: string; blocks: MdBlock[] }
  | { t: "table"; head: Inline[][]; rows: Inline[][][] }
  | { t: "code"; lang: string; s: string }
  | { t: "hr" };

function nested(t: "strong" | "em", s: string): Inline {
  const inl = parseInline(s);
  return inl.length === 1 && inl[0].t === "text" ? { t, s } : { t, s, inl };
}

/** Cells of a `| a | b |` table row. */
const cells = (line: string) => line.trim().replace(/^\|/, "").replace(/\|$/, "").split(/(?<!\\)\|/).map((c) => c.trim());
const isTableRule = (line: string | undefined) => !!line && /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/.test(line) && line.includes("|");

export function parseInline(src: string): Inline[] {
  const out: Inline[] = [];
  const re = /(`[^`\n]+`)|(\*\*[^*\n]+\*\*)|(\[[^\]\n]+\]\((https?:\/\/[^)\s]+)\))|(\*[^*\n]+\*)|(_[^_\n]+_)/g;
  let last = 0;
  for (const m of src.matchAll(re)) {
    const i = m.index!;
    // `_x_` only counts as emphasis at word boundaries (snake_case must stay intact).
    if (m[6] && ((i > 0 && /\w/.test(src[i - 1])) || /\w/.test(src[i + m[0].length] ?? ""))) continue;
    if (i > last) out.push({ t: "text", s: src.slice(last, i) });
    if (m[1]) out.push({ t: "code", s: m[1].slice(1, -1) });
    else if (m[2]) out.push(nested("strong", m[2].slice(2, -2)));
    else if (m[3]) out.push({ t: "link", s: m[3].slice(1, m[3].indexOf("](")), href: m[4] });
    else out.push(nested("em", m[0].slice(1, -1)));
    last = i + m[0].length;
  }
  if (last < src.length) out.push({ t: "text", s: src.slice(last) });
  return out;
}

/**
 * A question Claude wrote on one line ("**1. Who drives it?** a) You b) Claude → Reco: b) **2. …")
 * laid out as Markdown: a paragraph per numbered point, the lettered choices as a list, the
 * recommendation on its own line. Text that already has line breaks is left as written.
 */
export function layoutQuestion(text: string): string {
  if (text.includes("\n")) return text;
  return text
    .replace(/\s*(\*\*\d+[.)]\s)/g, "\n\n$1")
    .replace(/(?<=[.?!:»*])\s+([a-f])\)\s+/g, "\n- **$1)** ")
    .replace(/\s+→\s*/g, "\n\n→ ")
    .trim();
}

/** `breaks` keeps the line breaks inside paragraphs, as in a quoted message or email. */
export function parseMarkdown(src: string, breaks = false): MdBlock[] {
  const lines = src.replace(/\r\n/g, "\n").split("\n");
  const out: MdBlock[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length) out.push({ t: "p", inl: parseInline(para.join(breaks ? "\n" : " ")) });
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fence = /^\s*```(\w*)\s*$/.exec(line);
    if (fence) {
      flush();
      const body: string[] = [];
      i++;
      while (i < lines.length && !/^\s*```\s*$/.test(lines[i])) body.push(lines[i++]);
      out.push({ t: "code", lang: fence[1], s: body.join("\n") });
      continue;
    }
    if (/^\s*>/.test(line)) {
      flush();
      const body: string[] = [];
      while (i < lines.length && /^\s*>/.test(lines[i])) body.push(lines[i++].replace(/^\s*> ?/, ""));
      i--;
      const s = body.join("\n").trim();
      if (s) out.push({ t: "quote", s, blocks: parseMarkdown(s, true) });
      continue;
    }
    const h = /^(#{1,6})\s+(.*)$/.exec(line);
    if (h) {
      flush();
      out.push({ t: "h", level: h[1].length, inl: parseInline(h[2].trim()) });
      continue;
    }
    if (/^\s*(-{3,}|\*{3,})\s*$/.test(line)) {
      flush();
      out.push({ t: "hr" });
      continue;
    }
    if (line.includes("|") && isTableRule(lines[i + 1])) {
      flush();
      const head = cells(line).map(parseInline);
      const rows: Inline[][][] = [];
      i += 2;
      while (i < lines.length && lines[i].includes("|") && lines[i].trim()) rows.push(cells(lines[i++]).map(parseInline));
      i--;
      out.push({ t: "table", head, rows });
      continue;
    }
    const li = /^(\s*)(?:([-*+])|(\d+)[.)])\s+(.*)$/.exec(line);
    if (li) {
      flush();
      type List = Extract<MdBlock, { t: "ul" | "ol" }>;
      const kind = li[2] ? "ul" : "ol";
      const indent = Math.floor(li[1].replace(/\t/g, "  ").length / 2);
      const prev = out[out.length - 1];
      // An indented item nests under the list above it, whatever its own marker.
      const open = prev && (prev.t === "ul" || prev.t === "ol") && (prev.t === kind || indent > 0) ? (prev as List) : undefined;
      const list = open ?? ((out.push({ t: kind, items: [] }), out[out.length - 1]) as List);
      // A list cut by a quote or a code block goes on with its own numbers.
      if (!open && kind === "ol" && Number(li[3]) !== 1) list.start = Number(li[3]);
      list.items.push(parseInline(li[4]));
      const depth = open ? Math.min(indent, 4) : 0;
      if (depth > 0 || list.depth) {
        list.depth ??= list.items.slice(0, -1).map(() => 0);
        list.depth.push(depth);
      }
      continue;
    }
    if (!line.trim()) {
      flush();
      continue;
    }
    // Continuation of a list item (indented line right after it).
    const prev = out[out.length - 1];
    if (!para.length && prev && (prev.t === "ul" || prev.t === "ol") && /^\s{2,}\S/.test(line)) {
      const items = prev.items;
      items[items.length - 1] = [...items[items.length - 1], { t: "text", s: " " }, ...parseInline(line.trim())];
      continue;
    }
    para.push(line.trim());
  }
  flush();
  return out;
}

/** Character ranges of `words` inside `text`, accent- and case-insensitive, for highlighting. */
export function findMarks(text: string, words: string[]): [number, number][] {
  const norm = text.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();
  // NFD can change length; only trust offsets when it did not.
  const hay = norm.length === text.length ? norm : text.toLowerCase();
  const marks: [number, number][] = [];
  for (const w of words) {
    if (!w) continue;
    let i = hay.indexOf(w);
    while (i >= 0) {
      marks.push([i, i + w.length]);
      i = hay.indexOf(w, i + w.length);
    }
  }
  marks.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const m of marks) {
    const last = merged[merged.length - 1];
    if (last && m[0] <= last[1]) last[1] = Math.max(last[1], m[1]);
    else merged.push([...m]);
  }
  return merged;
}

/** Split a file name for middle truncation: the head may be cut with "…", the tail (extension included) always shows. */
export function splitName(name: string, tail = 8): [string, string] {
  const chars = [...name];
  if (chars.length <= tail + 4) return [name, ""];
  return [chars.slice(0, -tail).join(""), chars.slice(-tail).join("")];
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1).replace(/\.0$/, "")} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(1).replace(/\.0$/, "")} GB`;
}

export function toolPrefixesFromText(text: string): string[] {
  return text.split(",").map((prefix) => prefix.trim()).filter(Boolean);
}

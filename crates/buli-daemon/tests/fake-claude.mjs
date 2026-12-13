#!/usr/bin/env node
// A scripted stand-in for the Claude Code CLI, speaking the same stream-json protocol.
// Used by functional and end-to-end tests (and demo mode) so they need no network or quota.
//
// Directives inside a user message steer it:
//   [[slow]]   stream the reply slowly          [[perm]]  ask permission for a Write
//   [[ask]]    ask the user a question (MCP)    [[crash]] die mid-turn
//   [[hang]]   start replying and never finish  [[title:X]] rename the session (MCP)
//   [[sys]]    reply with the appended system prompt
//   [[env:NAME]] say whether the variable NAME is set, and its length
//   [[off-phase]] ignore the phase instructions sent with this message
//   [[bash:CMD]] ask permission for a Bash command (unless a rule or the mode allows it)
//   [[argv]]   say the arguments this process was started with
//   [[background]] start a background command that ends by itself, and a turn follows it
//   [[settings]] reply with the --settings JSON it was started with
// Phase instructions from Buli ("[Buli · phase: …]") make it produce that phase's artifacts.
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";
import crypto from "node:crypto";

const argv = process.argv.slice(2);
if (argv[0] === "--version") { console.log("9.9.9 (Fake Claude)"); process.exit(0); }
if (argv[0] === "auth" && argv[1] === "status") {
  console.log(JSON.stringify({ loggedIn: process.env.FAKE_CLAUDE_LOGGED_OUT ? false : true, authMethod: "claude.ai", subscriptionType: "max" }));
  process.exit(0);
}
const arg = (name) => { const i = argv.indexOf(name); return i >= 0 ? argv[i + 1] : undefined; };
// One-shot `-p --output-format json` (e.g. commit messages): read the prompt, answer once.
// FAKE_COMMIT_MSG overrides the reply; a prompt containing [[fail]] returns an error result.
if (arg("--output-format") === "json") {
  let input = "";
  process.stdin.on("data", (d) => (input += d));
  process.stdin.on("end", () => {
    if (process.env.FAKE_PROMPT_DUMP) fs.writeFileSync(process.env.FAKE_PROMPT_DUMP, input);
    const failed = input.includes("[[fail]]");
    const result = failed ? "Not logged in" : process.env.FAKE_COMMIT_MSG ?? "```\nfeat(git): update staged files.\n```";
    console.log(JSON.stringify({ type: "result", subtype: failed ? "error" : "success", is_error: failed, result }));
    process.exit(0);
  });
  await new Promise(() => {}); // the rest of the script is the stream-json agent
}
const resumeId = arg("--resume");
const sessionId = resumeId ?? arg("--session-id") ?? crypto.randomUUID();
const mcpCfg = JSON.parse(arg("--mcp-config") ?? "{}").mcpServers?.buli;

const projects = process.env.BULI_CLAUDE_PROJECTS_DIR ?? path.join(process.env.HOME, ".claude-fake", "projects");
const dir = path.join(projects, process.cwd().replace(/[^a-zA-Z0-9]/g, "-"));
const file = path.join(dir, `${sessionId}.jsonl`);
if (resumeId && !fs.existsSync(file)) {
  console.error(`No conversation found with session ID: ${resumeId}`);
  process.exit(1);
}
fs.mkdirSync(dir, { recursive: true });
const persist = (o) => fs.appendFileSync(file, JSON.stringify(o) + "\n");
const history = () => (fs.existsSync(file) ? fs.readFileSync(file, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);

const out = (o) => process.stdout.write(JSON.stringify({ ...o, session_id: sessionId, uuid: crypto.randomUUID() }) + "\n");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const DELAY = Number(process.env.FAKE_CLAUDE_DELAY ?? 15);
let totalCostUsd = history().findLast((h) => h.type === "cost")?.total ?? 0;

out({
  type: "system", subtype: "init", cwd: process.cwd(), model: arg("--model") ?? "fake", permissionMode: arg("--permission-mode") ?? "manual",
  claude_code_version: "9.9.9", tools: ["Read", "Write", "Bash", "mcp__buli__save_artifact"],
  slash_commands: ["clear", "compact", "context", "cost", "init", "review", "security-review", "pr-comments", "memory", "agents", "mcp", "hooks", "permissions", "help", "export", "rewind", "resume", "model"],
  terminal_slash_commands: ["export", "rewind", "resume", "agents", "mcp", "hooks", "permissions", "memory"],
  mcp_servers: mcpCfg ? [{ name: "buli", status: "connected" }] : [],
});

// ---- MCP client (streamable HTTP, JSON responses)
let mcpReady = false, rpcId = 0;
async function mcp(method, params) {
  if (!mcpCfg) throw new Error("no buli MCP server configured");
  const call = async (m, p, notify) => {
    const res = await fetch(mcpCfg.url, { method: "POST", headers: { "content-type": "application/json", ...(mcpCfg.headers ?? {}) }, body: JSON.stringify({ jsonrpc: "2.0", ...(notify ? {} : { id: ++rpcId }), method: m, params: p }) });
    return notify ? null : res.json();
  };
  if (!mcpReady) {
    await call("initialize", { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "fake-claude", version: "9.9.9" } });
    await call("notifications/initialized", {}, true);
    mcpReady = true;
  }
  return call(method, params);
}

const BACKGROUND_FINISHED = "[[background-finished]]";
const BACKGROUND_TASK = { task_id: "bg1", run_id: "run-bg1", task_type: "local_bash", description: "Sleep then print marker in background", start_time: Date.now() };

let turnAbort = null;
const pendingControl = new Map();

async function emitText(text, slow) {
  const id = `msg_${crypto.randomUUID().replace(/-/g, "").slice(0, 20)}`;
  out({ type: "stream_event", event: { type: "message_start", message: { id, role: "assistant" } } });
  out({ type: "stream_event", event: { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } } });
  const parts = text.match(/.{1,12}(\s|$)|.+/g) ?? [text];
  for (const p of parts) {
    if (turnAbort?.aborted) throw new Error("aborted");
    out({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: p } } });
    await sleep(slow ? 350 : DELAY);
  }
  out({ type: "stream_event", event: { type: "content_block_stop", index: 0 } });
  const message = { id, role: "assistant", content: [{ type: "text", text }] };
  out({ type: "assistant", message });
  persist({ type: "assistant", message });
}

async function toolCall(name, input, run) {
  const id = `msg_${crypto.randomUUID().replace(/-/g, "").slice(0, 20)}`;
  const toolId = `toolu_${crypto.randomUUID().slice(0, 12)}`;
  out({ type: "stream_event", event: { type: "message_start", message: { id, role: "assistant" } } });
  out({ type: "stream_event", event: { type: "content_block_start", index: 0, content_block: { type: "tool_use", id: toolId, name, input: {} } } });
  out({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "input_json_delta", partial_json: JSON.stringify(input) } } });
  out({ type: "stream_event", event: { type: "content_block_stop", index: 0 } });
  const message = { id, role: "assistant", content: [{ type: "tool_use", id: toolId, name, input }] };
  out({ type: "assistant", message });
  persist({ type: "assistant", message });
  let result, isError = false;
  try { result = await run(toolId); } catch (e) { result = String(e.message ?? e); isError = true; }
  const user = { role: "user", content: [{ type: "tool_result", tool_use_id: toolId, content: result, is_error: isError }] };
  out({ type: "user", message: user });
  persist({ type: "user", message: user });
  return { result, isError };
}

// ---- Permissions, like the real CLI: rules from --settings and from "always allow" answers,
// and the mode, decide whether a tool call needs to ask.
let permMode = arg("--permission-mode") ?? "manual";
const allowRules = new Set(JSON.parse(arg("--settings") ?? "{}").permissions?.allow ?? []);
async function permit(tool, input, description, toolId) {
  const rule = tool === "Bash" ? `Bash(${input.command})` : tool;
  if (permMode === "auto" || allowRules.has(rule)) return;
  if (tool !== "Bash" && permMode === "acceptEdits") return;
  const permission_suggestions = tool === "Bash"
    ? [{ type: "addRules", rules: [{ toolName: "Bash", ruleContent: input.command }], behavior: "allow", destination: "localSettings" }]
    : [{ type: "setMode", mode: "acceptEdits", destination: "session" }];
  const request_id = crypto.randomUUID();
  const answer = new Promise((resolve) => pendingControl.set(request_id, resolve));
  out({ type: "control_request", request_id, request: { subtype: "can_use_tool", tool_name: tool, display_name: tool, input, description, permission_suggestions, tool_use_id: toolId } });
  const r = await answer;
  if (r.behavior !== "allow") throw new Error(r.message ?? "denied");
  for (const u of r.updatedPermissions ?? []) {
    if (u.type === "setMode") permMode = u.mode;
    if (u.type === "addRules" && u.behavior === "allow") for (const x of u.rules) allowRules.add(x.ruleContent ? `${x.toolName}(${x.ruleContent})` : x.toolName);
  }
}

async function interact(tool, input, toolId) {
  const request_id = crypto.randomUUID();
  const answer = new Promise((resolve) => pendingControl.set(request_id, resolve));
  out({ type: "control_request", request_id, request: { subtype: "can_use_tool", tool_name: tool, display_name: tool, input, description: tool, requires_user_interaction: true, tool_use_id: toolId } });
  const r = await answer;
  if (r.behavior !== "allow") throw new Error(r.message ?? "denied");
  return r.updatedInput;
}

let modeBeforePlan = "manual";
const switchMode = (mode) => {
  permMode = mode;
  out({ type: "system", subtype: "status", status: null, permissionMode: mode === "manual" ? "default" : mode });
};

const buliTool = (name, args) => toolCall(`mcp__buli__${name}`, args, async () => {
  const r = await mcp("tools/call", { name, arguments: args });
  if (r?.result?.isError) throw new Error(r.result.content?.[0]?.text ?? "error");
  return r?.result?.content?.[0]?.text ?? "";
});

const mock = (title, body) => `<!doctype html><html><head><meta charset="utf-8"><style>body{margin:0;font:14px -apple-system,system-ui,sans-serif;color:#171717}header{height:48px;display:flex;align-items:center;padding:0 18px;border-bottom:1px solid #ececec;font-weight:600}main{padding:24px}.card{border:1px solid #ececec;border-radius:9px;padding:12px 14px;margin-bottom:8px;max-width:320px}</style></head><body><header>${title}</header><main>${body}</main></body></html>`;

async function phaseWork(text) {
  if (text.includes("[Buli · phase: Plan]")) {
    await emitText("I have what I need. Here is the intent.", false);
    await buliTool("save_artifact", { kind: "intent", content: "# Intent\n\n## Problem\n\nUsers lose track of todos created from email.\n\n## Expected outcome\n\n- A todo keeps a link to its thread.\n- Opening the link shows the thread.\n\n## Constraints\n\n- No change to sync.\n\n## Open questions\n\n- None.\n", note: "First draft" });
    await buliTool("request_gate", { phase: "plan" });
    return "The intent is saved and waiting for your approval.";
  }
  if (text.includes("[Buli · phase: Design]")) {
    await buliTool("save_artifact", { kind: "spec", content: "# Spec\n\n## Approach\n\nStore `threadId` on the todo and render a link chip.\n\n## Decisions\n\n- Reuse `linkTodoToEmail`.\n\n## Flagged concerns\n\n- Threads deleted on the server leave a dead link.\n" });
    await buliTool("save_design", { title: "Todo card with email link", group: "Screens", html: mock("Todos", '<div class="card"><b>Reply to Mele about pricing</b><div style="color:#8f8f8f;font-size:12px">✉ Re: Team plan · Today</div></div><div class="card"><b>Send invoice #2041</b></div>'), note: "Link chip under the title" });
    await buliTool("save_design", { title: "Dead link state", group: "States", html: mock("Todos", '<div class="card"><b>Reply to Mele about pricing</b><div style="color:#b91c1c;font-size:12px">✉ Thread no longer available</div></div>'), note: "When the thread was deleted" });
    await buliTool("request_gate", { phase: "design" });
    return "Spec and two mockups are ready for review.";
  }
  if (text.includes("[Buli · phase: Build]")) {
    await buliTool("save_artifact", { kind: "plan", content: "# Plan\n\n## Files\n\n- `src/link.ts` (new)\n\n## Order\n\n1. Add the link helper\n2. Tests\n\n## Proof\n\n- `pnpm test` — 3 passed\n" });
    await toolCall("Write", { file_path: path.join(process.cwd(), "src/link.ts"), content: "export const link = (id: string) => `thread://${id}`;\n" }, async () => {
      fs.mkdirSync(path.join(process.cwd(), "src"), { recursive: true });
      fs.writeFileSync(path.join(process.cwd(), "src/link.ts"), "export const link = (id: string) => `thread://${id}`;\n");
      return "File created successfully";
    });
    await toolCall("Bash", { command: "pnpm test" }, async () => "3 passed");
    await buliTool("request_gate", { phase: "build" });
    return "Implemented and tested. Ready for review.";
  }
  if (text.includes("[Buli · phase: Review]")) {
    await buliTool("report_review", {
      findings: [
        { severity: "high", title: "Link is built without escaping the thread id", file: "src/link.ts", line: 1, detail: "An id containing a slash breaks the URL.", fix: "Use encodeURIComponent." },
        { severity: "low", title: "No test for empty ids", file: "src/link.ts", line: 1, detail: "Edge case not covered." },
      ],
      regressions: [{ area: "Todo creation from email", risk: "medium", why: "The helper is now on the creation path.", coverage: "Not covered" }],
      perf: [{ title: "No measurable impact", impact: "low", detail: "Pure string helper.", metric: "+0.1 kB" }],
    });
    await buliTool("add_manual_test", { title: "Open a todo's email link", why: "Needs a real mailbox.", platform: "macOS", setup: ["A todo created from an email"], steps: ["Open the todo", "Click the email chip"], expect: ["The thread opens"] });
    await buliTool("add_manual_test", { title: "Link survives a reply", why: "Thread ids change on reply in some providers.", platform: "macOS", setup: ["Same todo"], steps: ["Reply to the thread", "Click the chip again"], expect: ["The same thread opens"] });
    await buliTool("request_gate", { phase: "review" });
    return "Review reported with 2 findings and 2 manual tests.";
  }
  if (text.includes("[Buli · phase: Summary]")) {
    await buliTool("save_summary", { outcome: "Todos created from email now keep a working link to their thread.", context: "Users lost track of where a todo came from.", changes: [{ area: "Todos", items: ["New link helper", "Link chip on the card"] }], decisions: ["Reused the existing linking function."], verify: ["Run `pnpm test`.", "Create a todo from an email and click its chip."], followUps: ["Handle deleted threads."] });
    await buliTool("request_gate", { phase: "summary" });
    return "Summary saved.";
  }
  return null;
}

async function turn(text) {
  const started = Date.now();
  turnAbort = { aborted: false };
  if (text !== BACKGROUND_FINISHED) persist({ type: "user", message: { role: "user", content: text } });
  if (text.includes("[[background]]")) {
    out({ type: "system", subtype: "background_tasks_changed", tasks: [BACKGROUND_TASK] });
    out({ type: "system", subtype: "task_started", task_id: BACKGROUND_TASK.task_id, run_id: BACKGROUND_TASK.run_id, description: BACKGROUND_TASK.description, is_backgrounded: true, task_type: "local_bash" });
    setTimeout(() => { queue.push(BACKGROUND_FINISHED); drain(); }, Number(process.env.FAKE_CLAUDE_BACKGROUND_MS ?? 1500));
  }
  if (text === BACKGROUND_FINISHED) {
    out({ type: "system", subtype: "task_updated", task_id: BACKGROUND_TASK.task_id, run_id: BACKGROUND_TASK.run_id, patch: { status: "completed", end_time: Date.now() } });
    out({ type: "system", subtype: "task_notification", task_id: BACKGROUND_TASK.task_id, run_id: BACKGROUND_TASK.run_id, status: "completed", summary: `Background command "${BACKGROUND_TASK.description}" completed (exit code 0)` });
    out({ type: "system", subtype: "background_tasks_changed", tasks: [] });
  }
  let reply = "", isError = false, subtype = "success";
  try {
    if (text.includes("[[crash]]")) {
      await emitText("About to fail", false);
      console.error("fake-claude: simulated crash");
      process.exit(1);
    }
    if (text.includes("[[hang]]")) {
      const id = `msg_${crypto.randomUUID().replace(/-/g, "").slice(0, 20)}`;
      out({ type: "stream_event", event: { type: "message_start", message: { id, role: "assistant" } } });
      out({ type: "stream_event", event: { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } } });
      out({ type: "stream_event", event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Working on it, this will take a while" } } });
      persist({ type: "assistant", message: { id, role: "assistant", content: [{ type: "text", text: "Working on it, this will take a while — and here is the rest that only the transcript has." }] } });
      while (!turnAbort.aborted) await sleep(50);
      throw new Error("aborted");
    }
    if (text.includes("[[fail]]")) throw new Error("simulated failure");
    const title = /\[\[title:([^\]]+)\]\]/.exec(text)?.[1];
    if (title) await buliTool("set_title", { title });
    const phased = text.includes("[[off-phase]]") || text.includes("[[ask]]") ? null : await phaseWork(text);
    if (phased) reply = phased;
    else if (text.includes("[[ask]]")) {
      await buliTool("ask_user", { question: "Should the banner be shown, or stay silent?", options: ["Keep it silent", "Show the banner"] });
      reply = "I asked you a question.";
    } else if (text.includes("[[perm]]")) {
      const file = path.join(process.cwd(), "perm.txt");
      const { result, isError: denied } = await toolCall("Write", { file_path: file, content: "hello" }, async (toolId) => {
        await permit("Write", { file_path: file, content: "hello" }, "perm.txt", toolId);
        fs.writeFileSync(file, "hello");
        return "File created successfully";
      });
      reply = denied ? `The write was declined: ${result}` : "Wrote perm.txt.";
    } else if (/\[\[bash:([^\]]+)\]\]/.test(text)) {
      const command = /\[\[bash:([^\]]+)\]\]/.exec(text)[1];
      const { result, isError: denied } = await toolCall("Bash", { command }, async (toolId) => {
        await permit("Bash", { command }, command, toolId);
        return "ok";
      });
      reply = denied ? `The command was declined: ${result}` : `Ran ${command}.`;
    } else if (/\[\[env:(\w+)\]\]/.test(text)) {
      // Whether a variable reached this process, and how long it is: never its value.
      const name = /\[\[env:(\w+)\]\]/.exec(text)[1];
      reply = process.env[name] === undefined ? `${name} is not set` : `${name} is set (${process.env[name].length} characters)`;
    } else if (text.includes("[[silent]]")) {
      reply = "";
    } else if (text.includes("[[settings]]")) {
      reply = `Settings: ${arg("--settings") ?? "(none)"}`;
    } else if (text.includes("[[sys]]")) {
      reply = `System prompt: ${arg("--append-system-prompt") ?? "(none)"}`;
    } else if (text.includes("[[askq]]")) {
      const questions = [
        { question: "Which colour?", header: "Colour", multiSelect: false, options: [{ label: "Blue", description: "Cool" }, { label: "Red", description: "Warm" }] },
        { question: "Which days?", header: "Days", multiSelect: true, options: [{ label: "Mon", description: "First" }, { label: "Wed", description: "Middle" }, { label: "Fri", description: "Last" }] },
      ];
      const { result } = await toolCall("AskUserQuestion", { questions }, async (toolId) => {
        const { answers } = await interact("AskUserQuestion", { questions }, toolId);
        return `Your questions have been answered: ${Object.entries(answers).map(([question, answer]) => `"${question}"="${answer}"`).join(", ")}.`;
      });
      reply = result;
    } else if (text.includes("[[enterplan]]")) {
      await toolCall("EnterPlanMode", {}, async () => {
        modeBeforePlan = permMode;
        switchMode("plan");
        return "Entered plan mode.";
      });
      reply = "Planning.";
    } else if (text.includes("[[exitplan]]")) {
      const input = { plan: "# Plan\n\n1. Add the link helper\n2. Test it", planFilePath: path.join(process.cwd(), "plan.md") };
      const { result, isError: revise } = await toolCall("ExitPlanMode", input, async (toolId) => {
        await interact("ExitPlanMode", input, toolId);
        switchMode(modeBeforePlan);
        return "User has approved your plan.";
      });
      reply = revise ? `Plan to revise: ${result}` : "Plan approved.";
    } else if (/\brecall\b/i.test(text)) {
      const prev = history().filter((h) => h.type === "user" && typeof h.message.content === "string").map((h) => h.message.content);
      reply = `I remember ${prev.length - 1} earlier message(s). The first was: ${prev[0]}`;
    } else if (/\[\[start:([^|\]]+)\|([^\]]+)\]\]/.test(text)) {
      const [, title, prompt] = /\[\[start:([^|\]]+)\|([^\]]+)\]\]/.exec(text);
      const { result } = await buliTool("start_session", { title, prompt });
      reply = `Started ${result}`;
    } else if (text.includes("[[argv]]")) {
      reply = `Arguments: ${JSON.stringify(argv)}`;
    } else if (text === BACKGROUND_FINISHED) {
      reply = "Background command finished.";
    } else {
      reply = `Echo: ${text.replace(/\[\[[^\]]+\]\]/g, "").replace(/^\[Buli[^\n]*\n+/g, "").trim()}`;
    }
    await emitText(reply, text.includes("[[slow]]"));
  } catch (e) {
    if (String(e.message) !== "aborted") console.error(String(e));
    isError = true;
    subtype = "error_during_execution";
    reply = "";
  }
  out({ type: "rate_limit_event", rate_limit_info: { status: "allowed", unifiedWindows: { five_hour: { utilization: 0.42, resetsAt: Math.floor(Date.now() / 1000) + 8000, status: "allowed" }, seven_day: { utilization: 0.63, resetsAt: Math.floor(Date.now() / 1000) + 300000, status: "allowed" } } } });
  totalCostUsd += 0.0123;
  persist({ type: "cost", total: totalCostUsd });
  out({ type: "result", subtype, is_error: isError, result: reply, duration_ms: Date.now() - started, num_turns: 1, total_cost_usd: totalCostUsd, usage: { input_tokens: 1200, output_tokens: 340, cache_read_input_tokens: 0, cache_creation_input_tokens: 0 }, modelUsage: { [arg("--model") ?? "fake"]: {} } });
  turnAbort = null;
}

const queue = [];
let busy = false;
async function drain() {
  if (busy) return;
  busy = true;
  while (queue.length) await turn(queue.shift());
  busy = false;
}

const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  let m; try { m = JSON.parse(line); } catch { return; }
  if (m.type === "user") {
    const text = typeof m.message.content === "string" ? m.message.content : m.message.content.map((b) => b.text ?? "").join("");
    out({ type: "user", message: m.message, isReplay: true });
    queue.push(text);
    drain();
  } else if (m.type === "control_response") {
    const r = m.response;
    pendingControl.get(r.request_id)?.(r.response);
    pendingControl.delete(r.request_id);
  } else if (m.type === "control_request" && m.request?.subtype === "set_permission_mode") {
    permMode = m.request.mode;
    out({ type: "control_response", response: { subtype: "success", request_id: m.request_id, response: { mode: permMode } } });
  } else if (m.type === "control_request" && m.request?.subtype === "interrupt") {
    if (turnAbort) turnAbort.aborted = true;
    for (const [, resolve] of pendingControl) resolve({ behavior: "deny", message: "interrupted" });
    pendingControl.clear();
    out({ type: "control_response", response: { subtype: "success", request_id: m.request_id } });
  }
});
rl.on("close", () => { const wait = () => (busy ? setTimeout(wait, 20) : process.exit(0)); wait(); });

// Starts a throwaway Buli daemon for the end-to-end suite: fresh data dir, a fixture git
// repository, the scripted Claude stand-in (no network, no quota) and scripted simulators.
// A tiny control server lets a test restart the daemon to prove nothing is lost.
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { startFakeSentry } from "./fake-sentry.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const PORT = 14399;
const CONTROL = 14398;
const SENTRY = 14397;
const work = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "buli-e2e-"));
const repo = path.join(work, "repo");
const git = (...a) => execFileSync("git", a, { cwd: repo, stdio: "ignore", env: { ...process.env, GIT_AUTHOR_NAME: "e2e", GIT_AUTHOR_EMAIL: "e2e@example.test", GIT_COMMITTER_NAME: "e2e", GIT_COMMITTER_EMAIL: "e2e@example.test" } });

fs.mkdirSync(path.join(repo, "src"), { recursive: true });
fs.writeFileSync(path.join(repo, "README.md"), "# Fixture\n\nA tiny repository for the Buli end-to-end tests.\n");
fs.writeFileSync(path.join(repo, "src/todo.ts"), "export interface Todo {\n  id: string;\n  title: string;\n}\n\nexport const make = (title: string): Todo => ({ id: crypto.randomUUID(), title });\n");
fs.writeFileSync(path.join(repo, "src/mail.ts"), "export const subject = (s: string) => s.trim();\n");
// A tiny web app on an unusual port, so a dev server of the machine running the suite is not in the way.
fs.writeFileSync(path.join(repo, "dev.js"), "const port = Number(process.env.PORT ?? 4391);\nrequire('http').createServer((q, r) => { r.setHeader('content-type', 'text/html'); r.end('<h1>Fixture app</h1>'); }).on('error', () => {}).listen(port);\nconsole.log('dev server ready on port ' + port);\nsetInterval(() => console.log('tick'), 500);\n");
fs.writeFileSync(path.join(repo, "e2e.js"), "console.log('  ✓ todo.spec.ts › creates a todo (120ms)');\nconsole.log('  ✓ todo.spec.ts › links a todo to its email (85ms)');\nconsole.log('  ✓ mail.spec.ts › trims the subject (12ms)');\n");
fs.writeFileSync(path.join(repo, "buli.yaml"), "run:\n  - label: Dev server\n    command: node dev.js\n    resource: port:4391\ne2e:\n  command: node e2e.js\n");
fs.writeFileSync(path.join(repo, ".gitignore"), "node_modules\n");
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: repo });
git("add", "-A");
git("commit", "-qm", "Initial commit");
git("branch", "release/1.0");

const bin = process.env.BULI_DAEMON_BIN ?? path.join(root, "target/debug/buli-daemon");
if (!fs.existsSync(bin)) {
  console.error(`buli-daemon is not built at ${bin}. Run: cargo build -p buli-daemon`);
  process.exit(1);
}
const env = {
  ...process.env,
  PATH: `${path.join(root, "e2e/bin")}:${process.env.PATH}`,
  BULI_DAEMON_PORT: String(PORT),
  BULI_DAEMON_TOKEN: "e2e",
  BULI_DAEMON_DATA_DIR: path.join(work, "data"),
  BULI_CLAUDE_BIN: path.join(root, "crates/buli-daemon/tests/fake-claude.mjs"),
  BULI_CLAUDE_PROJECTS_DIR: path.join(work, "claude-projects"),
  BULI_NO_OPEN: "1",
  // The Sentry integration talks to a local stand-in, never to sentry.dev.
  BULI_SENTRY_MCP_URL: `http://127.0.0.1:${SENTRY}`,
  // Scripted stand-ins for the iOS simulator: no Xcode, no booted device.
  BULI_SIM_BIN: path.join(root, "crates/buli-daemon/tests/fake-sim.mjs"),
  BULI_SIMCTL_BIN: path.join(root, "crates/buli-daemon/tests/fake-simctl.mjs"),
  BULI_FAKE_SIMCTL_STATE: path.join(work, "simctl.json"),
  BULI_FAKE_SIM_LOG: path.join(work, "sim-bridge.log"),
  GIT_AUTHOR_NAME: "e2e", GIT_AUTHOR_EMAIL: "e2e@example.test", GIT_COMMITTER_NAME: "e2e", GIT_COMMITTER_EMAIL: "e2e@example.test",
};

// The specs exercise the permission prompts, so test sessions ask (the product default is auto).
const askByDefault = () =>
  fetch(`http://127.0.0.1:${PORT}/rpc`, { method: "POST", headers: { "content-type": "application/json", authorization: "Bearer e2e" }, body: JSON.stringify({ method: "settings.set", params: { key: "permissionMode", value: "ask" } }) });

startFakeSentry(SENTRY);

let child;
let stopping = false;
const start = () => {
  child = spawn(bin, [], { env, stdio: ["ignore", "inherit", "inherit"] });
  child.on("exit", (code) => {
    if (!stopping && !restarting) process.exit(code ?? 1);
  });
};
let restarting = false;
const waitHealth = async () => {
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(`http://127.0.0.1:${PORT}/health`)).ok) return;
    } catch {}
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error("daemon did not come back");
};
start();
// The control port opens only once the daemon is up and set to ask: Playwright waits for it.
await waitHealth();
await askByDefault();

http
  .createServer(async (req, res) => {
    res.setHeader("access-control-allow-origin", "*");
    if (req.url === "/info") return res.end(JSON.stringify({ repo, work }));
    if (req.url === "/restart") {
      // A hard kill: the daemon gets no chance to clean up, like a crash or a reboot.
      restarting = true;
      const done = new Promise((r) => child.once("exit", r));
      child.kill("SIGKILL");
      await done;
      start();
      await waitHealth();
      restarting = false;
      return res.end("{}");
    }
    res.statusCode = 404;
    res.end();
  })
  .listen(CONTROL, "127.0.0.1");

const stop = () => {
  stopping = true;
  child?.kill("SIGTERM");
  setTimeout(() => {
    fs.rmSync(work, { recursive: true, force: true });
    process.exit(0);
  }, 300);
};
process.on("SIGTERM", stop);
process.on("SIGINT", stop);

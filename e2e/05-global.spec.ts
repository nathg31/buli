import { expect, test, type Page } from "@playwright/test";
import { openAt, rpc, seedProject, seedSession, settle, snapshot, toast } from "./helpers";

test.describe.configure({ mode: "serial" });

let lab: { projectId: string; dev: any; notes: any; devSection: string; notesSection: string };
const ids: Record<string, string> = {};

/** A second project with one session in every state that can wait on the user. */
test.beforeAll(async () => {
  const seeded = await seedProject("Lab", [
    { name: "Engine", kind: "dev", icon: "server" },
    { name: "Notes", kind: "general", icon: "book" },
  ]);
  const dev = seeded.families.find((f: any) => f.kind === "dev");
  const notes = seeded.families.find((f: any) => f.kind === "general");
  lab = { projectId: seeded.projectId, dev, notes, devSection: seeded.sections.find((s: any) => s.familyId === dev.id).id, notesSection: seeded.sections.find((s: any) => s.familyId === notes.id).id };

  ids.read = await seedSession(lab.notesSection, "Zebra migration", "How do we plan the zebra migration?");
  await settle(ids.read);
  ids.perm = await seedSession(lab.notesSection, "Perm item", "[[perm]] write it");
  ids.ask = await seedSession(lab.notesSection, "Ask item", "[[ask]] banner?");
  ids.crash = await seedSession(lab.notesSection, "Crash item", "[[crash]]");

  ids.gate = await seedSession(lab.devSection, "Gate item", "Describe the cache problem", { branch: "lab/gate-item" });
  await settle(ids.gate);
  ids.gate2 = await seedSession(lab.devSection, "Gate two", "Describe the queue problem", { branch: "lab/gate-two" });
  await settle(ids.gate2);
  ids.design = await seedSession(lab.devSection, "Design item", "Describe the sync problem", { branch: "lab/design-item" });
  await settle(ids.design);
  await rpc("gate.approve", { sessionId: ids.design });
  await new Promise((r) => setTimeout(r, 300));
  await settle(ids.design);

  ids.merge = await seedSession(lab.devSection, "Merge item", "Describe the index problem", { branch: "lab/merge-item" });
  for (let i = 0; i < 3; i++) {
    await settle(ids.merge);
    await rpc("gate.approve", { sessionId: ids.merge });
    await new Promise((r) => setTimeout(r, 300));
  }
  await settle(ids.merge);
  await settle(ids.crash);
});

const atLab = (page: Page, extra: Record<string, unknown> = {}) => openAt(page, { projectId: lab.projectId, familyByProject: { [lab.projectId]: lab.notes.id }, mode: "home", ...extra });
const inbox = (page: Page) => page.getByRole("region", { name: "Needs review" });
const row = (page: Page, title: string, kind?: string) => inbox(page).locator(kind ? `.ib-row.${kind}` : ".ib-row", { hasText: title });

test("Needs review lists everything waiting on me, across spaces, and filters by space", async ({ page }) => {
  await atLab(page);
  const nav = page.locator(".sidebar .rail-btn[aria-label=\"Needs review\"]");
  await expect(nav).toContainText(/[1-9]/);
  await nav.click();
  const box = inbox(page);
  for (const [title, label] of [
    ["Perm item", "Permission needed"],
    ["Ask item", "Claude is asking"],
    ["Gate item", "Phase to approve"],
    ["Merge item", "Review to approve"],
    ["Design item", "Design to approve"],
  ]) await expect(box.locator(".ib-row", { hasText: title }).filter({ hasText: label }).first()).toBeVisible();
  await expect(row(page, "Crash item")).toBeVisible();

  const total = await box.locator(".ib-row").count();
  await expect(box.locator(".ib-count")).toHaveText(String(total));
  await box.locator(".ib-chip", { hasText: "Engine" }).click();
  await expect(row(page, "Perm item")).toHaveCount(0);
  await expect(row(page, "Gate item").first()).toBeVisible();
  await box.locator(".ib-chip", { hasText: "All" }).click();
  await expect(box.locator(".ib-row")).toHaveCount(total);

  // Keyboard: arrows move, Enter opens the session.
  await box.locator(".ib-row").first().click();
  await page.keyboard.press("ArrowDown");
  await expect(box.locator(".ib-row").nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("ArrowUp");
  await expect(box.locator(".ib-row").first()).toHaveAttribute("aria-selected", "true");
});

test("inbox: answer a permission and a question without opening the session", async ({ page }) => {
  await atLab(page, { mode: "inbox" });
  await row(page, "Perm item").click();
  const d = inbox(page).locator(".ib-d");
  await expect(d).toContainText("Claude wants to use Write.");
  await expect(d.locator(".ib-log")).toContainText("perm.txt");
  await expect(d.getByRole("button", { name: "Allow all edits" })).toBeVisible();
  await d.getByRole("button", { name: "Allow once" }).click();
  await expect(toast(page)).toHaveText("Allowed — Claude continues");
  await expect(row(page, "Perm item", "permission")).toHaveCount(0);

  await row(page, "Ask item", "question").click();
  await expect(d).toContainText("Should the banner be shown, or stay silent?");
  await d.getByRole("textbox", { name: "Or write your own answer…" }).fill("Silent on weekends");
  await d.getByRole("button", { name: "Send answer" }).or(d.getByRole("button", { name: /^Send/ })).first().click();
  await expect(toast(page)).toHaveText("Answer sent — Claude resumed");
  await expect(row(page, "Ask item", "question")).toHaveCount(0);
  await settle(ids.ask);
  const journal = await rpc<any[]>("journal.list", { sessionId: ids.ask, after: 0 });
  expect(journal.find((j) => j.kind === "question").payload.answer).toBe("Silent on weekends");
});

test("inbox: a failed session can be retried or dismissed", async ({ page }) => {
  await atLab(page, { mode: "inbox" });
  await row(page, "Crash item").click();
  const d = inbox(page).locator(".ib-d");
  await expect(d.locator(".ib-kind")).toContainText("failed", { ignoreCase: true });
  await d.getByRole("button", { name: "Ask Claude to fix and retry" }).click();
  await expect(toast(page)).toHaveText("Claude is retrying");
  await settle(ids.crash);
  expect((await snapshot()).sessions.find((s: any) => s.id === ids.crash).status).not.toBe("error");
});

test("inbox: read a phase document, ask for changes, approve it", async ({ page }) => {
  await atLab(page, { mode: "inbox" });
  await row(page, "Gate item", "gate").click();
  const d = inbox(page).locator(".ib-d");
  await expect(d).toContainText("Users lose track of todos created from email.");
  await d.getByRole("button", { name: "Request changes" }).click();
  await d.getByRole("textbox", { name: "What should change?" }).fill("Add a rollout section");
  await d.getByRole("button", { name: "Send to Claude" }).click();
  await expect(toast(page)).toHaveText("Changes requested");
  await settle(ids.gate);
  // Nothing to approve until Claude comes back with a revision.
  await expect(row(page, "Gate item", "gate")).toHaveCount(0);
  const journal = await rpc<any[]>("journal.list", { sessionId: ids.gate, after: 0 });
  expect(journal.some((j) => j.kind === "user" && String(j.payload.text).includes("Add a rollout section"))).toBe(true);

  await row(page, "Gate two", "gate").click();
  await d.getByRole("button", { name: "Approve", exact: true }).click();
  await expect(toast(page)).toHaveText("Approved — next phase started");
  await settle(ids.gate2);
  expect((await snapshot()).sessions.find((s: any) => s.id === ids.gate2).phase).toBe("design");
});

test("inbox: look at a mockup and approve it; open the session on the right phase", async ({ page }) => {
  await atLab(page, { mode: "inbox" });
  const designs = row(page, "Design item", "design");
  await expect(designs).toHaveCount(2);
  await designs.first().click();
  const d = inbox(page).locator(".ib-d");
  await expect(d.frameLocator("iframe").locator("header")).toHaveText("Todos");
  await d.getByRole("button", { name: "Approve", exact: true }).click();
  await expect(toast(page)).toContainText("Approved “");
  await expect(designs).toHaveCount(1);

  await designs.first().click();
  await d.getByRole("button", { name: "Request changes" }).click();
  await d.getByRole("textbox", { name: "What should change?" }).fill("Use the warning colour");
  await d.getByRole("button", { name: /^Send/ }).click();
  await expect(toast(page)).toHaveText("Change request sent");
  await settle(ids.design);

  await row(page, "Design item").first().click();
  await d.getByRole("button", { name: /Open session/ }).click();
  await expect(page.locator(".crumb.cur")).toHaveText("Design item");
  await expect(page.locator('.phasebar [data-phase="design"]')).toHaveAttribute("aria-selected", "true");
});

test("inbox: finish the manual tests of a review and approve it from there", async ({ page }) => {
  await atLab(page, { mode: "inbox" });
  await row(page, "Merge item", "merge").click();
  const d = inbox(page).locator(".ib-d");
  await expect(d).toContainText("2 findings");
  const approve = d.getByRole("button", { name: "Approve review" });
  await expect(approve).toBeDisabled();
  await expect(d).toContainText("2 manual tests left");
  for (const box of await d.getByRole("checkbox").all()) await box.click();
  await expect(approve).toBeEnabled();
  await approve.click();
  await expect(toast(page)).toHaveText("Review approved — moving to Summary");
  await settle(ids.merge);
  expect((await snapshot()).sessions.find((s: any) => s.id === ids.merge).phase).toBe("summary");
});

test("inbox: a finished answer can be followed up, marked read or done — down to inbox zero", async ({ page }) => {
  await rpc("session.update", { id: ids.read, unread: true }).catch(() => {});
  await atLab(page, { mode: "inbox" });
  const d = inbox(page).locator(".ib-d");
  const reads = inbox(page).locator(".ib-row.read");
  await expect(reads.first()).toBeVisible();
  const n = await reads.count();
  await reads.first().click();
  await expect(d.locator(".ib-md")).toContainText(/\S/);
  await d.getByRole("button", { name: "Mark as read" }).click();
  await expect(toast(page)).toHaveText("Marked as read");
  await expect(reads).toHaveCount(n - 1);

  // Follow up on another answer straight from the inbox, then close it.
  await rpc("session.update", { id: ids.read, unread: true });
  await rpc("session.update", { id: ids.read, status: "review" });
  await page.reload();
  await row(page, "Zebra migration", "read").click();
  await d.getByRole("textbox", { name: "Follow up…" }).fill("And the rollback?");
  await d.getByRole("button", { name: "Send", exact: true }).click();
  await expect(toast(page)).toHaveText("Follow-up sent");
  await settle(ids.read);
  await row(page, "Zebra migration", "read").click();
  await expect(d.locator(".ib-md")).toContainText("Echo: And the rollback?");
  await d.getByRole("button", { name: "Done", exact: true }).click();
  await expect(toast(page)).toHaveText("Marked as done");
  await expect(row(page, "Zebra migration")).toHaveCount(0);

  // Closing every remaining session empties the inbox.
  for (const s of (await snapshot()).sessions) if (Object.values(ids).includes(s.id) && s.status !== "done") await rpc("session.update", { id: s.id, status: "done", unread: false });
  await expect(inbox(page)).toContainText("Inbox zero");
  await expect(page.locator(".sidebar .rail-btn[aria-label=\"Needs review\"]")).not.toContainText(/\d/);
});

test("⌘K: recent sessions, actions, and search that ranks my messages before Claude's", async ({ page }) => {
  await atLab(page);
  await page.keyboard.press("ControlOrMeta+k");
  const cp = page.getByRole("dialog", { name: "Search" });
  await expect(cp).toContainText("Recent");
  await expect(cp).toContainText("Actions");
  await expect(cp.getByRole("option", { name: /Zebra migration/ })).toBeVisible();

  await cp.getByRole("textbox", { name: "Search" }).fill("zebra");
  await expect(cp.locator(".cp-label").first()).toHaveText("Sessions");
  const labels = await cp.locator(".cp-label").allTextContents();
  expect(labels.indexOf("Your messages")).toBeGreaterThan(-1);
  expect(labels.indexOf("Your messages")).toBeLessThan(labels.indexOf("Claude's replies"));
  await expect(cp.locator(".cp-row.mine mark").first()).toHaveText(/zebra/i);

  // The scope switches between the space and the whole project.
  await cp.getByRole("textbox", { name: "Search" }).fill("cache problem");
  await expect(cp).toContainText("No match in Notes");
  await page.keyboard.press("Tab");
  await expect(cp.getByRole("button", { name: "Search scope" })).toContainText("All Lab");
  await expect(cp.locator(".cp-row.mine").first()).toContainText("cache problem");
  await cp.getByRole("button", { name: "Search scope" }).click();
  await expect(cp.getByRole("button", { name: "Search scope" })).toContainText("Notes");

  // Artifacts are searchable too.
  await cp.getByRole("button", { name: "Search scope" }).click();
  await expect(cp.getByRole("button", { name: "Search scope" })).toContainText("All Lab");
  await cp.getByRole("textbox", { name: "Search" }).fill("threadId");
  await expect(cp.locator(".cp-label", { hasText: "Artifacts" })).toBeVisible();

  // Enter on one of my messages opens its session and points at the message.
  await cp.getByRole("textbox", { name: "Search" }).fill("zebra");
  await cp.locator(".cp-row.mine").first().click();
  await expect(cp).toHaveCount(0);
  await expect(page.locator(".crumb.cur")).toHaveText("Zebra migration");
  await expect(page.locator(".m-user.flash")).toContainText("zebra migration");
});

test("⌘K actions: keyboard navigation, switch space, open settings, new session", async ({ page }) => {
  await atLab(page);
  await page.locator(".sidebar").getByRole("button", { name: /^Search/ }).click();
  const cp = page.getByRole("dialog", { name: "Search" });
  const input = cp.getByRole("textbox", { name: "Search" });
  await input.fill("switch to");
  await expect(cp.getByRole("option")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("tablist", { name: "Spaces" }).getByRole("tab", { name: "Engine" })).toHaveAttribute("aria-selected", "true");

  await page.keyboard.press("ControlOrMeta+k");
  await input.fill("open ide");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "IDE" })).toBeVisible();

  await page.keyboard.press("ControlOrMeta+k");
  await input.fill("automations");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "Automations" })).toBeVisible();

  await page.keyboard.press("ControlOrMeta+k");
  await input.fill("needs review");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "Needs review" })).toBeVisible();

  await page.keyboard.press("ControlOrMeta+k");
  await input.fill("overview");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "Overview" })).toBeVisible();

  await page.keyboard.press("ControlOrMeta+k");
  await input.fill("settings");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
  await page.keyboard.press("Escape");

  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowUp");
  await input.fill("new session");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog", { name: "New session" })).toBeVisible();
  await page.keyboard.press("Escape");

  await page.keyboard.press("ControlOrMeta+k");
  await expect(cp).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(cp).toHaveCount(0);
});

test("⌘-number switches projects; Tab steps through spaces", async ({ page }) => {
  await atLab(page);
  const projects = (await snapshot()).projects.map((p: any) => p.name);
  const labAt = projects.indexOf("Lab") + 1;
  const other = projects.find((n: string) => n !== "Lab");
  const name = page.locator(".sidebar .proj-name");
  const tabs = page.getByRole("tablist", { name: "Spaces" });
  await expect(name).toHaveText("Lab");
  // Coming back to a project lands on the screen it was left on, not its overview.
  await page.locator(".sidebar").getByRole("button", { name: "Automations" }).click();
  await expect(page.getByRole("region", { name: "Automations" })).toBeVisible();
  await page.keyboard.press(`Meta+Digit${projects.indexOf(other) + 1}`);
  await expect(name).toHaveText(other);
  await expect(page.getByRole("region", { name: "Automations" })).toHaveCount(0);
  await page.keyboard.press(`Meta+Digit${labAt}`);
  await expect(name).toHaveText("Lab");
  await expect(page.getByRole("region", { name: "Automations" })).toBeVisible();
  // ⌥-number does not switch spaces.
  await tabs.getByRole("tab", { name: "Engine" }).click();
  await page.keyboard.press("Alt+Digit2");
  await expect(tabs.getByRole("tab", { name: "Engine" })).toHaveAttribute("aria-selected", "true");
  await tabs.getByRole("tab", { name: "Notes" }).click();
  await expect(tabs.getByRole("tab", { name: "Notes" })).toHaveAttribute("aria-selected", "true");
  // Tab and ⇧Tab step through the spaces, wrapping around; ⌃Tab also works from a text field.
  await page.keyboard.press("Shift+Tab");
  await expect(tabs.getByRole("tab", { name: "Engine" })).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Tab");
  await expect(tabs.getByRole("tab", { name: "Notes" })).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Shift+Tab");
  await expect(tabs.getByRole("tab").last()).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Control+Tab");
  await expect(tabs.getByRole("tab", { name: "Engine" })).toHaveAttribute("aria-selected", "true");
  // The project menu shows the shortcuts.
  await page.getByRole("button", { name: "Switch project" }).click();
  await expect(page.getByRole("menuitem", { name: /Lab/ })).toContainText(`⌘${labAt}`);
});

test("automations: create from a template, run now, follow the run, pause, edit, delete", async ({ page }) => {
  await atLab(page);
  await page.locator(".sidebar").getByRole("button", { name: "Automations" }).click();
  const au = page.getByRole("region", { name: "Automations" });
  await expect(au).toContainText("No automations in Notes");
  await au.getByRole("button", { name: "Create one" }).click();
  const dlg = page.getByRole("dialog", { name: "New automation" });
  await expect(dlg.getByRole("button", { name: "Create automation" })).toBeDisabled();
  await dlg.locator(".au-tpl", { hasText: "Friday recap" }).click();
  await expect(dlg.getByRole("textbox", { name: "Automation name" })).toHaveValue("Friday recap");
  await expect(dlg.getByRole("tab", { name: "Weekly" })).toHaveAttribute("aria-selected", "true");
  await dlg.getByRole("tab", { name: "Hourly" }).click();
  await dlg.getByRole("spinbutton", { name: "Minute" }).fill("15");
  await dlg.getByRole("tab", { name: "Cron" }).click();
  await dlg.getByRole("textbox", { name: "Cron expression" }).fill("*/30 * * * *");
  await dlg.getByRole("tab", { name: "Daily" }).click();
  await dlg.getByRole("textbox", { name: "Time" }).fill("06:45");
  await dlg.getByRole("button", { name: "Create automation" }).click();
  await expect(dlg).toHaveCount(0);

  const item = au.locator(".au-row", { hasText: "Friday recap" });
  await expect(item).toContainText("Every day at 06:45");
  await expect(item).toContainText("Next ·");
  await expect(au.locator(".ib-d")).toContainText("Recap what moved this week");
  await expect(au.locator(".ib-d")).toContainText("No runs yet.");

  await au.getByRole("button", { name: "Run now" }).click();
  await expect(toast(page)).toHaveText("Run started");
  await expect(au.locator(".au-run")).toHaveCount(1);
  await expect(au.locator(".au-run .au-badge")).toHaveText(/Done|Needs you/, { timeout: 20_000 });
  await au.getByRole("button", { name: "Open the session of this run" }).click();
  await expect(page.locator(".m-text").last()).toContainText("Echo: Recap what moved this week");

  await page.locator(".sidebar").getByRole("button", { name: "Automations" }).click();
  const sw = au.getByRole("switch", { name: "Friday recap enabled" });
  await sw.click();
  await expect(sw).toHaveAttribute("aria-checked", "false");
  await expect(item).toContainText("Paused");
  await au.getByRole("button", { name: "Resume" }).click();
  await expect(sw).toHaveAttribute("aria-checked", "true");
  await au.getByRole("button", { name: "Pause" }).click();
  await expect(item).toContainText("Paused");

  await au.getByRole("button", { name: "Edit" }).click();
  const edit = page.getByRole("dialog", { name: "Edit automation" });
  await edit.getByRole("textbox", { name: "Automation name" }).fill("Daily recap");
  await edit.getByText("After every run").click();
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(toast(page)).toHaveText("Automation saved");
  await expect(au.locator(".au-row", { hasText: "Daily recap" })).toBeVisible();
  await expect(au.locator(".ib-d")).toContainText("After every run");

  await au.getByRole("button", { name: "New" }).click();
  await page.getByRole("dialog", { name: "New automation" }).getByRole("button", { name: "Cancel" }).click();

  await au.getByRole("button", { name: "Delete automation" }).click();
  await au.getByRole("button", { name: "Confirm delete" }).click();
  await expect(toast(page)).toHaveText("Automation deleted");
  await expect(au).toContainText("No automations in Notes");
});

test("a scheduled automation fires by itself", async ({ page }) => {
  // The shortest cron period is one minute, plus the scheduler's tick.
  test.setTimeout(120_000);
  const { id } = await rpc<{ id: string }>("automation.save", { familyId: lab.notes.id, name: "Every minute", prompt: "Say the time", schedule: { kind: "cron", cron: "* * * * *", time: "09:00", day: 1, minute: 0 }, notify: "always", model: "sonnet" });
  // Make it due now rather than waiting for the next minute.
  const a = (await snapshot()).automations.find((x: any) => x.id === id);
  expect(a.nextRunAt).toBeGreaterThan(Date.now() - 1000);
  await atLab(page, { mode: "autos" });
  const au = page.getByRole("region", { name: "Automations" });
  await expect(au.locator(".au-run")).toHaveCount(1, { timeout: 100_000 });
  await rpc("automation.delete", { id });
});

test("settings: detect, validate and pick the agent; point at a custom binary", async ({ page }) => {
  await atLab(page);
  await expect(page.locator(".sb-foot")).toContainText("Connect Claude Code");
  await page.keyboard.press("ControlOrMeta+,");
  const st = page.getByRole("dialog", { name: "Settings" });
  await expect(st.getByRole("heading", { name: "Agents" })).toBeVisible();
  const claude = st.locator('[data-agent="claude"]');
  await expect(claude).toContainText("Not checked");
  await st.getByRole("button", { name: "Detect installed CLIs" }).click();
  await expect(claude).toContainText("Installed — not validated yet");
  await expect(claude).toContainText("v9.9.9");
  await claude.getByRole("button", { name: "Validate" }).click();
  await expect(claude).toContainText("Ready");
  await expect(claude).toContainText("Max plan · checked just now");
  if (await claude.getByRole("button", { name: "Use by default" }).count()) await claude.getByRole("button", { name: "Use by default" }).click();
  await expect(claude).toContainText("Default");
  // The others are looked up on this machine: found or not, each row ends in a definite state.
  for (const id of ["codex", "gemini", "opencode"]) await expect(st.locator(`[data-agent="${id}"]`)).not.toContainText(/Not checked|Looking for/);

  await st.getByRole("textbox", { name: "Path to the Claude binary" }).fill("/nope/claude");
  await st.getByRole("button", { name: "Use this binary" }).click();
  await expect(toast(page)).toContainText("No file at /nope/claude");
  await page.keyboard.press("Escape");
  await expect(st).toHaveCount(0);
});

test("settings: usage shows the quota windows reported by Claude and what Buli consumed", async ({ page }) => {
  await atLab(page);
  // Once connected, the sidebar shows the session quota and opens Usage.
  await page.locator(".sb-foot .foot-usage").click();
  const st = page.getByRole("dialog", { name: "Settings" });
  await expect(st.getByRole("heading", { name: "Usage" })).toBeVisible();
  await expect(st.locator('[data-window="five_hour"]')).toContainText("Current session");
  await expect(st.locator('[data-window="five_hour"]')).toContainText("42%");
  await expect(st.locator('[data-window="seven_day"]')).toContainText("63%");
  await expect(st.locator('[data-window="seven_day"]')).toContainText("Resets");
  await expect(st.locator(".kpi", { hasText: "Sessions" }).locator(".v")).not.toHaveText("0");
  await expect(st.locator(".kpi", { hasText: "API-equivalent" })).toContainText("$");
  await expect(st.locator(".daily .day")).toHaveCount(30);
  await expect(st.locator(".bd-row").first()).toBeVisible();
});

test("settings: rename a project, delete one behind a typed confirmation", async ({ page }) => {
  await atLab(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const st = page.getByRole("dialog", { name: "Settings" });
  await st.getByRole("button", { name: "Projects" }).click();
  const side = st.locator('[data-project="Side notes"]');
  await expect(st.locator('[data-project="Lab"]')).toContainText("Current");
  await side.getByRole("button", { name: "Edit" }).click();
  await st.getByRole("textbox", { name: "Project name" }).fill("Scratch");
  await st.getByRole("textbox", { name: "Organisation" }).fill("github.com/scratch");
  await st.getByRole("button", { name: "Save" }).click();
  await expect(toast(page)).toHaveText("Project saved");
  const scratch = st.locator('[data-project="Scratch"]');
  await expect(scratch).toContainText("github.com/scratch");
  await scratch.getByRole("button", { name: "Edit" }).click();
  await st.getByRole("button", { name: "Cancel" }).click();

  await scratch.getByRole("button", { name: "Delete Scratch" }).click();
  const confirm = page.getByRole("alertdialog", { name: "Delete project" });
  const del = confirm.getByRole("button", { name: "Delete project" });
  await expect(del).toBeDisabled();
  await confirm.getByRole("textbox", { name: "Project name confirmation" }).fill("scratch");
  await expect(del).toBeDisabled();
  await confirm.getByRole("textbox", { name: "Project name confirmation" }).fill("Scratch");
  await del.click();
  await expect(toast(page)).toHaveText("Project deleted");
  await expect(st.locator('[data-project="Scratch"]')).toHaveCount(0);
  expect((await snapshot()).projects.map((p: any) => p.name).sort()).toEqual(["Lab", "Orbit"]);
});

test("settings: theme, notifications and the background service", async ({ page }) => {
  await atLab(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const st = page.getByRole("dialog", { name: "Settings" });
  await st.getByRole("button", { name: "General" }).click();
  await st.getByRole("button", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await st.getByRole("button", { name: "Light" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");

  const defaultModel = st.getByRole("combobox", { name: "Model for new sessions" });
  await expect(defaultModel).toHaveValue("opusplan");
  await defaultModel.selectOption("sonnet");
  await expect(defaultModel).toHaveValue("sonnet");
  expect((await snapshot()).settings.defaultModel).toBe("sonnet");
  await defaultModel.selectOption("opusplan");
  await expect(defaultModel).toHaveValue("opusplan");
  expect((await snapshot()).settings.defaultModel).toBe("opusplan");

  const toolsLeftOut = st.getByRole("textbox", { name: "Tools left out of child sessions" });
  await expect(toolsLeftOut).toHaveValue("");
  await toolsLeftOut.fill("mcp__betterstack, mcp__playwright");
  await toolsLeftOut.press("Enter");
  await expect.poll(async () => (await snapshot()).settings.childDisallowedTools).toEqual(["mcp__betterstack", "mcp__playwright"]);
  await toolsLeftOut.fill("");
  await toolsLeftOut.press("Enter");
  await expect.poll(async () => (await snapshot()).settings.childDisallowedTools).toEqual([]);

  const notif = st.getByRole("checkbox", { name: /Notify me when Claude finishes/ });
  await expect(notif).toBeChecked();
  await notif.click();
  await expect(notif).not.toBeChecked();
  expect((await snapshot()).settings.notifications).toBe(false);
  await notif.click();
  await expect(notif).toBeChecked();

  await expect(st).toContainText("Data is stored in");
  // Stopping the service asks first; clicking elsewhere cancels.
  await st.getByRole("button", { name: "Stop the background service" }).click();
  await expect(st.getByRole("button", { name: "Confirm: stop agents and terminals" })).toBeVisible();
  await st.getByRole("heading", { name: "General" }).click();
  await expect(st.getByRole("button", { name: "Stop the background service" })).toBeVisible();
  await st.getByRole("button", { name: "Close settings" }).click();
  await expect(st).toHaveCount(0);
});

test("Swiping sideways on the sidebar slides to the neighbouring project, or springs back", async ({ page }) => {
  const other = await seedProject("Swipe", [{ name: "Harbour", kind: "general", icon: "book" }]);
  await atLab(page);
  const name = page.locator(".sidebar .proj-name");
  const title = (side: string) => page.locator(`.sb-pane.${side} .fam-title`);
  await expect(name).toHaveText("Lab");
  await page.locator(".sb-pane.cur .sb-scroll").hover();
  const swipe = async (...deltas: number[]) => {
    for (const d of deltas) await page.mouse.wheel(d, 0);
  };

  // A short swipe shows the next project, then lets go of it.
  await swipe(10, 20, 20);
  await expect(title("next")).toContainText("Harbour");
  await page.screenshot({ path: test.info().outputPath("swipe.png") });
  await expect(page.locator(".sb-pane")).toHaveCount(1);
  await expect(name).toHaveText("Lab");

  // A longer one turns the page, once, whatever momentum is left.
  await page.waitForTimeout(200);
  await swipe(40, 80, 80, 80, 60, 50, 40, 30, 20, 10, 5);
  await expect(name).toHaveText("Swipe");
  await expect(title("cur")).toContainText("Harbour");
  await expect(page.locator(".sb-pane")).toHaveCount(1);

  // Nothing after the last project; back the other way.
  await page.waitForTimeout(200);
  await swipe(80, 80, 80, 80);
  await page.waitForTimeout(500);
  await expect(name).toHaveText("Swipe");
  await swipe(-80, -80, -80, -80);
  await expect(name).toHaveText("Lab");
  await expect(title("cur")).toContainText("Notes");
  await rpc("project.delete", { id: other.projectId });
});

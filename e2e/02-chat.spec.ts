import { expect, test, type Locator, type Page } from "@playwright/test";
import { composer, idle, newSession, restartDaemon, rpc, send, snapshot, toast } from "./helpers";

/** Open the composer's "Model and effort" picker, then its Effort submenu, and pick a level. */
async function pickEffort(page: Page, level: string, scope: Page | Locator = page) {
  await scope.getByRole("button", { name: "Model and effort" }).click();
  await page.getByRole("menu", { name: "Model" }).getByRole("button", { name: /^Effort/ }).click();
  await page.getByRole("menu", { name: "Effort" }).getByRole("menuitemradio", { name: new RegExp(`^${level}`) }).click();
}

test.describe.configure({ mode: "serial" });

const strategy = async (page: Page) => {
  await page.goto("/");
  await page.getByRole("tablist", { name: "Spaces" }).getByRole("tab", { name: "Strategy" }).click();
};
/** Answered permission requests, which fold into the row of the work they allowed. */
const asked = (page: Page) => page.locator(".tools-block").evaluateAll((els) => els.reduce((n, e) => n + Number((e as HTMLElement).dataset.asked ?? 0), 0));
const cards = (page: Page) => page.getByRole("group", { name: "Permission request" });
/** The verdict recorded in the latest row of work. */
const verdict = async (page: Page) => {
  const head = page.locator(".tools-head").last();
  if ((await head.getAttribute("aria-expanded")) !== "true") await head.click();
  return page.locator(".tools-block").last().locator(".tool-note.asked").last();
};
const open = async (page: Page, title: string) => {
  await strategy(page);
  await page.locator(`.sidebar [data-session="${title}"]`).click();
  await expect(page.locator(".crumb.cur")).toHaveText(title);
};
const session = async (title: string) => (await snapshot()).sessions.find((s: any) => s.title === title);

test("create a session from the sidebar, chat, and find everything again after a reload", async ({ page }) => {
  await strategy(page);
  await page.locator(".sidebar").getByRole("button", { name: /^New session/ }).click();
  const dlg = page.getByRole("dialog", { name: "New session" });
  // The title is optional: Claude names the session after the first message.
  await expect(dlg.getByRole("button", { name: /^Create session/ })).toBeEnabled();
  await expect(dlg).toContainText("Optional — Claude names the session after your first message.");
  // General spaces have no worktree choice.
  await expect(dlg.getByText("Where should the agent work?")).toHaveCount(0);
  await dlg.getByRole("textbox", { name: "Session title" }).fill("Pricing ideas");
  await dlg.getByRole("textbox", { name: "Session title" }).press("Enter");

  await expect(page.locator(".crumb.cur")).toHaveText("Pricing ideas");
  // A General session is a plain chat: no phase bar, no approval gate.
  await expect(page.getByRole("tablist", { name: "Phases" })).toHaveCount(0);
  await expect(page.locator(".gate")).toHaveCount(0);
  await expect(page.locator(".general-empty")).toContainText("Pricing ideas");

  await send(page, "What should the team plan cost?");
  await expect(page.locator(".m-user")).toHaveText("What should the team plan cost?");
  await expect(page.locator(".m-text")).toHaveText("Echo: What should the team plan cost?");
  await idle(page);
  await expect(page.locator(".files-row")).toContainText("Done");

  // Unsent text is kept too.
  await composer(page).fill("half-written thought");
  await page.waitForTimeout(700);
  await page.reload();
  await expect(page.locator(".crumb.cur")).toHaveText("Pricing ideas");
  await expect(page.locator(".m-user")).toHaveText("What should the team plan cost?");
  await expect(page.locator(".m-text")).toHaveText("Echo: What should the team plan cost?");
  await expect(composer(page)).toHaveValue("half-written thought");
  await composer(page).fill("");
  await expect(page.locator('.sidebar [data-session="Pricing ideas"]')).toBeVisible();
});

test("slash commands, model, effort and plan mode", async ({ page }) => {
  await open(page, "Pricing ideas");
  // The list comes from the CLI; terminal-only commands are left out.
  await composer(page).fill("/");
  const list = page.getByRole("listbox", { name: "Commands" });
  await expect(list.getByRole("option", { name: /\/clear/ })).toBeVisible();
  await expect(list.getByRole("option", { name: /\/compact/ })).toBeVisible();
  await expect(list.getByRole("option", { name: /\/rewind/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(list).toHaveCount(0);

  await composer(page).fill("/mod");
  await expect(list.getByRole("option").first()).toContainText("/model");
  await page.keyboard.press("Enter");
  await expect(composer(page)).toHaveValue("/model ");
  await composer(page).pressSequentially("son");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Model" })).toContainText("Sonnet");

  await send(page, "/model opus");
  await expect(page.getByRole("button", { name: "Model" })).toContainText("Opus 5.5");
  await send(page, "/model opusplan");
  await expect(page.getByRole("button", { name: "Model" })).toContainText("Opus Plan");
  await page.getByRole("button", { name: "Model" }).click();
  await page.getByRole("menuitemradio", { name: /Sonnet/ }).click();
  await page.getByRole("button", { name: "Model" }).click();
  await page.getByRole("menuitemradio", { name: /Opus Plan/ }).click();
  await expect(page.getByRole("button", { name: "Model" })).toContainText("Opus Plan");

  await page.getByRole("button", { name: "Model" }).click();
  await page.getByRole("menuitemradio", { name: /Haiku/ }).click();
  await expect(page.getByRole("button", { name: "Model" })).toContainText("Haiku");
  // Effort lives in a submenu of the "Model and effort" picker.
  await pickEffort(page, "Max");
  await expect(page.getByRole("button", { name: "Model and effort" })).toContainText("Max");

  // Plan is a permission mode: /plan switches to it and back to the previous mode.
  const perms = page.getByRole("button", { name: "Permissions" });
  await expect(perms).not.toContainText("Plan");
  await send(page, "/plan");
  await expect(perms).toContainText("Plan");
  await send(page, "/plan");
  await expect(perms).not.toContainText("Plan");

  const s = await session("Pricing ideas");
  expect([s.model, s.effort, s.permissionMode]).toEqual(["haiku", "max", "ask"]);

  // The toolbar button opens the same palette; a command without arguments runs at once.
  await page.getByRole("button", { name: "Commands" }).click();
  await expect(list).toBeVisible();
  await list.getByRole("option", { name: /\/clear/ }).click();
  await expect(toast(page)).toHaveText("Context cleared");
  // History stays on screen after /clear.
  await expect(page.locator(".m-user").first()).toHaveText("What should the team plan cost?");

  // A command Buli does not handle goes to Claude as-is.
  await send(page, "/cost");
  await expect(page.locator(".m-user").last()).toHaveText("/cost");
  await idle(page);
});

test("a permission request waits for me: allow, then deny", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Permissions");
  await send(page, "[[perm]] write the file");
  const card = page.getByRole("group", { name: "Permission request" });
  await expect(card).toContainText("Claude wants to use Write");
  await expect(card).toContainText("perm.txt");
  await expect(page.locator(".working")).toHaveText("Waiting for your permission");
  // The row of work stays live while it waits: present tense, running clock.
  await expect(page.locator(".tools-block.running .tools-label")).toHaveText("Writing perm.txt");
  // The session shows up as waiting on me.
  await expect(page.locator(".sidebar .rail-btn[aria-label=\"Needs review\"]")).toContainText("1");
  await card.getByRole("button", { name: "Allow once" }).click();
  // Once answered, the card is gone: the answer lives in the row of work it allowed.
  await expect(card).toHaveCount(0);
  await expect(page.locator(".m-text").last()).toHaveText("Wrote perm.txt.");
  await expect(await verdict(page)).toHaveText("Allowed once · Write");
  await idle(page);

  await send(page, "[[perm]] again");
  const second = page.getByRole("group", { name: "Permission request" }).last();
  await second.getByRole("button", { name: "Deny" }).click();
  await expect(cards(page)).toHaveCount(0);
  await expect(page.locator(".m-text").last()).toContainText("The write was declined");
  await expect(await verdict(page)).toHaveText("Denied · Write");
  await idle(page);
});

test("always allow: the rule is kept for the project, and can be removed in Settings", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Always allow");
  await send(page, "[[bash:pnpm lint]]");
  const card = page.getByRole("group", { name: "Permission request" });
  await expect(card).toContainText("Claude wants to use Bash");
  await expect(card.locator(".ask-hint")).toContainText("Bash(pnpm lint)");
  await card.getByRole("button", { name: "Always allow" }).click();
  await expect(page.locator(".m-text").last()).toHaveText("Ran pnpm lint.");
  await expect(await verdict(page)).toHaveText("Always allowed · Bash");
  await idle(page);

  // Not asked a second time, here or in another session of the project.
  await send(page, "again [[bash:pnpm lint]]");
  await expect(page.locator(".m-text")).toHaveCount(2);
  await idle(page);
  await expect(cards(page)).toHaveCount(0);
  expect(await asked(page)).toBe(1);
  await newSession(page, "Always allow, elsewhere");
  await send(page, "[[bash:pnpm lint]]");
  await expect(page.locator(".m-text").last()).toHaveText("Ran pnpm lint.");
  await idle(page);
  await expect(page.getByRole("group", { name: "Permission request" })).toHaveCount(0);

  // Settings lists the rule; removing it brings the question back.
  await page.keyboard.press("ControlOrMeta+,");
  const st = page.getByRole("dialog", { name: "Settings" });
  await st.getByRole("button", { name: "Projects" }).click();
  const rules = st.getByRole("region", { name: /Always allowed in/ });
  await expect(rules).toContainText("Bash(pnpm lint)");
  await rules.getByRole("button", { name: "Remove" }).click();
  await expect(toast(page)).toHaveText("Rule removed — Claude will ask again");
  await expect(rules).toHaveCount(0);
  await page.keyboard.press("Escape");
  await send(page, "once more [[bash:pnpm lint]]");
  await expect(page.getByRole("group", { name: "Permission request" })).toHaveCount(1);
  await page.getByRole("group", { name: "Permission request" }).getByRole("button", { name: "Deny" }).click();
  await idle(page);
});

test("a push needs my click: labelled in the card and in Needs review, nothing to remember", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Push gate");
  await send(page, "[[bash:git push origin main]]");
  const card = page.getByRole("group", { name: "Permission request" });
  await expect(card).toContainText("Push to approve");
  await expect(card.getByRole("button", { name: "Allow once" })).toBeVisible();
  await expect(card.getByRole("button", { name: "Always allow" })).toHaveCount(0);
  await expect(card.getByRole("button", { name: "Don’t ask again" })).toHaveCount(0);
  await page.locator(".sidebar .rail-btn[aria-label=\"Needs review\"]").click();
  const pushRow = page.getByRole("region", { name: "Needs review" }).locator(".ib-row", { hasText: "Push gate" });
  await expect(pushRow).toContainText("Push to approve");
  await expect(pushRow).not.toContainText("Permission needed");
  await open(page, "Push gate");
  await card.getByRole("button", { name: "Deny" }).click();
  await expect(page.locator(".m-text").last()).toContainText("The command was declined");
  await idle(page);
});

test("allow all edits, and the permission mode menu", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Edits mode");
  const mode = page.locator(".cbtn[aria-label='Permissions']");
  await expect(mode).toHaveText("Manual");
  await send(page, "[[perm]] write");
  const card = page.getByRole("group", { name: "Permission request" });
  await card.getByRole("button", { name: "Allow all edits" }).click();
  await idle(page);
  await expect(await verdict(page)).toHaveText("Allowed, edits accepted · Write");
  await expect(mode).toHaveText("Accept edits");
  await send(page, "[[perm]] again");
  await expect(page.locator(".m-text")).toHaveCount(2);
  await idle(page);
  await expect(cards(page)).toHaveCount(0);
  expect(await asked(page)).toBe(1);

  // Back to Manual (asks every time) from the menu; Plan remembers the mode it came from.
  await mode.click();
  await expect(page.getByRole("menuitemradio", { name: /Accept edits/ })).toHaveAttribute("aria-checked", "true");
  await page.getByRole("menuitemradio", { name: /^Manual/ }).click();
  await expect(mode).toHaveText("Manual");
  await send(page, "[[perm]] third");
  await expect(cards(page)).toHaveCount(1);
  // "Don't ask again" on the card puts the session on Auto there and then.
  await cards(page).getByRole("button", { name: "Don’t ask again" }).click();
  await expect(page.locator(".m-text").last()).toHaveText("Wrote perm.txt.");
  await idle(page);
  await expect(mode).toHaveText("Auto");
  await expect(await verdict(page)).toHaveText("Allowed, no more questions · Write");
  await send(page, "[[bash:pnpm lint]] no question");
  await expect(page.locator(".m-text").last()).toHaveText("Ran pnpm lint.");
  await idle(page);
  await expect(cards(page)).toHaveCount(0);
  await mode.click();
  await page.getByRole("menuitemradio", { name: /^Manual/ }).click();
  await expect(mode).toHaveText("Manual");

  await mode.click();
  await page.getByRole("menuitemradio", { name: /^Auto/ }).click();
  await expect(mode).toHaveText("Auto");
  await send(page, "/plan");
  await expect(mode).toHaveText("Plan");
  await send(page, "/plan");
  await expect(mode).toHaveText("Auto");
  await send(page, "[[perm]] fourth");
  await expect(page.locator(".m-text").last()).toHaveText("Wrote perm.txt.");
  await idle(page);
  await expect(cards(page)).toHaveCount(0);
  expect(await asked(page)).toBe(2);
});

test("Claude asks a question: answer with an option, or in my own words", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Questions");
  await send(page, "[[ask]] banner?");
  const q = page.getByRole("group", { name: "Question from Claude" });
  await expect(q).toContainText("Should the banner be shown, or stay silent?");
  await q.getByRole("button", { name: "Keep it silent" }).click();
  await expect(q).toContainText("Your answer");
  await expect(q).toContainText("Keep it silent");
  await idle(page);

  await send(page, "[[ask]] once more");
  const q2 = page.getByRole("group", { name: "Question from Claude" }).last();
  await q2.getByRole("textbox", { name: "Your answer" }).fill("Show it only on Mondays");
  await q2.getByRole("button", { name: "Send" }).click();
  await expect(q2).toContainText("Show it only on Mondays");
  await idle(page);
});

test("while Claude works, Enter interrupts for the new message and Cmd+Enter queues it", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Busy composer");
  await send(page, "[[hang]] think for a long time");
  await expect(page.locator(".m-text").last()).toContainText("Working on it");
  await send(page, "do this instead");
  await expect(page.locator(".m-text").last()).toContainText("Echo: do this instead");
  await idle(page);

  await send(page, "[[slow]] alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau");
  await expect(page.locator(".working")).toContainText("Writing");
  await composer(page).fill("and then this");
  await composer(page).press("ControlOrMeta+Enter");
  await expect(composer(page)).toHaveValue("");
  // It waits on top of the message box, out of the conversation.
  const queue = page.getByRole("list", { name: "Queued messages" });
  await expect(queue).toContainText("and then this");
  await expect(page.locator(".m-user").filter({ hasText: "and then this" })).toHaveCount(0);
  await expect(page.locator(".m-text").last()).toContainText("Echo: and then this", { timeout: 20_000 });
  await expect(queue).toHaveCount(0);
  // The turn that was running finished on its own before the queued message was handled; the
  // message joined the conversation after its reply.
  await expect(page.locator(".m-text").filter({ hasText: "sigma tau" })).toHaveCount(1);
  await expect(page.locator(".m-user").last()).toHaveText("and then this");
  await idle(page);

  // A queued message can be taken back to edit, dropped, or sent right away.
  await send(page, "[[hang]] think for a long time");
  await expect(page.locator(".m-text").last()).toContainText("Working on it");
  await expect(page.locator(".working")).toContainText("Writing");
  for (const t of ["first thought", "second thought", "go now"]) {
    await composer(page).fill(t);
    await composer(page).press("ControlOrMeta+Enter");
  }
  await expect(queue.getByRole("listitem")).toHaveCount(3);
  await queue.getByRole("listitem").filter({ hasText: "first thought" }).getByRole("button", { name: "Edit" }).click();
  await expect(composer(page)).toHaveValue("first thought");
  await queue.getByRole("listitem").filter({ hasText: "second thought" }).getByRole("button", { name: "Remove" }).click();
  await expect(queue.getByRole("listitem")).toHaveCount(1);
  await queue.getByRole("button", { name: "Send now" }).click();
  await expect(page.locator(".m-text").last()).toContainText("Echo: go now", { timeout: 20_000 });
  await expect(queue).toHaveCount(0);
  await expect(page.locator(".m-user").filter({ hasText: "second thought" })).toHaveCount(0);
  await composer(page).fill("");
  await idle(page);
});

test("stop a running turn, then carry on in the same conversation", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Stop me");
  await send(page, "first message");
  await idle(page);
  await send(page, "[[hang]] think for a long time");
  await expect(page.locator(".m-text").last()).toContainText("Working on it");
  await expect(page.locator(".working")).toContainText("Writing");
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await idle(page);
  await expect(page.locator(".files-row").last()).toContainText("Stopped");

  await send(page, "recall what I said");
  await expect(page.locator(".m-text").last()).toContainText("The first was: first message");
  await idle(page);
});

test("a crash of the agent is shown, and the next message recovers", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Crash");
  await send(page, "remember this");
  await idle(page);
  await send(page, "[[crash]]");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.locator('.sidebar [data-session="Crash"] .status-icon.error, .sidebar [data-session="Crash"] svg')).not.toHaveCount(0);
  expect((await session("Crash")).status).toBe("error");

  await send(page, "recall");
  await expect(page.locator(".m-text").last()).toContainText("The first was: remember this");
  await idle(page);
  expect((await session("Crash")).status).not.toBe("error");
});

test("the daemon dies mid-reply: nothing is lost and the turn can be resumed", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Survivor");
  await send(page, "keep this in mind");
  await idle(page);
  await send(page, "[[slow]] alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau");
  await expect(page.locator(".m-text").last()).toContainText("alpha");

  await restartDaemon();

  // The UI reconnects by itself and replays the journal.
  await expect(page.locator(".offline-bar")).toHaveCount(0, { timeout: 15_000 });
  await expect(page.locator(".m-user").first()).toHaveText("keep this in mind");
  await expect(page.locator(".m-user").last()).toContainText("[[slow]] alpha beta");
  await expect(page.locator(".m-text").last()).toContainText("alpha");
  const resume = page.getByRole("button", { name: "Resume" });
  await expect(resume).toBeVisible();
  await resume.click();
  await idle(page);

  // Claude's own memory of the conversation is intact too.
  await send(page, "recall");
  await expect(page.locator(".m-text").last()).toContainText("The first was: keep this in mind");
  await idle(page);

  // And a cold reload shows the same history.
  await page.reload();
  await expect(page.locator(".m-user").first()).toHaveText("keep this in mind");
  await expect(page.locator(".m-text").last()).toContainText("The first was: keep this in mind");
});

test("session header: rename, menus close on a click outside, done / reopen, delete", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Starter");
  await send(page, "Draft a first version");
  await expect(page.locator(".m-text")).toHaveText("Echo: Draft a first version");
  await idle(page);
  // A click on the name renames it.
  await page.locator(".crumb.cur").click();
  await page.getByRole("textbox", { name: "Session title" }).fill("Launch plan");
  await page.keyboard.press("Enter");
  await expect(page.locator(".crumb.cur")).toHaveText("Launch plan");
  await expect(page.locator('.sidebar [data-session="Launch plan"]')).toBeVisible();

  // The menu closes on a click anywhere outside it, and on Escape.
  const menu = page.getByRole("menu");
  await page.getByRole("button", { name: "More actions" }).click();
  await expect(menu).toBeVisible();
  await page.locator(".transcript").click();
  await expect(menu).toHaveCount(0);
  await page.getByRole("button", { name: "More actions" }).click();
  await page.locator(".header").click({ position: { x: 600, y: 24 } });
  await expect(menu).toHaveCount(0);
  await page.getByRole("button", { name: "Session details" }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Session details" })).toHaveCount(0);
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Rename" }).click();
  await page.getByRole("textbox", { name: "Session title" }).fill("Launch plan v2");
  await page.keyboard.press("Enter");
  await expect(page.locator(".crumb.cur")).toHaveText("Launch plan v2");


  // A link to a session opens it.
  const link = `/?session=${(await session("Launch plan v2")).id}`;
  await page.goto("/");
  await page.getByRole("tablist", { name: "Spaces" }).getByRole("tab", { name: "App" }).click();
  await page.goto(link);
  await expect(page.locator(".crumb.cur")).toHaveText("Launch plan v2");

  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Mark as done" }).click();
  await expect(toast(page)).toHaveText("Marked as done");
  expect((await session("Launch plan v2")).status).toBe("done");
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Reopen" }).click();
  await expect(toast(page)).toHaveText("Session reopened");

  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: /Delete session/ }).click();
  const confirm = page.getByRole("alertdialog", { name: "Delete session" });
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(confirm).toHaveCount(0);
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: /Delete session/ }).click();
  await confirm.getByRole("button", { name: "Delete session" }).click();
  await expect(toast(page)).toHaveText("Session deleted");
  await expect(page.locator('.sidebar [data-session="Launch plan v2"]')).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Overview" })).toBeVisible();
});

test("sidebar right-click: rename, archive with undo, archived filter, restore, delete", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Tidy me");
  await newSession(page, "Keep open");
  const row = (title: string) => page.locator(`.sidebar [data-session="${title}"]`);
  const menu = page.getByRole("menu", { name: "Session actions" });

  // The menu opens at the cursor without switching the open session; Esc closes it.
  await row("Tidy me").click({ button: "right" });
  await expect(menu).toBeVisible();
  await expect(menu.getByRole("menuitem")).toHaveText(["Rename", "Close", "Archive", "Delete session…"]);
  await expect(page.locator(".crumb.cur")).toHaveText("Keep open");
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);

  // Rename in place; Esc cancels, Enter saves.
  await row("Tidy me").click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Rename" }).click();
  const field = page.locator(".sidebar").getByRole("textbox", { name: "Session title" });
  await field.fill("Never mind");
  await field.press("Escape");
  await expect(row("Tidy me")).toBeVisible();
  await row("Tidy me").click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Rename" }).click();
  await field.fill("Tidied");
  await field.press("Enter");
  await expect(row("Tidied")).toBeVisible();
  expect((await session("Tidied")).title).toBe("Tidied");

  // Archive leaves the list; Undo brings it back with the same status.
  const before = (await session("Tidied")).status;
  await row("Tidied").click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Archive" }).click();
  await expect(toast(page)).toContainText("“Tidied” archived");
  await expect(row("Tidied")).toHaveCount(0);
  await toast(page).getByRole("button", { name: "Undo" }).click();
  await expect(row("Tidied")).toBeVisible();
  expect((await session("Tidied")).archivedAt).toBeNull();
  expect((await session("Tidied")).status).toBe(before);

  // Archive again, then find it under the section's Archived filter and open it read-only.
  await row("Tidied").click({ button: "right" });
  await menu.getByRole("menuitem", { name: "Archive" }).click();
  await expect(row("Tidied")).toHaveCount(0);
  const sec = page.locator(".sidebar .sec").filter({ has: page.locator(`[data-session="Keep open"]`) });
  await sec.locator(".sec-head").hover();
  await sec.getByRole("button", { name: /^Options for/ }).click();
  await page.getByRole("menuitemradio", { name: /Archived/ }).click();
  await expect(row("Tidied")).toBeVisible();
  await expect(row("Keep open")).toHaveCount(0);
  await row("Tidied").click();
  await expect(page.locator(".crumb.cur")).toHaveText("Tidied");
  await expect(page.locator(".archived-banner")).toContainText("This session is archived.");
  await expect(composer(page)).toHaveCount(0);

  // Restore from the right-click menu; the filter falls back to All once nothing is archived.
  await row("Tidied").click({ button: "right" });
  await expect(menu.getByRole("menuitem")).toHaveText(["Rename", "Restore", "Delete session…"]);
  await menu.getByRole("menuitem", { name: "Restore" }).click();
  await expect(toast(page)).toContainText("“Tidied” restored");
  await expect(page.locator(".archived-banner")).toHaveCount(0);
  await expect(composer(page)).toBeVisible();
  await expect(row("Keep open")).toBeVisible();

  // Archive / Restore from the header menu too.
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Archive" }).click();
  await expect(page.locator(".archived-pill")).toBeVisible();
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Restore" }).click();
  await expect(page.locator(".archived-pill")).toHaveCount(0);

  // Delete from the sidebar asks first; deleting the open session goes back to Overview.
  await row("Tidied").click({ button: "right" });
  await menu.getByRole("menuitem", { name: /Delete session/ }).click();
  const confirm = page.getByRole("alertdialog", { name: "Delete session" });
  await expect(confirm).toContainText("Delete “Tidied”?");
  await confirm.getByRole("button", { name: "Delete session" }).click();
  await expect(toast(page)).toHaveText("Session deleted");
  await expect(row("Tidied")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Overview" })).toBeVisible();
  expect(await session("Tidied")).toBeUndefined();
});

test("the space context is given to Claude for new sessions", async ({ page }) => {
  const fam = (await snapshot()).families.find((f: any) => f.name === "Strategy");
  await rpc("space.update", { id: fam.id, context: "Be blunt. Numbers first." });
  await strategy(page);
  await newSession(page, "With context");
  await expect(page.locator(".ctx-chip")).toContainText("Strategy context");
  await send(page, "[[sys]]");
  await expect(page.locator(".m-text").last()).toContainText("Be blunt. Numbers first.");
  await idle(page);
});

test("ephemeral chat: its message box shows Opus 5.5, the model that chat runs on", async ({ page }) => {
  await strategy(page);
  await page.keyboard.press("ControlOrMeta+Shift+n");
  const chat = page.getByRole("dialog", { name: "Ephemeral chat" });
  await expect(chat.getByRole("button", { name: "Model and effort" })).toContainText("Opus 5.5");
});

test("overview: the composer starts a session with its first message and options", async ({ page }) => {
  await strategy(page);
  await page.locator(".sidebar").getByRole("button", { name: "Overview" }).click();
  const home = page.getByRole("region", { name: "Overview" });
  await expect(home.getByRole("button", { name: "Model and effort" })).toContainText("Opus Plan");
  await pickEffort(page, "Low", home);
  await home.getByRole("textbox", { name: "Message" }).fill("Compare three pricing models");
  await home.getByRole("textbox", { name: "Message" }).press("Enter");
  const dlg = page.getByRole("dialog", { name: "New session" });
  await expect(dlg.getByRole("textbox", { name: "Session title" })).toHaveValue("Compare three pricing models");
  await dlg.getByRole("button", { name: /^Create session/ }).click();
  await expect(page.locator(".m-user")).toHaveText("Compare three pricing models");
  await expect(page.locator(".m-text")).toHaveText("Echo: Compare three pricing models");
  await idle(page);
  expect((await session("Compare three pricing models")).effort).toBe("low");
  expect((await session("Compare three pricing models")).model).toBe("opusplan");

  // The overview lists it under its space and opens it on click.
  await page.locator(".sidebar").getByRole("button", { name: "Overview" }).click();
  const block = home.locator('[data-space="Strategy"]');
  await block.locator(".trow", { hasText: "Compare three pricing models" }).click();
  await expect(page.locator(".crumb.cur")).toHaveText("Compare three pricing models");
  // Its details lead back to the space.
  await page.getByRole("button", { name: "Session details" }).click();
  await page.getByRole("complementary", { name: "Session details" }).getByRole("button", { name: "Strategy" }).click();
  await expect(home).toBeVisible();
});

test("Claude asks choice questions: pick one, pick several, or write my own answer", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Choices");
  await send(page, "[[askq]]");
  const card = page.getByRole("group", { name: "Questions from Claude" });
  await expect(card).toContainText("Which colour?");
  await expect(card).toContainText("Which days?");
  await expect(page.locator(".working")).toHaveText("Waiting for your answer");
  await page.locator(".sidebar .rail-btn[aria-label=\"Needs review\"]").click();
  const choicesRow = page.getByRole("region", { name: "Needs review" }).locator(".ib-row", { hasText: "Choices" });
  await expect(choicesRow).toContainText("Claude is asking");
  await expect(choicesRow).not.toContainText("Permission needed");
  await open(page, "Choices");
  const sendAnswers = card.getByRole("button", { name: "Send answers" });
  await card.getByRole("button", { name: /^Blue/ }).click();
  await card.getByRole("button", { name: /^Mon/ }).click();
  await card.getByRole("button", { name: /^Wed/ }).click();
  await card.getByRole("button", { name: /^Mon/ }).click();
  await card.getByRole("button", { name: /^Mon/ }).click();
  await expect(card.getByRole("button", { name: /^Mon/ })).toHaveAttribute("aria-pressed", "true");
  await sendAnswers.click();
  await expect(page.locator(".m-text").last()).toHaveText('Your questions have been answered: "Which colour?"="Blue", "Which days?"="Mon, Wed".');
  await expect(card).toContainText("Your answer Blue");
  await expect(card.getByRole("button", { name: "Send answers" })).toHaveCount(0);
  await idle(page);

  await send(page, "[[askq]] again");
  const second = page.getByRole("group", { name: "Questions from Claude" }).last();
  await second.getByRole("button", { name: /^Red/ }).click();
  await second.getByRole("textbox", { name: "Your own answer to: Which colour?" }).fill("Green");
  await expect(second.getByRole("button", { name: /^Red/ })).toHaveAttribute("aria-pressed", "false");
  await expect(second.getByRole("button", { name: "Send answers" })).toBeDisabled();
  await second.getByRole("button", { name: /^Fri/ }).click();
  await second.getByRole("button", { name: "Send answers" }).click();
  await expect(page.locator(".m-text").last()).toHaveText('Your questions have been answered: "Which colour?"="Green", "Which days?"="Fri".');
  await idle(page);
});

test("Claude plans: ask for changes from Needs review, then approve in the session", async ({ page }) => {
  await strategy(page);
  await newSession(page, "Planning");
  const mode = page.locator(".cbtn[aria-label='Permissions']");
  await expect(mode).toHaveText("Manual");
  await send(page, "[[enterplan]]");
  await expect(mode).toHaveText("Plan");
  await idle(page);
  await expect(page.locator(".tools-block")).toHaveCount(0);

  await send(page, "[[exitplan]]");
  const card = page.getByRole("group", { name: "Plan to approve" });
  await expect(card).toContainText("Add the link helper");
  await expect(page.locator(".working")).toHaveText("Waiting for your approval");
  await expect(mode).toHaveText("Plan");
  await page.locator(".sidebar .rail-btn[aria-label=\"Needs review\"]").click();
  const inbox = page.getByRole("region", { name: "Needs review" });
  await expect(inbox.locator(".ib-row", { hasText: "Planning" })).toContainText("Plan to approve");
  await expect(inbox.locator(".ib-row", { hasText: "Planning" })).not.toContainText("Permission needed");
  await inbox.locator(".ib-row", { hasText: "Planning" }).click();
  const detail = inbox.locator(".ib-d");
  await expect(detail).toContainText("Add the link helper");
  await detail.getByRole("button", { name: "Ask for changes" }).click();
  await detail.getByRole("textbox", { name: "What should change?" }).fill("Split step 2 in two");
  await detail.getByRole("button", { name: "Send changes" }).click();
  await expect(toast(page)).toHaveText("Changes sent — Claude revises the plan");

  await open(page, "Planning");
  await expect(page.locator(".m-text").last()).toHaveText("Plan to revise: Split step 2 in two");
  await expect(card.first()).toContainText("Changes asked");
  await expect(card.first()).toContainText("Split step 2 in two");
  await idle(page);

  await send(page, "[[exitplan]] again");
  await expect(card).toHaveCount(2);
  await card.last().getByRole("button", { name: "Approve plan" }).click();
  await expect(page.locator(".m-text").last()).toHaveText("Plan approved.");
  await expect(card.last()).toContainText("Approved");
  await expect(mode).toHaveText("Manual");
  await idle(page);
});

import { expect, test, type Page } from "@playwright/test";
import { openAt, rpc, seedProject, snapshot, toast } from "./helpers";

test.describe.configure({ mode: "serial" });

let projectId = "";
let spaceId = "";

const allOn = { ide: true, git: true, issues: true, todos: true, cook: true };
const setModules = (value: Record<string, boolean>) => rpc("settings.set", { key: "modules", value });

test.beforeAll(async () => {
  const p = await seedProject("Modules demo", [{ name: "Repo", kind: "dev" }]);
  projectId = p.projectId;
  spaceId = p.families[0].id;
  await setModules(allOn);
});

// The setting is global: leave every module on for whoever runs next against this daemon.
test.afterAll(() => setModules(allOn));

const nav = (page: Page, name: RegExp) => page.locator(".sidebar").getByRole("button", { name });
const openModulesSettings = async (page: Page) => {
  await page.keyboard.press("ControlOrMeta+,");
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.getByRole("button", { name: "Modules" }).click();
  return settings;
};

test("Modules: turning Git Tree off in Settings removes it everywhere, Undo brings it back", async ({ page }) => {
  await openAt(page, { projectId, mode: "home" });
  await expect(nav(page, /Git Tree/)).toBeVisible();
  await expect(nav(page, /^IDE/)).toBeVisible();
  await expect(nav(page, /Issues & feedback/)).toBeVisible();

  const settings = await openModulesSettings(page);
  // The six modules: five on, Services off until it is asked for.
  await expect(settings.getByRole("switch")).toHaveCount(6);
  for (const name of ["IDE", "Git Tree", "Issues & feedback", "Notes", "Tickets"]) await expect(settings.getByRole("switch", { name, exact: true })).toHaveAttribute("aria-checked", "true");
  await expect(settings.getByRole("switch", { name: "Services", exact: true })).toHaveAttribute("aria-checked", "false");

  await settings.getByRole("switch", { name: "Git Tree", exact: true }).click();
  await expect(toast(page)).toContainText("Git Tree turned off");
  await expect(settings.getByRole("switch", { name: "Git Tree", exact: true })).toHaveAttribute("aria-checked", "false");
  await expect(settings.locator('[data-module="git"]')).toContainText("Sessions still commit, push and open pull requests.");
  // Behind the dialog the sidebar already follows, without a reload.
  await expect(nav(page, /Git Tree/)).toHaveCount(0);
  expect((await snapshot()).settings.modules).toEqual({ ide: true, git: false, issues: true, todos: true, services: false, cook: true });

  await toast(page).getByRole("button", { name: "Undo" }).click();
  await expect(settings.getByRole("switch", { name: "Git Tree", exact: true })).toHaveAttribute("aria-checked", "true");
  await expect(nav(page, /Git Tree/)).toBeVisible();

  // Off again, for good this time.
  await settings.getByRole("switch", { name: "Git Tree", exact: true }).click();
  await expect(nav(page, /Git Tree/)).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(settings).toHaveCount(0);

  // No shortcut, no command, and the daemon refuses its calls; the other modules are untouched.
  await page.keyboard.press("ControlOrMeta+g");
  await expect(page.getByRole("region", { name: "Git Tree" })).toHaveCount(0);
  await expect(page.locator(".app")).toHaveAttribute("data-mode", "home");
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByPlaceholder(/Search/).first().fill("Open");
  await expect(page.locator(".cp-row").filter({ hasText: "Open IDE" })).toBeVisible();
  await expect(page.locator(".cp-row").filter({ hasText: "Open Git Tree" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(rpc("git.refs", { spaceId })).rejects.toThrow("The Git Tree module is turned off. Turn it on in Settings → Modules.");
  await rpc("files.checkouts", { spaceId });

  await page.keyboard.press("ControlOrMeta+e");
  await expect(page.getByRole("region", { name: "IDE" })).toBeVisible();
});

test("Modules: turning off the module whose screen is open goes back to the overview", async ({ page }) => {
  await setModules(allOn);
  await openAt(page, { projectId, mode: "git" });
  await expect(page.getByRole("region", { name: "Git Tree" })).toBeVisible();

  await setModules({ ...allOn, git: false });
  await expect(page.getByRole("region", { name: "Git Tree" })).toHaveCount(0);
  await expect(page.locator(".app")).toHaveAttribute("data-mode", "home");

  // On again: the sidebar entry and the shortcut are back.
  await setModules(allOn);
  await expect(nav(page, /Git Tree/)).toBeVisible();
  await page.keyboard.press("ControlOrMeta+g");
  await expect(page.getByRole("region", { name: "Git Tree" })).toBeVisible();
});

test("Modules: IDE and Issues turned off leave the sidebar, their data stays", async ({ page }) => {
  await setModules(allOn);
  const ticket = await rpc<{ id: string }>("ticket.create", { spaceId, title: "Kept while the module is off" });
  await openAt(page, { projectId, mode: "home" });
  await expect(nav(page, /Issues & feedback/)).toContainText("1");

  await setModules({ ide: false, git: true, issues: false });
  await expect(nav(page, /Issues & feedback/)).toHaveCount(0);
  await expect(nav(page, /^IDE/)).toHaveCount(0);
  await expect(nav(page, /Git Tree/)).toBeVisible();
  // ⌘E and ⇧⌘K open nothing.
  await page.keyboard.press("ControlOrMeta+e");
  await page.keyboard.press("ControlOrMeta+Shift+k");
  await expect(page.getByRole("region", { name: "IDE" })).toHaveCount(0);
  await expect(page.locator(".app")).toHaveAttribute("data-mode", "home");
  expect((await snapshot()).modules.issues).toBeUndefined();

  await setModules(allOn);
  await nav(page, /Issues & feedback/).click();
  await expect(page.getByRole("region", { name: "Issues & feedback" })).toContainText("Kept while the module is off");
  expect((await snapshot()).modules.issues.tickets.some((t: { id: string }) => t.id === ticket.id)).toBe(true);
});

test("Modules: Git Tree offers the editor only while the IDE is on", async ({ page }) => {
  await setModules(allOn);
  const sections = (await snapshot()).sections.filter((s: { familyId: string }) => s.familyId === spaceId);
  await rpc("session.create", { sectionId: sections[0].id, title: "Modules worktree", workspace: "worktree", branch: "e2e/modules", base: "main" });
  await openAt(page, { projectId, mode: "git" });
  const gt = page.getByRole("region", { name: "Git Tree" });
  const wt = gt.locator(".gt-refs .gt-ref").filter({ hasText: "e2e/modules" }).first();
  const menu = page.getByRole("menu");

  await wt.click({ button: "right" });
  await expect(menu.getByRole("menuitem", { name: /Open session/ })).toBeVisible();
  await menu.getByRole("menuitem", { name: /Open in IDE/ }).click();
  // The IDE opens on that worktree's checkout.
  const ide = page.getByRole("region", { name: "IDE" });
  await expect(ide.getByRole("button", { name: "Choose checkout" })).toContainText("e2e/modules");

  await setModules({ ...allOn, ide: false });
  await expect(ide).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+g");
  await wt.click({ button: "right" });
  await expect(menu.getByRole("menuitem", { name: /Open session/ })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: /Open in IDE/ })).toHaveCount(0);
});

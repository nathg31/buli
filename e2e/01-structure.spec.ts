import { expect, test } from "@playwright/test";
import { fixture, snapshot, toast } from "./helpers";

test.describe.configure({ mode: "serial" });

test("first run: the app asks for a project and creates it with its spaces", async ({ page }) => {
  const { repo } = await fixture();
  await page.goto("/");
  const dlg = page.getByRole("dialog", { name: "New project" });
  await expect(dlg).toContainText("Welcome to Buli");
  await expect(dlg.getByRole("button", { name: "Create project" })).toBeDisabled();

  await dlg.getByRole("textbox", { name: "Project name" }).fill("Orbit");
  await dlg.getByText("Product", { exact: true }).click();
  await dlg.getByRole("textbox", { name: "Repository folder" }).fill(repo);
  await dlg.getByRole("textbox", { name: "Organisation" }).fill("github.com/orbit");
  await dlg.getByRole("button", { name: "Create project" }).click();

  await expect(page.getByRole("button", { name: "Switch project" })).toContainText("Orbit");
  const tabs = page.getByRole("tablist", { name: "Spaces" });
  for (const name of ["App", "Strategy"]) await expect(tabs.getByRole("tab", { name })).toBeVisible();
  await expect(tabs.getByRole("tab", { name: "App" })).toHaveAttribute("aria-selected", "true");
  // A Development space starts with a current release.
  await expect(page.locator(".sec", { hasText: "v0.1.0" })).toContainText("Current");
});

test("a project with a Development space refuses a folder that is not a git repository", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Switch project" }).click();
  await page.getByRole("menuitem", { name: "New project" }).click();
  const dlg = page.getByRole("dialog", { name: "New project" });
  await dlg.getByRole("textbox", { name: "Project name" }).fill("Broken");
  await dlg.getByRole("textbox", { name: "Repository folder" }).fill("/definitely/not/here");
  await dlg.getByRole("button", { name: "Create project" }).click();
  await expect(toast(page)).toBeVisible();
  await expect(dlg).toBeVisible();
  await dlg.getByRole("button", { name: "Cancel" }).click();
  await expect(dlg).toHaveCount(0);
  expect((await snapshot()).projects.map((p: any) => p.name)).toEqual(["Orbit"]);
});

test("spaces: switch with the icon row, create, edit context, delete", async ({ page }) => {
  await page.goto("/");
  const tabs = page.getByRole("tablist", { name: "Spaces" });
  await tabs.getByRole("tab", { name: "Strategy" }).click();
  await expect(page.locator(".group-label", { hasText: "Sections" })).toBeVisible();
  await tabs.getByRole("tab", { name: "App" }).click();
  await expect(tabs.getByRole("tab", { name: "App" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".group-label", { hasText: "Releases" })).toBeVisible();

  // Create a General space.
  await tabs.getByRole("button", { name: "New space" }).click();
  const pop = page.getByRole("dialog", { name: "New space" });
  await pop.getByPlaceholder("e.g. Web app, Sales, Ops").fill("Ops");
  await pop.getByText("General", { exact: true }).click();
  await pop.getByRole("button", { name: "Icon briefcase" }).click();
  await pop.getByRole("button", { name: "Create space" }).click();
  await expect(tabs.getByRole("tab", { name: "Ops" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".sec", { hasText: "General" })).toBeVisible();

  // Edit: name and the context given to Claude.
  await page.getByRole("button", { name: "Space settings" }).click();
  const edit = page.getByRole("dialog", { name: "Space settings" });
  await edit.locator("textarea").fill("Always answer with a numbered list.");
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(toast(page)).toHaveText("Space saved");
  expect((await snapshot()).families.find((f: any) => f.name === "Ops").context).toBe("Always answer with a numbered list.");

  // Delete asks twice.
  await page.getByRole("button", { name: "Space settings" }).click();
  await edit.getByRole("button", { name: "Delete space" }).click();
  await edit.getByRole("button", { name: "Confirm delete" }).click();
  await expect(tabs.getByRole("tab", { name: "Ops" })).toHaveCount(0);
});

test("a Development space can start without a repository; a bad path is reported, not swallowed", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("tablist", { name: "Spaces" }).getByRole("button", { name: "New space" }).click();
  const pop = page.getByRole("dialog", { name: "New space" });
  await pop.getByPlaceholder("e.g. Web app, Sales, Ops").fill("Mobile");
  await pop.getByText("Development", { exact: true }).click();
  await pop.getByRole("textbox", { name: "Repository folder" }).fill("/nope");
  await pop.getByRole("button", { name: "Create space" }).click();
  await expect(toast(page)).toBeVisible();
  expect((await snapshot()).families.some((f: any) => f.name === "Mobile")).toBe(false);

  // Without a folder the space is created; the sidebar offers to add the repository.
  await pop.getByRole("textbox", { name: "Repository folder" }).fill("");
  await pop.getByRole("button", { name: "Create space" }).click();
  await expect(page.getByRole("button", { name: "Add repository" })).toBeVisible();
  const mobile = (await snapshot()).families.find((f: any) => f.name === "Mobile");
  expect(mobile.repoPath).toBeNull();
  await page.getByRole("button", { name: "Add repository" }).click();
  const edit = page.getByRole("dialog", { name: "Space settings" });
  await edit.getByRole("button", { name: "Delete space" }).click();
  await edit.getByRole("button", { name: "Confirm delete" }).click();
});

test("a General space opens on a folder without git; a Development space refuses it", async ({ page }) => {
  const { work } = await fixture();
  await page.goto("/");
  const tabs = page.getByRole("tablist", { name: "Spaces" });
  await tabs.getByRole("button", { name: "New space" }).click();
  const pop = page.getByRole("dialog", { name: "New space" });
  await pop.getByPlaceholder("e.g. Web app, Sales, Ops").fill("Workspace");
  await pop.getByText("Development", { exact: true }).click();
  await pop.getByRole("textbox", { name: "Repository folder" }).fill(work);
  await pop.getByRole("button", { name: "Create space" }).click();
  await expect(toast(page)).toContainText("not a git repository");
  expect((await snapshot()).families.some((f: any) => f.name === "Workspace")).toBe(false);

  await pop.getByText("General", { exact: true }).click();
  await expect(pop).toContainText("Any folder: a git repository, or a plain folder");
  await pop.getByRole("button", { name: "Create space" }).click();
  await expect(tabs.getByRole("tab", { name: "Workspace" })).toHaveAttribute("aria-selected", "true");
  expect((await snapshot()).families.find((f: any) => f.name === "Workspace").repoPath).toBe(work);

  await page.getByRole("button", { name: "Space settings" }).click();
  const edit = page.getByRole("dialog", { name: "Space settings" });
  await edit.getByRole("button", { name: "Delete space" }).click();
  await edit.getByRole("button", { name: "Confirm delete" }).click();
  await expect(tabs.getByRole("tab", { name: "Workspace" })).toHaveCount(0);
});

test("releases: create, change stage, rename, filter, delete", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "New release" }).first().click();
  await page.getByRole("textbox", { name: "New release version" }).fill("0.2.0");
  await page.keyboard.press("Enter");
  const sec = page.locator(".sec-head", { hasText: "v0.2.0" });
  await expect(sec).toBeVisible();

  await sec.hover();
  await sec.getByRole("button", { name: "Options for 0.2.0" }).click();
  await sec.getByRole("menuitemradio", { name: "Next" }).click();
  await expect(sec.locator(".sec-tag").first()).toHaveText("Next");

  await sec.hover();
  await sec.getByRole("button", { name: "Options for 0.2.0" }).click();
  await sec.getByRole("menuitem", { name: "Rename" }).click();
  await page.getByRole("textbox", { name: "Section name" }).fill("0.3.0");
  await page.keyboard.press("Enter");
  const renamed = page.locator(".sec-head", { hasText: "v0.3.0" });
  await expect(renamed).toBeVisible();

  await renamed.hover();
  await renamed.getByRole("button", { name: "Options for 0.3.0" }).click();
  await renamed.getByRole("menuitemradio", { name: "Waiting on you" }).click();
  await expect(renamed).toContainText("Waiting on you");

  // Shipped releases fold away under their own group.
  await renamed.hover();
  await renamed.getByRole("button", { name: "Options for 0.3.0" }).click();
  await renamed.getByRole("menuitemradio", { name: "Shipped" }).click();
  await expect(page.locator(".sec-head", { hasText: "v0.3.0" })).toHaveCount(0);
  await page.locator(".group-label", { hasText: "Shipped" }).click();
  const shipped = page.locator(".sec-head", { hasText: "v0.3.0" });
  await expect(shipped).toBeVisible();

  await shipped.hover();
  await shipped.getByRole("button", { name: "Options for 0.3.0" }).click();
  await shipped.getByRole("menuitem", { name: "Delete section" }).click();
  await expect(toast(page)).toHaveText("Section deleted");
  await expect(page.locator(".sec-head", { hasText: "v0.3.0" })).toHaveCount(0);
});

test("projects: create a second one, switch between them, each keeps its own spaces", async ({ page }) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Switch project" }).click();
  await page.getByRole("menuitem", { name: "New project" }).click();
  const dlg = page.getByRole("dialog", { name: "New project" });
  await dlg.getByRole("textbox", { name: "Project name" }).fill("Side notes");
  await dlg.getByText("No code", { exact: true }).click();
  await expect(dlg.getByRole("textbox", { name: "Repository folder" })).toHaveCount(0);
  await dlg.getByRole("button", { name: "Create project" }).click();

  await expect(page.getByRole("button", { name: "Switch project" })).toContainText("Side notes");
  const tabs = page.getByRole("tablist", { name: "Spaces" });
  await expect(tabs.getByRole("tab", { name: "Notes" })).toBeVisible();
  await expect(tabs.getByRole("tab", { name: "App" })).toHaveCount(0);

  await page.getByRole("button", { name: "Switch project" }).click();
  await page.getByRole("menuitem", { name: /Orbit/ }).click();
  await expect(tabs.getByRole("tab", { name: "App" })).toBeVisible();

  // The choice survives a reload: it lives in the daemon, not in the tab.
  await page.reload();
  await expect(page.getByRole("button", { name: "Switch project" })).toContainText("Orbit");
});

test("chrome: theme toggle, hide and show the sidebar", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.getByRole("button", { name: "Dark theme" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.getByRole("button", { name: "Light theme" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");

  await page.getByRole("button", { name: "Hide sidebar" }).click();
  await expect(page.locator(".sidebar")).toHaveCount(0);
  await page.getByRole("button", { name: "Show sidebar" }).click();
  await expect(page.locator(".sidebar")).toBeVisible();
  await page.keyboard.press("ControlOrMeta+b");
  await expect(page.locator(".sidebar")).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+b");
  await expect(page.locator(".sidebar")).toBeVisible();
});

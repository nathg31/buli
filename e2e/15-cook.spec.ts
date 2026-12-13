import { expect, test, type Page } from "@playwright/test";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { openAt, rpc } from "./helpers";

test.describe.configure({ mode: "serial" });

const fixtures = path.resolve("crates/buli-daemon/tests/fixtures/cook");
const workspace = mkdtempSync(path.join(tmpdir(), "buli-cook-"));
let projectId = "";
let spaceId = "";

const writeCook = (folder: string, files: Record<string, string>) => {
  mkdirSync(path.join(workspace, folder, ".cook"), { recursive: true });
  for (const [name, content] of Object.entries(files)) writeFileSync(path.join(workspace, folder, ".cook", name), content);
};
const example = (name: string) => readFileSync(path.join(fixtures, name), "utf8");

test.beforeAll(async () => {
  writeFileSync(path.join(workspace, "wt.sh"), "");
  mkdirSync(path.join(workspace, "VOL-1234-1-gather-filter/.cook"), { recursive: true });
  cpSync(fixtures, path.join(workspace, "VOL-1234-1-gather-filter/.cook"), { recursive: true });
  projectId = (await rpc<{ id: string }>("project.create", { name: "Cook demo" })).id;
  const space = await rpc<{ id: string }>("space.create", { projectId, name: "Tickets folder", kind: "general", repoPath: workspace });
  spaceId = space.id;
});

const screen = (page: Page) => page.getByRole("region", { name: "Tickets" });
const openScreen = async (page: Page) => {
  await openAt(page, { projectId, familyByProject: { [projectId]: spaceId }, mode: "home" });
  await page.locator(".sidebar .sb-scroll").getByRole("button", { name: /^Tickets/ }).click();
  await expect(screen(page)).toBeVisible();
};

test("Tickets: the folder's ticket is listed with its stage and opens with its tabs", async ({ page }) => {
  await openScreen(page);
  const row = screen(page).getByRole("option", { name: /VOL-1234/ });
  await expect(row).toContainText("Skip empty tags when filtering HTML");
  await expect(row).toContainText("triage");
  await expect(row).toContainText("1 PR");

  await expect(screen(page).getByRole("heading", { name: "Skip empty tags when filtering HTML" })).toBeVisible();
  await expect(screen(page).getByRole("tab", { name: /Self-review/ })).toContainText("2");
  await expect(screen(page).getByRole("tab", { name: /PR/ })).toContainText("1");
  await expect(screen(page).getByRole("tab", { name: /Triage/ })).toContainText("2");
  await screen(page).getByRole("tab", { name: /^PR/ }).click();
  await expect(screen(page).getByRole("tabpanel", { name: "PR" })).toContainText("will show here");
});

test("Tickets: a ticket the skill writes while the screen is open appears, and so does a bad file", async ({ page }) => {
  await openScreen(page);
  await expect(screen(page).getByRole("option")).toHaveCount(1);

  writeCook("VOL-2000-new-ticket", { "start.json": example("start.json").replace("Skip empty tags when filtering HTML", "A ticket planned just now").replace("VOL-1234", "VOL-2000").replace("2026-12-13T09:30:00Z", "2026-12-14T09:30:00Z") });
  await expect(screen(page).getByRole("option", { name: /VOL-2000/ })).toContainText("start");
  await expect(screen(page).getByRole("option").first()).toContainText("A ticket planned just now");

  writeCook("VOL-3000-broken", { "start.json": example("start.json").replace("VOL-1234", "VOL-3000"), "ship.json": "{ \"version\": 1," });
  const broken = screen(page).getByRole("option", { name: /VOL-3000/ });
  await expect(broken.getByLabel("Unreadable file")).toBeVisible();
  await broken.click();
  await expect(screen(page).getByRole("alert")).toContainText("ship.json");
});

test("Tickets: the stage chips filter the list", async ({ page }) => {
  await openScreen(page);
  const chip = (name: string) => screen(page).getByRole("button", { name: new RegExp(`^${name}`) });
  await expect(chip("All")).toContainText("3");
  await chip("Start").click();
  await expect(screen(page).getByRole("option")).toHaveCount(1);
  await chip("Build").click();
  await expect(screen(page).getByRole("option")).toHaveCount(0);
  await expect(screen(page)).toContainText("No ticket in this stage.");
  await chip("All").click();
  await expect(screen(page).getByRole("option")).toHaveCount(3);
});

test("Tickets: a space without ticket folders says what to do", async ({ page }) => {
  const bare = await rpc<{ id: string }>("space.create", { projectId, name: "Bare", kind: "general" });
  await openAt(page, { projectId, familyByProject: { [projectId]: bare.id }, mode: "home" });
  await page.locator(".sidebar .sb-scroll").getByRole("button", { name: /^Tickets/ }).click();
  await expect(screen(page)).toContainText("No tickets yet");
  await expect(screen(page)).toContainText("Pick a ticket to see where it stands.");
});

test("Tickets: a list the daemon cannot give shows why, and a write only reloads Tickets", async ({ page }) => {
  await page.route("**/rpc", async (route) => {
    const { method } = route.request().postDataJSON();
    if (method === "cook.tickets") return route.fulfill({ json: { error: "The ticket list is unavailable" } });
    return route.continue();
  });
  await openScreen(page);
  await expect(screen(page).getByRole("alert")).toContainText("The ticket list is unavailable");
});

test("Tickets: a write in a .cook folder reloads the tickets and nothing else", async ({ page }) => {
  await openScreen(page);
  const methods: string[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/rpc")) methods.push(request.postDataJSON().method);
  });
  writeCook("VOL-4000-reload-only", { "start.json": example("start.json").replace("VOL-1234", "VOL-4000") });
  await expect(screen(page).getByRole("option", { name: /VOL-4000/ })).toBeVisible();
  expect(methods).toContain("cook.tickets");
  expect(methods).not.toContain("snapshot");
});

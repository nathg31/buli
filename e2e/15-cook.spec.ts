import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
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
const gitRepo = (dir: string) => {
  mkdirSync(dir, { recursive: true });
  execFileSync("git", ["init", "-q"], { cwd: dir });
  execFileSync("git", ["-c", "user.name=e2e", "-c", "user.email=e2e@example.test", "commit", "-q", "--allow-empty", "-m", "first"], { cwd: dir });
};

test.beforeAll(async () => {
  writeFileSync(path.join(workspace, "wt.sh"), "");
  mkdirSync(path.join(workspace, "VOL-1234-1-gather-filter/.cook"), { recursive: true });
  cpSync(fixtures, path.join(workspace, "VOL-1234-1-gather-filter/.cook"), { recursive: true });
  gitRepo(path.join(workspace, "VOL-1234-1-gather-filter/cts"));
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

const ticketWithFinding = "VOL-4000-fix-finding";

test("Self-review: the repo shows its findings, a stale badge, and the fix already waiting", async ({ page }) => {
  await openScreen(page);
  await screen(page).getByRole("option", { name: /VOL-1234/ }).click();
  const cts = screen(page).getByRole("region", { name: "Self-review of cts" });
  await expect(cts).toContainText("reviewed a1b2c3d");
  await expect(cts).toContainText(/stale: HEAD is now [0-9a-f]{7}/);
  await expect(cts).toContainText("142 production lines");
  await expect(cts).toContainText("bugs-safety, reuse, grid");
  await expect(cts.getByRole("row", { name: /HtmlFilter\.java:48/ })).toContainText("fixed");
  await expect(cts.getByRole("row", { name: /HtmlFilter\.java:48/ }).getByRole("button")).toHaveCount(0);
  const later = cts.getByRole("row", { name: /HtmlFilter\.java:77/ });
  await expect(later).toContainText("later");
  await expect(later).toContainText("Fix pending");
  await expect(later.getByRole("button", { name: "Fix this finding" })).toHaveCount(0);
  await expect(cts.getByRole("button", { name: "Rerun self-review" })).toBeVisible();
});

test("Self-review: Fix this finding and Rerun self-review save a pending action when no session works on the ticket", async ({ page }) => {
  writeCook(ticketWithFinding, {
    "start.json": example("start.json").replace("Skip empty tags when filtering HTML", "A ticket with a finding to fix").replace("VOL-1234", "VOL-4000").replace("2026-12-13T09:30:00Z", "2026-12-15T09:30:00Z"),
    "build.json": example("build.json").replace("VOL-1234", "VOL-4000").replace("2026-12-13T10:05:00Z", "2026-12-15T10:05:00Z"),
  });
  gitRepo(path.join(workspace, ticketWithFinding, "cts"));
  await openScreen(page);
  await screen(page).getByRole("option", { name: /VOL-4000/ }).click();

  await expect(screen(page)).toContainText("No session works on this ticket");
  const later = screen(page).getByRole("row", { name: /HtmlFilter\.java:77/ });
  await later.getByRole("button", { name: "Fix this finding" }).click();
  await expect(later).toContainText("Fix pending");
  await expect(later.getByRole("button")).toHaveCount(0);
  await screen(page).getByRole("button", { name: "Rerun self-review" }).click();
  await expect(screen(page)).toContainText("Rerun pending");
  await expect(screen(page).getByRole("button", { name: "Rerun self-review" })).toHaveCount(0);

  const saved = JSON.parse(readFileSync(path.join(workspace, ticketWithFinding, ".cook/actions.json"), "utf8"));
  expect(saved.actions.map((a: { kind: string; target: string }) => [a.kind, a.target])).toEqual([["fix_finding", "f2"], ["rerun_self_review", "cts"]]);
});

test("PR: a card per pull request with what GitHub says, the CodeRabbit round and the close checklist", async ({ page }) => {
  await openScreen(page);
  await screen(page).getByRole("option", { name: /VOL-1234/ }).click();
  await screen(page).getByRole("tab", { name: /^PR/ }).click();
  const card = screen(page).getByRole("region", { name: "Pull request cts #1234" });
  await expect(card).toContainText("VOL-1234 Skip empty tags when filtering HTML");
  await expect(card).toContainText("Open");
  await expect(card).toContainText("Mergeable");
  await expect(card).toContainText("build: passed");
  await expect(card).toContainText("integration: failed");
  await expect(card).toContainText("lint: running");
  await expect(card).toContainText("round 1 of 2");
  await expect(card).toContainText("reviewer-a: changes requested");
  await expect(card).toContainText("reviewer-a, reviewer-b proposed, not requested");
  await expect(card).toContainText("Merged: not done");
  await expect(card.getByRole("link", { name: "Open on GitHub" })).toHaveAttribute("href", "https://github.com/volubileai/cts/pull/1234");
  await expect(screen(page).getByRole("button", { name: "Refresh" })).toBeEnabled();
});

test("PR: a GitHub failure shows on its own card and the other card still loads", async ({ page }) => {
  const ship = JSON.parse(example("ship.json").replace("VOL-1234", "VOL-4000").replace("2026-12-13T11:20:00Z", "2026-12-15T11:20:00Z"));
  ship.pull_requests.push({ ...ship.pull_requests[0], repo: "aihub", number: 404, url: "https://github.com/volubileai/aihub/pull/404" });
  mkdirSync(path.join(workspace, ticketWithFinding, "aihub"), { recursive: true });
  writeCook(ticketWithFinding, { "ship.json": JSON.stringify(ship, null, 2) });
  await openScreen(page);
  await screen(page).getByRole("option", { name: /VOL-4000/ }).click();
  await screen(page).getByRole("tab", { name: /^PR/ }).click();

  await expect(screen(page).getByRole("region", { name: "Pull request aihub #404" }).getByRole("alert")).toContainText("Could not resolve to a PullRequest");
  await expect(screen(page).getByRole("region", { name: "Pull request cts #1234" })).toContainText("build: passed");
});

test("PR: a ticket with only a plan shows its planned pull requests as not opened", async ({ page }) => {
  await openScreen(page);
  await screen(page).getByRole("option", { name: /VOL-2000/ }).click();
  await screen(page).getByRole("tab", { name: /^PR/ }).click();
  const planned = screen(page).getByRole("region", { name: "Planned pull request in cts" });
  await expect(planned).toHaveCount(2);
  await expect(planned.first()).toContainText("not opened");
  await expect(planned.first()).toContainText("VOL-1234-1-gather-filter into main");
});

test("Tickets: a space without ticket folders says what to do", async ({ page }) => {
  const bare = await rpc<{ id: string }>("space.create", { projectId, name: "Bare", kind: "general" });
  await openAt(page, { projectId, familyByProject: { [projectId]: bare.id }, mode: "home" });
  await page.locator(".sidebar .sb-scroll").getByRole("button", { name: /^Tickets/ }).click();
  await expect(screen(page)).toContainText("No tickets yet");
  await expect(screen(page)).toContainText("Pick a ticket to see where it stands.");
});

test("Tickets: a list the daemon cannot give shows why", async ({ page }) => {
  await page.route("**/rpc", async (route) => {
    const { method } = route.request().postDataJSON();
    if (method === "cook.tickets") return route.fulfill({ json: { error: "The ticket list is unavailable" } });
    return route.continue();
  });
  await openScreen(page);
  await expect(screen(page).getByRole("alert")).toContainText("The ticket list is unavailable");
});

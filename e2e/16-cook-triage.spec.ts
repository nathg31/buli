import { expect, test, type Page } from "@playwright/test";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { openAt, rpc, snapshot } from "./helpers";

test.describe.configure({ mode: "serial" });

const fixtures = path.resolve("crates/buli-daemon/tests/fixtures/cook");
const workspace = mkdtempSync(path.join(tmpdir(), "buli-cook-triage-"));
let projectId = "";
let spaceId = "";

const ticketFolder = (folder: string) => {
  mkdirSync(path.join(workspace, folder, ".cook"), { recursive: true });
  mkdirSync(path.join(workspace, folder, "cts"), { recursive: true });
  cpSync(fixtures, path.join(workspace, folder, ".cook"), { recursive: true });
  return path.join(workspace, folder, ".cook");
};

test.beforeAll(async () => {
  writeFileSync(path.join(workspace, "wt.sh"), "");
  ticketFolder("VOL-1234-1-gather-filter");
  const missingOnGithub = ticketFolder("VOL-5000-missing-pr");
  writeFileSync(path.join(missingOnGithub, "triage.json"), readFileSync(path.join(fixtures, "triage.json"), "utf8").replace('"number": 1234', '"number": 9999').replace("VOL-1234", "VOL-5000"));
  writeFileSync(path.join(missingOnGithub, "ship.json"), readFileSync(path.join(fixtures, "ship.json"), "utf8").replace('"number": 1234', '"number": 9999').replace("pull/1234", "pull/9999").replace("VOL-1234", "VOL-5000"));
  writeFileSync(path.join(missingOnGithub, "start.json"), readFileSync(path.join(fixtures, "start.json"), "utf8").replace("VOL-1234", "VOL-5000").replace("Skip empty tags when filtering HTML", "A pull request GitHub does not know"));
  const askSession = ticketFolder("VOL-6000-ask-session");
  for (const file of ["start.json", "triage.json", "ship.json"]) writeFileSync(path.join(askSession, file), readFileSync(path.join(fixtures, file), "utf8").replaceAll("VOL-1234", "VOL-6000").replace("Skip empty tags when filtering HTML", "A ticket with a session"));
  projectId = (await rpc<{ id: string }>("project.create", { name: "Cook triage demo" })).id;
  spaceId = (await rpc<{ id: string }>("space.create", { projectId, name: "Tickets folder", kind: "general", repoPath: workspace })).id;
  const section = (await snapshot()).sections.find((s: any) => s.familyId === spaceId);
  await rpc("session.create", { sectionId: section.id, title: "Work on 6000", cwd: "VOL-6000-ask-session" });
});

const screen = (page: Page) => page.getByRole("region", { name: "Tickets" });
const openTriage = async (page: Page, ticket: RegExp) => {
  await openAt(page, { projectId, familyByProject: { [projectId]: spaceId }, mode: "home" });
  await page.locator(".sidebar .sb-scroll").getByRole("button", { name: /^Tickets/ }).click();
  await screen(page).getByRole("option", { name: ticket }).click();
  await screen(page).getByRole("tab", { name: /Triage/ }).click();
};

test("Triage: the open threads come from GitHub, joined with the verdicts of triage.json", async ({ page }) => {
  await openTriage(page, /VOL-1234/);
  const card = screen(page).getByRole("region", { name: "cts #1234" });
  await expect(card).toContainText("3 unresolved threads");
  await expect(card).toContainText("coderabbitai");
  await expect(card).toContainText("HtmlFilter.java:48");
  await expect(card).toContainText("A page made only of empty tags still returns a blank line.");
  await expect(card.getByRole("group", { name: "Verdict for coderabbitai on HtmlFilter.java:48" }).getByRole("button", { name: "Take", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(card.getByRole("textbox", { name: "Reply to coderabbitai on HtmlFilter.java:48" })).toHaveValue("Done in 0f1e2d3.");
  await expect(card).toContainText("posted");
  await expect(card.getByRole("group", { name: "Verdict for reviewer-a on HtmlFilter.java:?" }).getByRole("button", { name: "Later" })).toHaveAttribute("aria-pressed", "true");
  await expect(card).not.toContainText("Add a null check on the page body");
  await expect(card.getByRole("status")).toContainText("1 thread is not triaged yet.");
  await expect(card).toContainText("Not triaged yet: the session proposes a verdict on its next triage turn.");
  await expect(card.getByRole("group", { name: /Verdict for reviewer-b/ })).toHaveCount(0);
  await expect(card.getByRole("textbox", { name: /Reply to reviewer-b/ })).toHaveCount(0);
  await expect(screen(page).getByRole("button", { name: "Send to session" })).toBeDisabled();
});

test("Triage: a changed verdict and a changed reply are sent as two pending actions", async ({ page }) => {
  await openTriage(page, /VOL-1234/);
  const card = screen(page).getByRole("region", { name: "cts #1234" });
  await card.getByRole("group", { name: "Verdict for reviewer-a on HtmlFilter.java:?" }).getByRole("button", { name: "Take", exact: true }).click();
  await card.getByRole("textbox", { name: "Reply to reviewer-a on HtmlFilter.java:?" }).fill("Good point, done.");
  await expect(screen(page).getByText("2 changes pending: 1 verdict, 1 reply")).toBeVisible();

  await screen(page).getByRole("tab", { name: /Self-review/ }).click();
  await screen(page).getByRole("tab", { name: /Triage/ }).click();
  await expect(screen(page).getByText("2 changes pending: 1 verdict, 1 reply")).toBeVisible();

  await screen(page).getByRole("button", { name: "Send to session" }).click();
  await expect(screen(page).getByText("No changes yet")).toBeVisible();
  await expect(screen(page)).toContainText("No session works in this ticket folder");
  await expect(card.getByRole("textbox", { name: "Reply to reviewer-a on HtmlFilter.java:?" })).toHaveValue("Good point, done.");
  await expect(card.getByRole("group", { name: "Verdict for reviewer-a on HtmlFilter.java:?" }).getByRole("button", { name: "Take", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(card).toContainText("waiting for the session");

  const ticket = await rpc<{ pending_actions: { kind: string; target: string; value: string }[] }>("cook.ticket", { spaceId, folder: "VOL-1234-1-gather-filter" });
  expect(ticket.pending_actions.filter((a) => a.kind !== "fix_finding").map(({ kind, target, value }) => ({ kind, target, value }))).toEqual([
    { kind: "set_verdict", target: "PRRT_kwDOExample0002", value: "take" },
    { kind: "edit_reply", target: "PRRT_kwDOExample0002", value: "Good point, done." },
  ]);
});

test("Triage: a pull request GitHub cannot read shows the error on its card", async ({ page }) => {
  await openTriage(page, /VOL-5000/);
  const card = screen(page).getByRole("region", { name: "cts #9999" });
  await expect(card.getByRole("alert")).toContainText("Could not read the threads: GraphQL: Could not resolve to a PullRequest with the number of 9999.");
  await expect(card).not.toContainText("unresolved");
  await expect(screen(page).getByRole("tab", { name: /Triage/ })).toBeVisible();
});

test("Triage: Ask the session to triage tells the session of the ticket and saves no change", async ({ page }) => {
  const notifications: Record<string, unknown>[] = [];
  await page.route("**/rpc", async (route) => {
    const { method, params } = route.request().postDataJSON();
    if (method !== "cook.notifySession") return route.continue();
    notifications.push(params);
    return route.fulfill({ json: { result: {} } });
  });
  await openTriage(page, /VOL-6000/);
  await screen(page).getByRole("region", { name: "cts #1234" }).getByRole("button", { name: "Ask the session to triage" }).click();
  await expect(page.getByText("The session was asked to triage.")).toBeVisible();
  expect(notifications).toHaveLength(1);
  expect(notifications[0]).toMatchObject({ folder: "VOL-6000-ask-session", ask: "triage" });
  const ticket = await rpc<{ pending_actions: { kind: string }[] }>("cook.ticket", { spaceId, folder: "VOL-6000-ask-session" });
  expect(ticket.pending_actions.filter((a) => a.kind !== "fix_finding")).toEqual([]);
});

test("Triage: when the session cannot be told, the changes stay saved and the session can be told again", async ({ page }) => {
  let sessionReachable = false;
  const notifications: Record<string, unknown>[] = [];
  await page.route("**/rpc", async (route) => {
    const { method, params } = route.request().postDataJSON();
    if (method !== "cook.notifySession") return route.continue();
    notifications.push(params);
    return route.fulfill({ json: sessionReachable ? { result: {} } : { error: "The session is not reachable." } });
  });
  await openTriage(page, /VOL-6000/);
  const card = screen(page).getByRole("region", { name: "cts #1234" });
  await card.getByRole("group", { name: "Verdict for reviewer-a on HtmlFilter.java:?" }).getByRole("button", { name: "Take", exact: true }).click();
  await screen(page).getByRole("button", { name: "Send to session" }).click();

  await expect(screen(page)).toContainText("The changes are saved, but the session was not told.");
  await expect(screen(page).getByRole("button", { name: "Send to session" })).toBeDisabled();
  expect(notifications).toHaveLength(1);

  sessionReachable = true;
  await screen(page).getByRole("button", { name: "Tell the session again" }).click();
  await expect(screen(page).getByRole("button", { name: "Tell the session again" })).toHaveCount(0);
  expect(notifications).toHaveLength(2);
});

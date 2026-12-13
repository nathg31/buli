import { expect, type Locator, type Page } from "@playwright/test";

const DAEMON = "http://127.0.0.1:14399";

export async function rpc<T = any>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  const res = await fetch(`${DAEMON}/rpc`, { method: "POST", headers: { "content-type": "application/json", authorization: "Bearer e2e" }, body: JSON.stringify({ method, params }) });
  const body = await res.json();
  if (body.error) throw new Error(`${method}: ${body.error}`);
  return body.result as T;
}

export const fixture = async (): Promise<{ repo: string; work: string }> => (await fetch("http://127.0.0.1:14398/info")).json();
export const restartDaemon = async () => void (await fetch("http://127.0.0.1:14398/restart"));

export const snapshot = () => rpc<any>("snapshot");

/** The stand-in for Sentry: revoke the sign-in on its side, or let it work again. */
export const fakeSentry = async (action: "revoke" | "restore") => void (await fetch(`http://127.0.0.1:14397/control/${action}`));

/**
 * Sign a project in to Sentry the way a person would: Buli hands out the consent address, the
 * browser follows it (the stand-in always agrees) and lands back on the daemon.
 */
export async function connectSentry(projectId: string) {
  const { url } = await rpc<{ url: string }>("integration.connect", { projectId, kind: "sentry" });
  const page = await fetch(url);
  if (!page.ok) throw new Error(`Sentry sign-in failed: ${await page.text()}`);
}

/** Create a project straight through the daemon when a spec only needs it as a starting point. */
export async function seedProject(name: string, spaces: { name: string; kind: "dev" | "general"; icon?: string }[]) {
  const { repo } = await fixture();
  const r = await rpc<{ id: string; firstSpaceId: string }>("project.create", { name, repoPath: repo, spaces });
  const snap = await snapshot();
  const families = snap.families.filter((f: any) => f.projectId === r.id);
  return { projectId: r.id, families, sections: snap.sections.filter((s: any) => families.some((f: any) => f.id === s.familyId)) as any[] };
}

/** Point the UI at a project/space, as the user's last position would. */
export async function openAt(page: Page, ui: Record<string, unknown>) {
  await rpc("settings.set", { key: "ui", value: ui });
  await page.goto("/");
  await expect(page.locator(".sidebar")).toBeVisible();
}

export const composer = (page: Page): Locator => page.getByRole("textbox", { name: "Message" });

export async function send(page: Page, text: string) {
  await composer(page).fill(text);
  await composer(page).press("Enter");
}

/** Wait until Claude's turn is over: the Stop button is gone and Send is back. */
export async function idle(page: Page) {
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toHaveCount(0, { timeout: 20_000 });
  await expect(page.locator(".working")).toHaveCount(0, { timeout: 20_000 });
}

export async function newSession(page: Page, title: string, opts: { local?: boolean; branch?: string } = {}) {
  await page.keyboard.press("ControlOrMeta+n");
  const dlg = page.getByRole("dialog", { name: "New session" });
  await dlg.getByRole("textbox", { name: "Session title" }).fill(title);
  if (opts.local) await dlg.getByText("Current branch", { exact: true }).click();
  if (opts.branch) await dlg.getByRole("textbox", { name: "Branch" }).fill(opts.branch);
  await dlg.getByRole("button", { name: /^Create/ }).click();
  await expect(dlg).toHaveCount(0);
  await expect(page.locator(".crumb.cur")).toHaveText(title);
}

export const toast = (page: Page) => page.locator(".app-toast");

/** Wait (through the daemon) until a session's turn is over. */
export async function settle(sessionId: string, timeout = 20_000) {
  const until = Date.now() + timeout;
  for (;;) {
    const s = (await snapshot()).sessions.find((x: any) => x.id === sessionId);
    if (s && s.status !== "running") return s;
    if (Date.now() > until) throw new Error(`session ${sessionId} is still running`);
    await new Promise((r) => setTimeout(r, 80));
  }
}

export async function seedSession(sectionId: string, title: string, message?: string, extra: Record<string, unknown> = {}) {
  const { id } = await rpc<{ id: string }>("session.create", { sectionId, title, ...extra });
  if (message) {
    await rpc("session.send", { id, text: message });
    await new Promise((r) => setTimeout(r, 150));
  }
  return id;
}

export async function startChildSession(parentId: string, title: string): Promise<string> {
  const res = await fetch(`${DAEMON}/mcp/${parentId}`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: "Bearer e2e" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "start_session", arguments: { title, prompt: "hello" } } }),
  });
  return JSON.parse((await res.json()).result.content[0].text).session_id;
}

/** The session's branch, as its details show it (opened from the title bar when closed). */
export async function sessionBranch(page: Page) {
  const details = page.getByRole("dialog", { name: "Session details" });
  if (!(await details.isVisible())) await page.getByRole("button", { name: "Session details" }).click();
  return details.locator(".branch");
}

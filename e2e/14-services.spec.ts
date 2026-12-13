import { expect, test, type Page } from "@playwright/test";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fixture, openAt, rpc, seedProject, snapshot } from "./helpers";

test.describe.configure({ mode: "serial" });

const BUSY_PORT = 14502;
const API_PORT = 14503;

const springXml = (port: number) => `<component name="ProjectRunConfigurationManager">
  <configuration default="false" name="cts" type="SpringBootApplicationConfigurationType" factoryName="Spring Boot">
    <option name="ACTIVE_PROFILES" value="development" />
    <option name="WORKING_DIRECTORY" value="$PROJECT_DIR$/cts" />
    <envs>
      <env name="SERVER_PORT" value="${port}" />
    </envs>
    <method v="2" />
  </configuration>
</component>
`;

const pythonXml = `<component name="ProjectRunConfigurationManager">
  <configuration default="false" name="api" type="PythonConfigurationType" factoryName="Python">
    <option name="WORKING_DIRECTORY" value="$PROJECT_DIR$/api" />
    <option name="SCRIPT_NAME" value="apps.server" />
    <option name="PARAMETERS" value="--fast" />
    <option name="MODULE_MODE" value="true" />
    <envs>
      <env name="SERVER_PORT" value="${API_PORT}" />
    </envs>
    <method v="2" />
  </configuration>
</component>
`;

const jarXml = springXml(14504).replace("SpringBootApplicationConfigurationType", "JarApplication").replace('name="cts"', 'name="worker"');

let projectId = "";
let spaceId = "";
let modulesBefore: Record<string, boolean> = {};
let busyServer: net.Server | undefined;

test.beforeAll(async () => {
  const { work } = await fixture();
  const folder = path.join(work, "services-space");
  const ticket = path.join(folder, "VOL-9001");
  fs.mkdirSync(path.join(folder, ".wt"), { recursive: true });
  fs.writeFileSync(path.join(folder, ".wt/slots.json"), "{}");
  fs.mkdirSync(path.join(ticket, ".idea/runConfigurations"), { recursive: true });
  fs.writeFileSync(path.join(ticket, ".slot.env"), "SLOT=4\nREDIS_DB=5\n");
  fs.writeFileSync(path.join(ticket, ".idea/runConfigurations/cts.Application.xml"), springXml(BUSY_PORT));
  fs.writeFileSync(path.join(ticket, ".idea/runConfigurations/api.server.xml"), pythonXml);
  fs.writeFileSync(path.join(ticket, ".idea/runConfigurations/worker.jar.xml"), jarXml);
  fs.mkdirSync(path.join(ticket, "api/.venv/bin"), { recursive: true });
  fs.writeFileSync(path.join(ticket, "api/.venv/bin/python"), '#!/bin/sh\necho "api is up with $*"\nsleep 300\n', { mode: 0o755 });

  const project = await seedProject("Services demo", [{ name: "Repo", kind: "dev" }]);
  projectId = project.projectId;
  spaceId = (await rpc<{ id: string }>("space.create", { projectId, name: "Tickets", kind: "general", repoPath: folder })).id;
  modulesBefore = (await snapshot()).settings.modules;
  await rpc("settings.set", { key: "modules", value: { ...modulesBefore, services: true } });
});

test.afterAll(async () => {
  busyServer?.close();
  await rpc("settings.set", { key: "modules", value: modulesBefore });
});

const at = (page: Page) => openAt(page, { projectId, familyByProject: { [projectId]: spaceId }, mode: "services" });
const screen = (page: Page) => page.getByRole("region", { name: "Services" });
const ticket = (page: Page) => screen(page).getByRole("group", { name: "VOL-9001" });
const row = (page: Page, service: string) => ticket(page).locator(`[data-service="${service}"]`);

test("Services: the ticket folder is listed with its slot, its ports and what each service is doing", async ({ page }) => {
  await at(page);
  await expect(ticket(page)).toContainText("Slot 4 · Redis DB 5");
  await expect(ticket(page)).toContainText("api 14503 · cts 14502");
  await expect(row(page, "cts")).toContainText("Stopped");
  await expect(row(page, "api")).toContainText("Stopped");
  await expect(row(page, "worker")).toContainText("Not startable from Buli");
  await expect(row(page, "worker").getByRole("button", { name: "Start worker in VOL-9001" })).toBeDisabled();
});

test("Services: a port already in use shows the service as running elsewhere and refuses to start it", async ({ page }) => {
  busyServer = net.createServer();
  await new Promise<void>((resolve) => busyServer!.listen(BUSY_PORT, "127.0.0.1", resolve));
  await at(page);
  await expect(row(page, "cts")).toContainText("Running elsewhere");
  await expect(row(page, "cts").getByRole("button", { name: "Start cts in VOL-9001" })).toBeDisabled();
  await expect(rpc("services.start", { spaceId, ticket: "VOL-9001", service: "cts" })).rejects.toThrow(`Port ${BUSY_PORT} is already in use`);
  await new Promise((resolve) => busyServer!.close(resolve));
  busyServer = undefined;
  await expect(row(page, "cts")).toContainText("Stopped");
});

test("Services: Start runs the service with its logs, Stop ends it", async ({ page }) => {
  await at(page);
  await row(page, "api").getByRole("button", { name: "Start api in VOL-9001" }).click();
  await expect(row(page, "api")).toContainText("Started by Buli");
  await expect(page.locator(".sv-logs .term-host .xterm-rows")).toContainText("api is up with -m apps.server --fast");
  expect((await snapshot()).envs.some((e: any) => e.resource === `port:${API_PORT}` && e.label === "VOL-9001 · api")).toBe(true);

  await row(page, "api").getByRole("button", { name: "Stop api in VOL-9001" }).click();
  await expect(row(page, "api")).toContainText("Stopped");
  expect((await snapshot()).envs.filter((e: any) => e.resource === `port:${API_PORT}`)).toEqual([]);
});

test("Services: a session working inside the ticket folder shows its slot and ports in its details", async ({ page }) => {
  const section = (await snapshot()).sections.find((s: any) => s.familyId === spaceId);
  await rpc("session.create", { sectionId: section.id, title: "Work on 9001", cwd: "VOL-9001" });
  await openAt(page, { projectId, familyByProject: { [projectId]: spaceId }, mode: "home" });
  await page.locator(".sidebar").getByRole("button", { name: /Work on 9001/ }).click();
  await expect(page.locator(".crumb.cur")).toHaveText("Work on 9001");
  await page.getByRole("button", { name: "Session details" }).click();
  await expect(page.getByRole("button", { name: "Services of VOL-9001" })).toContainText("Slot 4");
  await expect(page.getByRole("button", { name: "Services of VOL-9001" })).toContainText("api 14503 · cts 14502");
  await page.getByRole("button", { name: "Services of VOL-9001" }).click();
  await expect(screen(page)).toBeVisible();
});

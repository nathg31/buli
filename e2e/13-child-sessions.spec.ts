import { expect, test, type Locator } from "@playwright/test";
import { openAt, seedProject, seedSession, startChildSession } from "./helpers";

test("a session started by another is listed indented right under it", async ({ page }) => {
  const { projectId, sections } = await seedProject("Nesting", [{ name: "Work", kind: "general" }]);
  const parent = await seedSession(sections[0].id, "Supervisor");
  await seedSession(sections[0].id, "Other");
  await startChildSession(parent, "Child one");
  await openAt(page, { projectId, mode: "home" });

  const parentRow = page.locator(".nav[data-session='Supervisor']");
  const childRow = parentRow.locator("xpath=following-sibling::*[1]");
  await expect(childRow).toHaveAttribute("data-session", "Child one");
  await expect(childRow).toHaveClass(/nested/);
  await expect(parentRow).not.toHaveClass(/nested/);
  await expect(page.locator(".nav[data-session='Other']")).not.toHaveClass(/nested/);
  const indent = (row: Locator) => row.evaluate((el) => parseFloat(getComputedStyle(el).paddingLeft));
  expect(await indent(childRow)).toBeGreaterThan(await indent(parentRow));
});

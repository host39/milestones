import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(new Date("2026-12-14T12:00:00Z"));
});

test("creates a goal, project, view and task and keeps edits after reload", async ({ page }) => {
  await page.goto("/#/goals");
  await page.getByRole("button", { name: "New Goal" }).click();
  await page.getByLabel("Goal Name").fill("Garden");
  await page.getByRole("button", { name: "Create Goal" }).click();
  await expect(page.getByRole("heading", { name: "Garden", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "New Project" }).click();
  await page.getByLabel("Project Name").fill("Raise Beds");
  await page.getByLabel("Template").selectOption("Kanban");
  await page.getByRole("button", { name: "Create Project" }).click();
  await expect(page.getByRole("link", { name: "Board", exact: true })).toHaveAttribute(
    "aria-current",
    "page"
  );
  await page.getByRole("button", { name: "New Task" }).click();
  await page.getByLabel("Task Name").fill("Cut Timber");
  await page.getByRole("button", { name: "Create Task" }).click();
  const details = page.getByRole("complementary", { name: "Task details" });
  await details.getByLabel("Priority for Cut Timber").selectOption("High");
  await details.getByRole("button", { name: "Close task details" }).click();
  await page.getByRole("button", { name: "New View" }).click();
  await page.getByLabel("View Name").fill("Build Schedule");
  await page.getByRole("dialog", { name: "New View" }).getByLabel("Layout").selectOption("Roadmap");
  await page.getByRole("button", { name: "Create View" }).click();
  await expect(page.getByRole("link", { name: "Build Schedule" })).toHaveAttribute(
    "aria-current",
    "page"
  );
  await page.reload();
  await page.getByRole("link", { name: "Plan", exact: true }).click();
  await expect(page.getByLabel("Priority for Cut Timber")).toHaveValue("High");
  await page.getByRole("button", { name: "Cut Timber", exact: true }).click();
  await details.getByRole("button", { name: "Delete task", exact: true }).click();
  await details.getByRole("button", { name: "Confirm task deletion" }).click();
  await expect(page.getByText("No tasks to show")).toBeVisible();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByRole("button", { name: "Cut Timber", exact: true })).toBeVisible();
});

test("supports the keyboard palette, selection and date editing", async ({ page }) => {
  await page.goto("/#/goals/homelab");
  const selected = page.getByRole("checkbox", { name: "Select project Offsite Backups" });
  await selected.click();
  await expect(selected).toBeChecked();
  await expect(page.getByRole("heading", { name: "1 Project" })).toBeVisible();
  await page.keyboard.press("Control+k");
  const search = page.getByRole("dialog", { name: "Search" });
  await search.getByRole("searchbox").fill("Schedule Nightly");
  await search.getByRole("button", { name: /Schedule Nightly Job/ }).click();
  await expect(page.getByLabel("Task title")).toHaveValue("Schedule Nightly Job");
  await page.keyboard.press("Escape");
  await page.goto("/#/projects/offsite/roadmap");
  await page.getByRole("button", { name: /Edit dates for Schedule Nightly Job/ }).click();
  await page.getByRole("dialog").getByLabel("Due").fill("2026-12-25");
  await page.getByRole("button", { name: "Save Dates" }).click();
  await expect(
    page.getByRole("button", { name: /Edit dates for Schedule Nightly Job.*25 Dec/ })
  ).toBeVisible();
});

test("desktop screens meet automated accessibility checks", async ({ page }) => {
  for (const path of [
    "/",
    "/goals/homelab",
    "/projects/offsite/plan?task=order-drive",
    "/projects/offsite/board",
    "/projects/offsite/roadmap",
  ]) {
    await page.goto(`/#${path}`);
    await expect(page.locator("main")).toBeVisible();
    const results = await new AxeBuilder({ page })
      .withTags(["wcag2a", "wcag2aa", "wcag21aa"])
      .analyze();
    expect(results.violations, path).toEqual([]);
  }
});

test("phone navigation opens the picker, board and task sheet", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  const nav = page.getByRole("navigation", { name: "Mobile navigation" });
  await nav.getByRole("button", { name: "Goals" }).click();
  const picker = page.getByRole("complementary", { name: "Goals and projects" });
  await picker.getByRole("button", { name: "Expand Homelab" }).click();
  await picker.getByRole("link", { name: "Offsite Backups" }).click();
  await page.getByRole("link", { name: "Board", exact: true }).click();
  const column = page.getByRole("region", { name: "Todo", exact: true });
  await column.getByRole("button", { name: /Test Restore from Offsite Copy/ }).click();
  await expect(page.getByRole("complementary", { name: "Task details" })).toBeVisible();
  const results = await new AxeBuilder({ page })
    .withTags(["wcag2a", "wcag2aa", "wcag21aa"])
    .analyze();
  expect(results.violations).toEqual([]);
});

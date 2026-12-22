import type { Page } from "@playwright/test";

export async function openAssistant(page: Page) {
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await page
    .getByRole("dialog", { name: "Search" })
    .getByRole("button", { name: "Ask AI" })
    .click();
}

export async function openDisplay(page: Page) {
  const menu = page.locator("details.view-options");
  if ((await menu.getAttribute("open")) === null) await menu.locator("summary").click();
}

import { expect } from "@playwright/test";
import type { SessionResponse } from "@rsauth/contracts";
import { setup } from "./fixtures/order";
import { test } from "./fixtures/test";

const owner = "01994860-38b2-7123-8316-78234be12230";
const endpoint = "/web/api/auth/sessions";
const createdAt = "2026-03-25T00:00:00Z";
const timestamps = { createdAt, lastUsedAt: createdAt, expiresAt: "2027-01-01T00:00:00Z" };
const current: SessionResponse = {
  ...timestamps,
  id: "01994860-38b2-7123-8316-78234be12290",
  current: true,
  methods: ["password"],
  assurance: "aal1",
  userAgent: "Phone browser",
};
const laptop = {
  ...current,
  id: "01994860-38b2-7123-8316-78234be12291",
  current: false,
  userAgent: "Laptop browser",
  ip: "192.0.2.10",
};
const tablet = {
  ...current,
  id: "01994860-38b2-7123-8316-78234be12292",
  current: false,
  userAgent: "Tablet browser",
};

test("lists and ends only the chosen sessions from phone-sized Settings", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await setup(page);
  let sessions = [current, laptop, tablet];
  const mutations: string[] = [];
  let unavailable = true;
  await page.route(`**${endpoint}`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("GET");
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    expect(request.headers().authorization).toBeUndefined();
    if (unavailable) {
      unavailable = false;
      return route.fulfill({ status: 503 });
    }
    return route.fulfill({ json: { items: sessions, total: sessions.length } });
  });
  await page.route(`**${endpoint}/${laptop.id}`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("DELETE");
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    mutations.push(laptop.id);
    sessions = sessions.filter(({ id }) => id !== laptop.id);
    return route.fulfill({ status: 204 });
  });
  await page.route(`**${endpoint}/revoke-others`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    mutations.push("others");
    sessions = sessions.filter(({ current }) => current);
    return route.fulfill({ status: 204 });
  });
  await page.goto("/");
  await page.getByRole("button", { name: "Casey Chen menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Active Sessions" }).click();
  const dialog = page.getByRole("dialog", { name: "Active Sessions" });
  await expect(dialog.getByText("Couldn’t load active sessions")).toBeVisible();
  await dialog.getByRole("button", { name: "Retry" }).click();
  const phone = dialog.getByRole("listitem").filter({ hasText: "Phone browser" });
  await expect(phone.getByText("This Device")).toBeVisible();
  await expect(phone.getByRole("button", { name: "End Session" })).toHaveCount(0);
  const row = dialog.getByRole("listitem").filter({ hasText: "Laptop browser" });
  await expect(row.getByText("192.0.2.10")).toBeVisible();
  await row.getByRole("button", { name: "End Session" }).click();
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  expect(mutations).toEqual([]);
  await row.getByRole("button", { name: "End Session" }).click();
  await dialog.getByRole("button", { name: "Confirm End Session", exact: true }).click();
  await expect(row).toHaveCount(0);
  await expect(dialog.getByText("Tablet browser")).toBeVisible();
  await dialog.getByRole("button", { name: "End Other Sessions", exact: true }).click();
  await dialog.getByRole("button", { name: "Confirm End Other Sessions" }).click();
  await expect(dialog.getByRole("listitem")).toHaveCount(1);
  await expect(phone).toBeVisible();
  await expect(dialog.getByText("Other sessions ended.")).toBeVisible();
  expect(mutations).toEqual([laptop.id, "others"]);
  await dialog.getByRole("button", { name: "Back to Settings" }).click();
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
});

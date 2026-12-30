import { expect } from "@playwright/test";
import type { UserResponse } from "@rsauth/contracts";
import { setup, signedInOwner } from "./fixtures/order";
import { test } from "./fixtures/test";

const endpoint = "/web/api/admin/users";
const timestamp = "2026-03-25T00:00:00Z";
const account = {
  createdAt: timestamp,
  updatedAt: timestamp,
  disabled: false,
};
const owner: UserResponse = {
  ...account,
  id: signedInOwner,
  username: "casey",
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
};

test("manages another account after the provider's step-up check", async ({ page }) => {
  await setup(page);
  let member: UserResponse = {
    ...account,
    id: "01994860-38b2-7123-8316-78234be12291",
    username: "gardener",
    displayName: "Gardener",
    role: "user",
    pending: true,
  };
  let needsStepUp = true;
  const changes: string[] = [];
  await page.route(`**${endpoint}**`, (route) => {
    const request = route.request();
    const url = new URL(request.url());
    expect(request.headers()["x-milestones-owner"]).toBe(signedInOwner);
    expect(request.headers().authorization).toBeUndefined();
    if (request.method() === "GET") {
      expect(url.pathname).toBe(endpoint);
      expect(url.searchParams.get("offset")).toBe("0");
      expect(url.searchParams.get("limit")).toBe("25");
      return route.fulfill({ json: { items: [owner, member], total: 2 } });
    }
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    if (request.method() === "POST") {
      expect(url.pathname).toBe(`${endpoint}/${member.id}/approve`);
      expect(request.postData()).toBeNull();
      if (needsStepUp) {
        return route.fulfill({
          status: 401,
          json: { code: "STEP_UP_REQUIRED", error: "Step up" },
        });
      }
      member = { ...member, pending: false };
      changes.push("approve");
    } else {
      expect(request.method()).toBe("PATCH");
      expect(url.pathname).toBe(`${endpoint}/${member.id}`);
      expect(request.postDataJSON()).toEqual({ disabled: !member.disabled });
      member = { ...member, disabled: !member.disabled };
      changes.push(member.disabled ? "disable" : "enable");
    }
    return route.fulfill({ json: { data: member } });
  });
  await page.goto("/");
  await page.getByRole("button", { name: "Casey Chen menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Manage Accounts" }).click();
  const dialog = page.getByRole("dialog", { name: "Manage Accounts" });
  const ownRow = dialog.getByRole("listitem").filter({ hasText: "casey (you)" });
  await expect(ownRow).toBeVisible();
  await expect(ownRow.getByRole("button")).toHaveCount(0);
  const other = dialog.getByRole("listitem").filter({ hasText: "Gardener" });
  const approve = other.getByRole("button", { name: "Approve gardener" });
  const disable = other.getByRole("button", { name: "Disable gardener", exact: true });
  await approve.click();
  await expect(dialog.getByRole("alert")).toContainText("sign in again with your second factor");
  await expect(other.getByText("Awaiting approval")).toBeVisible();
  await expect(dialog.getByText("Updated gardener.")).toHaveCount(0);
  expect(changes).toEqual([]);

  needsStepUp = false;
  await approve.click();
  await expect(other.getByText("Active")).toBeVisible();
  await disable.click();
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  expect(changes).toEqual(["approve"]);
  await disable.click();
  await dialog.getByRole("button", { name: "Confirm Disable" }).click();
  await expect(other.getByText("Disabled", { exact: true })).toBeVisible();
  await other.getByRole("button", { name: "Re-enable gardener" }).click();
  await expect(other.getByText("Active")).toBeVisible();
  await expect(dialog.getByText("Updated gardener.")).toBeVisible();
  expect(changes).toEqual(["approve", "disable", "enable"]);
  await dialog.getByRole("button", { name: "Back to Settings" }).click();
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
});

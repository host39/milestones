import { expect, test } from "@playwright/test";

test("password-only deployment leaves mail recovery unavailable", async ({ page }) => {
  const setup = page.waitForResponse("**/web/api/auth/setup");
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
  const response = await setup;
  expect((await response.json()).data).toMatchObject({
    methods: ["password"],
    passwordRecovery: false,
    administratorPasswordEnrollment: true,
  });
  await expect(page.getByRole("link", { name: "Forgot password?" })).toHaveCount(0);
  await expect(
    page.getByText(/Your administrator may be able to issue an enrollment link/)
  ).toBeVisible();

  await page.goto("/auth/recover");
  await expect(page.getByRole("heading", { name: "Recovery Unavailable" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Send Recovery Email" })).toHaveCount(0);
  const status = await page.evaluate(async () => {
    const response = await fetch("/web/api/auth/password/forgot", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Milestones-CSRF": "1" },
      body: JSON.stringify({ email: "recovery@example.test" }),
    });
    return response.status;
  });
  expect(status).toBe(404);
});

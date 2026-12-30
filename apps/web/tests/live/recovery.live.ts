import { randomUUID } from "node:crypto";
import { expect, type Page, test } from "@playwright/test";

const origin = process.env.MILESTONES_RECOVERY_ORIGIN;
const mailbox = process.env.MILESTONES_RECOVERY_MAILBOX;
const setupToken = process.env.MILESTONES_RECOVERY_SETUP;
if (!origin || !mailbox || !setupToken) {
  throw new Error("Start the recovery fixture with scripts/check-recovery.sh");
}
const recoveryPath = "/auth/recover";
const email = "recovery@example.test";
const username = "recoverytester";
const goal = "Recovery verification garden";

type MailSummary = { ID: string; To: { Address: string }[] };

async function nextMail(seen: Set<string>) {
  let message: MailSummary | undefined;
  await expect
    .poll(
      async () => {
        const inbox = await fetch(`${mailbox}/api/v1/messages`);
        if (!inbox.ok) return false;
        const { messages }: { messages: MailSummary[] } = await inbox.json();
        message = messages.find(
          ({ ID, To }) => !seen.has(ID) && To.some((to) => to.Address === email)
        );
        return Boolean(message);
      },
      { timeout: 10_000 }
    )
    .toBe(true);
  if (!message) throw new Error("Missing fixture mail");
  seen.add(message.ID);
  const response = await fetch(`${mailbox}/api/v1/message/${message.ID}`);
  if (!response.ok) throw new Error("Could not read fixture mail");
  const { Text }: { Text: string } = await response.json();
  const lines = Text.split(/\r?\n/).map((line) => line.trim());
  const code = lines.find((line) => /^[0-9A-Z]{4}(?:-[0-9A-Z]{4}){2}$/.test(line));
  if (!code) throw new Error("Missing code in fixture mail");
  return { code, link: lines.find((line) => line.startsWith(`${origin}${recoveryPath}#`)) };
}

async function verifyAddress(page: Page, password: string, seen: Set<string>) {
  await page.getByRole("button", { name: "Recovery Tester menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Recovery Email", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Recovery Email" });
  await form.getByLabel("Email Address").fill(email);
  await form.getByRole("button", { name: "Send Verification Code" }).click();
  await form.getByLabel("Current Password").fill(password);
  await form.getByRole("button", { name: "Send Verification Code" }).click();
  const mail = await nextMail(seen);
  await form.getByLabel("Email Verification Code").fill(mail.code);
  await form.getByRole("button", { name: "Verify Email" }).click();
  await expect(form.getByRole("status")).toContainText(`${email} is verified`);
}

async function signIn(page: Page, password: string) {
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Sign In", exact: true }).click();
}

function sessionStatus(page: Page) {
  return page.evaluate(async () => (await fetch("/web/api/auth/me", { cache: "no-store" })).status);
}

async function requestRecovery(page: Page) {
  await page.goto("/");
  await page.getByRole("link", { name: "Forgot password?" }).click();
  await page.getByLabel("Email Address").fill(email);
  await page.getByRole("button", { name: "Send Recovery Email" }).click();
  await expect(page.getByRole("heading", { name: "Check Your Email" })).toBeVisible();
}

test("recovers by mailed code and clean link, revokes old sessions and reopens encrypted records", async ({
  browser,
  page,
}) => {
  let password = randomUUID();
  await page.goto("/");
  await page.getByLabel("Display name").fill("Recovery Tester");
  await page.getByLabel("Setup token").fill(setupToken);
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Create Administrator Account" }).click();
  await expect(page.getByRole("button", { name: "Recovery Tester menu" })).toBeVisible();

  const seen = new Set<string>();
  await verifyAddress(page, password, seen);
  await page.goto("/#/goals");
  await page.getByRole("button", { name: "New Goal" }).click();
  await page.getByLabel("Goal Name").fill(goal);
  const saved = page.waitForResponse(
    (response) =>
      new URL(response.url()).pathname === "/web/api/v1/sealed/changes" &&
      response.request().method() === "POST"
  );
  await page.getByRole("button", { name: "Create Goal" }).click();
  const response = await saved;
  expect(response.ok()).toBe(true);
  expect(response.request().postData()?.includes(goal)).toBe(false);
  await expect(page.getByRole("heading", { name: goal })).toBeVisible();
  const goalUrl = page.url();

  expect(await sessionStatus(page)).toBe(200);
  let current = page;
  for (const proof of ["code", "link"]) {
    await test.step(`reset with mailed ${proof}`, async () => {
      const requester = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
      await requestRecovery(requester);
      const mail = await nextMail(seen);
      let recovering = requester;
      if (proof === "link") {
        if (!mail.link) throw new Error("Missing recovery link in fixture mail");
        recovering = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
        await requester.close();
        let resetRequests = 0;
        recovering.on("request", (request) => {
          if (new URL(request.url()).pathname === "/web/api/auth/password/reset") resetRequests++;
        });
        await recovering.goto(mail.link);
        expect(recovering.url() === `${origin}${recoveryPath}`).toBe(true);
        await expect(
          recovering.getByRole("heading", { name: "Continue Password Recovery" })
        ).toBeVisible();
        expect(resetRequests).toBe(0);
      } else {
        await recovering.getByLabel("Recovery Code").fill(mail.code);
      }
      await recovering.getByRole("button", { name: "Continue" }).click();
      await expect(
        recovering.getByRole("heading", { name: "Choose a New Password" })
      ).toBeVisible();
      const replacement = randomUUID();
      await recovering.getByLabel("New Password", { exact: true }).fill(replacement);
      await recovering.getByLabel("Confirm New Password").fill(replacement);
      await recovering.getByRole("button", { name: "Set Password" }).click();
      await expect(recovering.getByRole("heading", { name: "Password Updated" })).toBeVisible();
      expect(await sessionStatus(current)).toBe(401);
      expect(await sessionStatus(recovering)).toBe(401);
      await recovering.getByRole("link", { name: "Sign In", exact: true }).click();
      await signIn(recovering, password);
      await expect(recovering.getByRole("alert")).toContainText("Check your username and password");
      await signIn(recovering, replacement);
      await expect(recovering.getByRole("button", { name: "Recovery Tester menu" })).toBeVisible();
      expect(await sessionStatus(recovering)).toBe(200);
      await recovering.goto(goalUrl);
      await expect(recovering.getByRole("heading", { name: goal })).toBeVisible();
      password = replacement;
      await current.close();
      current = recovering;
    });
  }
  await current.close();
});

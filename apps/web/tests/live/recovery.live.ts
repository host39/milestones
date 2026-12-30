import { randomUUID } from "node:crypto";
import { setTimeout as wait } from "node:timers/promises";
import { type Browser, expect, type Page, test } from "@playwright/test";
import type { EnrollmentResponse, InviteUserRequest } from "@rsauth/contracts";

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

async function signIn(page: Page, password: string, account = username) {
  await page.getByLabel("Username").fill(account);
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

async function openRecoveryLink(page: Page, link: string) {
  await page.goto(link);
  await expect(page.getByRole("heading", { name: "Continue Password Recovery" })).toBeVisible();
  expect(page.url() === `${origin}${recoveryPath}`).toBe(true);
}

async function typeRecoveryLink(page: Page, link: string) {
  let authRequests = 0;
  page.on("request", (request) => {
    if (new URL(request.url()).pathname.startsWith("/web/api/auth/")) authRequests++;
  });
  const chromium = await page.context().newCDPSession(page);
  const navigation = await chromium.send("Page.navigate", { url: link, transitionType: "typed" });
  expect(navigation.loaderId).toBeUndefined();
  await expect(page.getByRole("heading", { name: "Continue Password Recovery" })).toBeVisible();
  expect(page.url() === `${origin}${recoveryPath}`).toBe(true);
  expect(authRequests).toBe(0);
  await chromium.detach();
}

async function interruptRecoveryLink(page: Page, previousSession: Page, link: string) {
  let resetRequests = 0;
  page.on("request", (request) => {
    if (new URL(request.url()).pathname === "/web/api/auth/password/reset") resetRequests++;
  });
  await openRecoveryLink(page, link);
  await page.reload();
  await expect(page.getByRole("heading", { name: "Recover Your Password" })).toBeVisible();
  expect(resetRequests).toBe(0);
  expect(await sessionStatus(previousSession)).toBe(200);
}

async function rejectSpentLink(page: Page, link: string) {
  await page.goto("/");
  await openRecoveryLink(page, link);
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("alert")).toContainText("Request a new email and try again");
  await expect(page.getByRole("heading", { name: "Choose a New Password" })).toHaveCount(0);
  expect(await sessionStatus(page)).toBe(401);
  await page.close();
}

async function unlockPrivateGoal(page: Page, key: string) {
  await expect(page.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible();
  await expect(page.getByRole("heading", { name: goal })).toHaveCount(0);
  expect(await sessionStatus(page)).toBe(200);
  await expect(page.getByLabel("Sign-in Password", { exact: true })).toHaveCount(0);
  const recoveryKey = page.getByLabel("Recovery Key", { exact: true });
  await expect(recoveryKey).toBeVisible();
  await recoveryKey.fill(key);
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
}

async function turnOffServerAccess(page: Page, password: string) {
  await page.getByRole("button", { name: "Recovery Tester menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Encryption", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Data Encryption" });
  const enable = dialog.getByRole("button", { name: "Enable end-to-end encryption" });
  await enable.click();
  await dialog.getByLabel("Sign-in Password", { exact: true }).fill(password);
  await dialog.getByRole("button", { name: "Next" }).click();
  const key = (await dialog.locator("output").innerText()).trim();
  await dialog.getByLabel("Last 4 Characters of Your Recovery Key").fill(key.slice(-4));
  await enable.click();
  await expect(dialog.getByText("End-to-end encryption is enabled.")).toBeVisible({
    timeout: 30_000,
  });
  return key;
}

async function completeReset(
  page: Page,
  previous: Page,
  password: string,
  goalUrl: string,
  key?: string
) {
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("heading", { name: "Choose a New Password" })).toBeVisible();
  const replacement = randomUUID();
  await page.getByLabel("New Password", { exact: true }).fill(replacement);
  await page.getByLabel("Confirm New Password").fill(replacement);
  await page.getByRole("button", { name: "Set Password" }).click();
  await expect(page.getByRole("heading", { name: "Password Updated" })).toBeVisible();
  if (key) {
    await expect(page.getByText(/Encrypted data requires an existing unlock method/)).toBeVisible();
  }
  expect(await sessionStatus(previous)).toBe(401);
  expect(await sessionStatus(page)).toBe(401);
  await page.getByRole("link", { name: "Sign In", exact: true }).click();
  await signIn(page, password);
  await expect(page.getByRole("alert")).toContainText("Check your username and password");
  await signIn(page, replacement);
  if (key) await unlockPrivateGoal(page, key);
  await expect(page.getByRole("button", { name: "Recovery Tester menu" })).toBeVisible();
  expect(await sessionStatus(page)).toBe(200);
  await page.goto(goalUrl);
  await expect(page.getByRole("heading", { name: goal })).toBeVisible();
  return replacement;
}

async function createEncryptedGoal(page: Page, title: string) {
  await page.goto("/#/goals");
  await page.getByRole("button", { name: "New Goal" }).click();
  await page.getByLabel("Goal Name").fill(title);
  const saved = page.waitForResponse(
    (response) =>
      new URL(response.url()).pathname === "/web/api/v1/sealed/changes" &&
      response.request().method() === "POST"
  );
  await page.getByRole("button", { name: "Create Goal" }).click();
  const response = await saved;
  expect(response.ok()).toBe(true);
  expect(response.request().postData()?.includes(title)).toBe(false);
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  return page.url();
}

async function adminPost(caller: Page, path: string, data?: object) {
  const session = (await caller.context().cookies(origin)).find(
    ({ name }) => name === "__Host-milestones"
  );
  if (!session) throw new Error("Missing fixture API session");
  return caller.request
    .post(`/api${path}`, {
      data,
      headers: { Authorization: `Bearer ${session.value}` },
      ignoreHTTPSErrors: true,
      maxRedirects: 0,
    })
    .catch(() => {
      throw new Error("Could not reach the fixture administrator API");
    });
}

async function enrollment(response: Awaited<ReturnType<typeof adminPost>>, status: number) {
  expect(response.status()).toBe(status);
  const { data }: { data?: EnrollmentResponse } = await response.json();
  if (!data?.user || typeof data.enrollment !== "string" || !data.enrollment) {
    throw new Error("Invalid fixture enrollment response");
  }
  return data;
}

async function completeAdministratorEnrollment(page: Page, token: string, password: string) {
  const address = new URL("/auth/enroll", origin);
  address.hash = new URLSearchParams({ token }).toString();
  await page.goto(address.toString()).catch(() => {
    throw new Error("Could not open the fixture enrollment link");
  });
  await expect(page.getByRole("heading", { name: "Choose a New Password" })).toBeVisible();
  expect(page.url() === `${origin}/auth/enroll`).toBe(true);
  await page.getByLabel("New Password", { exact: true }).fill(password);
  await page.getByLabel("Confirm New Password").fill(password);
  await page.getByRole("button", { name: "Set Password" }).click();
  await expect(page.getByRole("heading", { name: "Password Updated" })).toBeVisible();
  expect(await sessionStatus(page)).toBe(401);
  await page.getByRole("link", { name: "Sign In", exact: true }).click();
}

async function administratorRecovery(browser: Browser, admin: Page) {
  const account = "enrolledmember";
  const displayName = "Enrolled Member";
  const title = "Administrator recovery garden";
  const first = await enrollment(
    await adminPost(admin, "/admin/users/invite", {
      username: account,
      displayName,
      role: "user",
    } satisfies InviteUserRequest),
    201
  );
  expect(first.user.role).toBe("user");

  const member = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
  const password = randomUUID();
  await completeAdministratorEnrollment(member, first.enrollment, password);
  await signIn(member, password, account);
  await expect(member.getByRole("button", { name: `${displayName} menu` })).toBeVisible();
  const goalUrl = await createEncryptedGoal(member, title);
  const endpoint = `/admin/users/${encodeURIComponent(first.user.id)}/enroll`;
  expect((await adminPost(member, endpoint)).status()).toBe(403);
  expect(await sessionStatus(member)).toBe(200);

  const replacement = await enrollment(await adminPost(admin, endpoint), 200);
  expect(replacement.user.id).toBe(first.user.id);
  expect(await sessionStatus(member)).toBe(401);
  expect(await sessionStatus(admin)).toBe(200);

  const fresh = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
  const newPassword = randomUUID();
  await completeAdministratorEnrollment(fresh, replacement.enrollment, newPassword);
  await signIn(fresh, password, account);
  await expect(fresh.getByRole("alert")).toContainText("Check your username and password");
  await signIn(fresh, newPassword, account);
  await expect(fresh.getByRole("button", { name: `${displayName} menu` })).toBeVisible();
  await fresh.goto(goalUrl);
  await expect(fresh.getByRole("heading", { name: title })).toBeVisible();
  await member.close();
  await fresh.close();
}

async function registerAdministrator(page: Page, password: string, token: string) {
  await page.goto("/");
  await page.getByLabel("Display name").fill("Recovery Tester");
  await page.getByLabel("Setup token").fill(token);
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Create Administrator Account" }).click();
  await expect(page.getByRole("button", { name: "Recovery Tester menu" })).toBeVisible();
}

test("recovers by mailed code and clean link, revokes old sessions and reopens encrypted records", async ({
  browser,
  page,
}) => {
  const password = randomUUID();
  await registerAdministrator(page, password, setupToken);
  await test.step("reset a member through the administrator enrollment route", () =>
    administratorRecovery(browser, page));

  const seen = new Set<string>();
  await verifyAddress(page, password, seen);
  const goalUrl = await createEncryptedGoal(page, goal);

  expect(await sessionStatus(page)).toBe(200);
  const codePage = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
  const changedPassword = await test.step("reset with a mailed code", async () => {
    await requestRecovery(codePage);
    const { code } = await nextMail(seen);
    await codePage.getByLabel("Recovery Code").fill(code);
    return completeReset(codePage, page, password, goalUrl);
  });

  await test.step("reset a device-only account with a clean link", async () => {
    const key = await turnOffServerAccess(codePage, changedPassword);
    const requester = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
    await requestRecovery(requester);
    const { link } = await nextMail(seen);
    if (!link) throw new Error("Missing recovery link in fixture mail");
    await typeRecoveryLink(requester, link);
    await requester.close();

    const interrupted = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
    await interruptRecoveryLink(interrupted, codePage, link);

    const recovering = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
    await openRecoveryLink(recovering, link);
    await completeReset(recovering, codePage, changedPassword, goalUrl, key);
    await rejectSpentLink(interrupted, link);
    await recovering.close();
  });
  await codePage.close();
});

async function checkRecoveryReceipt(page: Page) {
  const receipt = page.waitForResponse("**/web/api/auth/password/forgot");
  await requestRecovery(page);
  const response = await receipt;
  expect(response.status()).toBe(202);
  expect(await response.json()).toEqual({
    data: { expiresInSecs: 60, request: expect.any(String) },
  });
}

async function mailboxCount() {
  const response = await fetch(`${mailbox}/api/v1/messages`);
  if (!response.ok) throw new Error("Could not list fixture mail");
  const { messages }: { messages: MailSummary[] } = await response.json();
  return messages.filter(({ To }) => To.some((to) => to.Address === email)).length;
}

test("expired recovery and mailbox limits preserve existing account access @mail-policy", async ({
  browser,
  page,
}) => {
  test.setTimeout(130_000);
  const password = randomUUID();
  await registerAdministrator(page, password, setupToken);
  const seen = new Set<string>();
  await verifyAddress(page, password, seen);
  const goalUrl = await createEncryptedGoal(page, goal);

  const requester = await browser.newPage({ baseURL: origin, serviceWorkers: "block" });
  await checkRecoveryReceipt(requester);
  const { link } = await nextMail(seen);
  if (!link) throw new Error("Missing fixture recovery link");
  const elapsed = wait(65_000);
  await checkRecoveryReceipt(requester);
  await checkRecoveryReceipt(requester);
  await elapsed;
  expect(await mailboxCount()).toBe(2);

  await requester.goto("/");
  await openRecoveryLink(requester, link);
  let enrollmentRequests = 0;
  requester.on("request", (request) => {
    if (new URL(request.url()).pathname.includes("/opaque/enroll/")) enrollmentRequests++;
  });
  const reset = requester.waitForResponse("**/web/api/auth/password/reset");
  await requester.getByRole("button", { name: "Continue" }).click();
  const denied = await reset;
  expect(denied.status()).toBe(401);
  expect((await denied.json()).code).toBe("INVALID_CODE");
  await expect(requester.getByRole("alert")).toContainText("Request a new email and try again");
  await expect(requester.getByRole("heading", { name: "Choose a New Password" })).toHaveCount(0);
  expect(enrollmentRequests).toBe(0);
  expect(await sessionStatus(page)).toBe(200);
  await page.goto(goalUrl);
  await expect(page.getByRole("heading", { name: goal })).toBeVisible();
  await requester.goto("/");
  await signIn(requester, password);
  await expect(requester.getByRole("button", { name: "Recovery Tester menu" })).toBeVisible();
  await requester.goto(goalUrl);
  await expect(requester.getByRole("heading", { name: goal })).toBeVisible();
  await requester.close();
});

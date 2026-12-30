import { createHash } from "node:crypto";
import { expect, type Page, test } from "@playwright/test";
import { ready, server } from "@serenity-kit/opaque";

const api = "**/web/api/auth";
const recovery = "/auth/recover";
const enrollmentPath = "/auth/enroll";
const email = "casey@example.test";
const otherEmail = "unknown@example.test";
const token = "fixture-link-token";
const enrollment = "fixture-enrollment";
const now = "2026-03-25T00:00:00Z";
const account = {
  id: "01994860-38b2-7123-8316-78234be12231",
  username: "casey",
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
  disabled: false,
  createdAt: now,
  updatedAt: now,
};

async function setup(page: Page, options = {}) {
  await page.route(`${api}/setup`, (route) =>
    route.fulfill({
      json: {
        data: {
          needsSetup: false,
          methods: ["password", "email"],
          registration: "off",
          passwordMinLength: 20,
          passwordRecovery: true,
          administratorPasswordEnrollment: true,
          administratorMfaReset: false,
          emailCaptcha: false,
          endToEndByDefault: false,
          accessTokenChoice: false,
          ...options,
        },
      },
    })
  );
  await page.route(`${api}/me`, (route) => route.fulfill({ status: 401 }));
}

function boundCode(origin: string, code: string) {
  const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  const digest = createHash("sha256").update(`${origin}\n${code}`).digest().subarray(0, 4);
  return `${code.slice(0, 4)}-${code.slice(4)}-${[...digest].map((byte) => alphabet[byte & 31]).join("")}`;
}

test("requests recovery neutrally and rejects a code for another server before sending it", async ({
  page,
}) => {
  await setup(page);
  await page.addInitScript((email) => {
    localStorage.setItem(
      `milestones.email-device:${location.origin}:${email}`,
      JSON.stringify({ data: { device: "known-email-device", expiresAt: "2099-12-31T23:59:59Z" } })
    );
  }, email);
  const receipts: string[] = [];
  let resets = 0;
  await page.route(`${api}/password/forgot`, (route) => {
    expect(route.request().headers()["x-milestones-csrf"]).toBe("1");
    const received = route.request().postDataJSON();
    expect(received).toEqual(
      received.email === email ? { email, device: "known-email-device" } : { email: otherEmail }
    );
    receipts.push(received.email);
    return route.fulfill({
      status: 202,
      json: { data: { expiresInSecs: 600, request: "fixture-request" } },
    });
  });
  await page.route(`${api}/password/reset`, (route) => {
    expect(route.request().postDataJSON()).toEqual({
      email,
      code: "23456789",
      request: "fixture-request",
    });
    resets++;
    return route.fulfill({
      status: 403,
      json: { error: "Recovery forbidden", code: "FORBIDDEN" },
    });
  });
  await page.goto("/");
  await page.getByRole("link", { name: "Forgot password?" }).click();
  for (const address of [otherEmail, email]) {
    await page.getByLabel("Email Address").fill(address);
    await page.getByRole("button", { name: "Send Recovery Email" }).click();
    await expect(page.getByRole("heading", { name: "Check Your Email" })).toBeFocused();
    await expect(page.getByText("If the address is eligible", { exact: false })).toBeVisible();
    if (address !== email) await page.getByRole("button", { name: "Use Another Address" }).click();
  }
  expect(receipts).toEqual([otherEmail, email]);
  await page
    .getByLabel("Recovery Code")
    .fill(boundCode("https://elsewhere.example.test", "23456789"));
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("alert")).toContainText("That code didn’t work");
  expect(resets).toBe(0);
  await page.getByLabel("Recovery Code").fill(boundCode(new URL(page.url()).origin, "23456789"));
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("heading", { name: "Recovery Unavailable" })).toBeVisible();
  expect(resets).toBe(1);
});

test("sends a bundled CAPTCHA answer when recovery requires one", async ({ page }) => {
  await setup(page, { emailCaptcha: true });
  const challenge = {
    parameters: {
      algorithm: "PBKDF2/SHA-256",
      cost: 5000,
      expiresAt: Math.floor(Date.now() / 1000) + 600,
      keyLength: 32,
      keyPrefix: "00",
      nonce: "56e66766314a962a2edc90f0d7df9860",
      salt: "feffab6fe096dce5752d907aee94b222",
    },
    signature: "1".repeat(64),
  };
  let challenges = 0;
  await page.route(`${api}/email/captcha`, (route) => {
    expect(route.request().method()).toBe("GET");
    challenges++;
    return route.fulfill({ json: challenge });
  });
  await page.route(`${api}/password/forgot`, (route) => {
    expect(challenges).toBe(1);
    const input = route.request().postDataJSON();
    expect(input.email).toBe(email);
    expect(JSON.parse(Buffer.from(input.captcha, "base64").toString("utf8")).challenge).toEqual(
      challenge
    );
    return route.fulfill({
      status: 202,
      json: { data: { expiresInSecs: 600, request: "captcha-request" } },
    });
  });
  await page.goto(recovery);
  await page.getByLabel("Email Address").fill(email);
  await page.getByRole("button", { name: "Send Recovery Email" }).click();
  await expect(page.getByRole("heading", { name: "Check Your Email" })).toBeVisible();
});

for (const proof of ["email link", "email code", "administrator link"]) {
  test(`completes OPAQUE enrollment from a clean ${proof}`, async ({ page }) => {
    const administrator = proof === "administrator link";
    const byCode = proof === "email code";
    await setup(page);
    await ready;
    const serverSetup = server.createSetup();
    let resetCalls = 0;
    let registrations = 0;
    const enrollmentPaths: string[] = [];
    page.on("request", (request) => {
      const path = new URL(request.url()).pathname;
      if (path.includes("/opaque/enroll/")) enrollmentPaths.push(path);
    });
    const password = "a local replacement password";
    await page.route(`${api}/password/forgot`, (route) =>
      route.fulfill({
        status: 202,
        json: { data: { expiresInSecs: 600, request: "fixture-request" } },
      })
    );
    await page.route(`${api}/password/reset`, (route) => {
      resetCalls++;
      expect(route.request().postDataJSON()).toEqual(
        byCode ? { email, code: "23456789", request: "fixture-request" } : { token }
      );
      if (resetCalls > 1)
        return route.fulfill({ status: 401, json: { error: "Proof used", code: "INVALID_CODE" } });
      return route.fulfill({
        json: {
          data: {
            user: account,
            enrollment,
            expiresAt: now,
            contentNeedsKey: true,
            passkeysEnded: 1,
            signInEmail: email,
          },
        },
      });
    });
    await page.route(`${api}/opaque/enroll/start`, (route) => {
      const request = route.request();
      expect(request.url()).not.toContain(token);
      expect(request.postData()).not.toContain(password);
      const { enrollment: proof, registrationRequest } = request.postDataJSON();
      expect(proof).toBe(enrollment);
      const reply = server.createRegistrationResponse({
        serverSetup,
        userIdentifier: "fixture-account",
        registrationRequest,
      });
      return route.fulfill({
        json: {
          data: {
            ...reply,
            registration: "fixture-registration",
            username: account.username,
            expiresAt: now,
          },
        },
      });
    });
    await page.route(`${api}/opaque/enroll/finish`, (route) => {
      expect(route.request().postData()).not.toContain(password);
      expect(route.request().postDataJSON()).toEqual({
        registration: "fixture-registration",
        registrationRecord: expect.any(String),
      });
      registrations++;
      return route.fulfill({ json: { data: { contentNeedsKey: true, passkeysEnded: 0 } } });
    });
    const path = administrator ? enrollmentPath : recovery;
    await page.goto(byCode ? path : `${path}#token=${administrator ? enrollment : token}`);
    await expect(page).toHaveURL(new RegExp(`${path}$`));
    if (byCode) {
      await page.getByLabel("Email Address").fill(email);
      await page.getByRole("button", { name: "Send Recovery Email" }).click();
      await page
        .getByLabel("Recovery Code")
        .fill(boundCode(new URL(page.url()).origin, "23456789"));
      await page.getByRole("button", { name: "Continue" }).click();
    } else if (!administrator) {
      await expect(page.getByRole("heading", { name: "Continue Password Recovery" })).toBeFocused();
      expect(resetCalls).toBe(0);
      await page.getByRole("button", { name: "Continue" }).click();
    }
    await expect(page.getByRole("heading", { name: "Choose a New Password" })).toBeFocused();
    if (!administrator) {
      await expect(
        page.getByText(`This verified email still has account access: ${email}.`, { exact: false })
      ).toBeVisible();
      await expect(page.getByText(/1 sign-in passkey was removed/)).toBeVisible();
    }
    await page.getByLabel("New Password", { exact: true }).fill(password);
    await page.getByLabel("Confirm New Password").fill(password);
    await page.getByRole("button", { name: "Set Password" }).click();
    await expect
      .poll(() => enrollmentPaths)
      .toEqual(["/web/api/auth/opaque/enroll/start", "/web/api/auth/opaque/enroll/finish"]);
    await expect(page.getByRole("heading", { name: "Password Updated" })).toBeVisible();
    await expect(page.getByText(/Encrypted data requires an existing unlock method/)).toBeVisible();
    expect(registrations).toBe(1);
    expect(resetCalls).toBe(administrator ? 0 : 1);
    await page.getByRole("link", { name: "Sign In", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
    if (proof === "email link") {
      await page.goto(`${path}#token=${token}`);
      await page.getByRole("button", { name: "Continue" }).click();
      await expect(page.getByRole("alert")).toContainText("Request a new email");
      expect(registrations).toBe(1);
    }
  });
}

test("disabled email recovery offers only advertised assistance", async ({ page }) => {
  await setup(page, { methods: ["password", "email", "passkey"], passwordRecovery: false });
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Forgot password?" })).toHaveCount(0);
  await expect(
    page.getByText("Your administrator may be able to issue an enrollment link", { exact: false })
  ).toBeVisible();
  await page.goto(recovery);
  await expect(page.getByRole("heading", { name: "Recovery Unavailable" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Send Recovery Email" })).toHaveCount(0);
  await expect(page.getByText(/request a new sign-in code/)).toHaveCount(0);
  await expect(page.getByText(/another registered passkey/)).toHaveCount(0);
});

test("same-tab recovery aborts the pending request and still requires confirmation", async ({
  page,
}) => {
  await setup(page);
  let release: () => void = () => undefined;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(`${api}/password/forgot`, async (route) => {
    await held;
    await route.abort().catch(() => undefined);
  });
  const authRequests: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (path.startsWith("/web/api/auth/")) authRequests.push(path);
  });
  try {
    await page.goto(recovery);
    await page.getByLabel("Email Address").fill(email);
    authRequests.length = 0;
    const started = page.waitForRequest(`${api}/password/forgot`);
    await page.getByRole("button", { name: "Send Recovery Email" }).click();
    await started;
    const aborted = page.waitForEvent("requestfailed", {
      predicate: (request) => new URL(request.url()).pathname === "/web/api/auth/password/forgot",
      timeout: 5000,
    });
    await page.evaluate((value) => {
      location.hash = `token=${value}`;
    }, token);
    expect((await aborted).failure()?.errorText).toBe("net::ERR_ABORTED");
    await expect(page).toHaveURL(new RegExp(`${recovery}$`));
    await expect(page.getByRole("heading", { name: "Continue Password Recovery" })).toBeFocused();
    expect(authRequests).toEqual(["/web/api/auth/password/forgot"]);

    await page.evaluate((value) => {
      location.hash = `token=${value}&token=duplicate`;
    }, token);
    await expect(page.getByRole("heading", { name: "Link Unavailable" })).toBeFocused();
    await expect(page).toHaveURL(new RegExp(`${recovery}$`));
    expect(authRequests).toEqual(["/web/api/auth/password/forgot"]);
  } finally {
    release();
  }
});

test("same-tab administrator links reuse enrollment without starting a request", async ({
  page,
}) => {
  await setup(page);
  await page.goto(enrollmentPath);
  await expect(page.getByRole("heading", { name: "Recovery Unavailable" })).toBeVisible();
  const authRequests: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (path.startsWith("/web/api/auth/")) authRequests.push(path);
  });
  await page.evaluate((value) => {
    location.hash = `token=${value}`;
  }, enrollment);
  await expect(page.getByRole("heading", { name: "Choose a New Password" })).toBeFocused();
  await expect(page).toHaveURL(new RegExp(`${enrollmentPath}$`));
  expect(authRequests).toEqual([]);
});

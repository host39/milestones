import { createHash } from "node:crypto";
import { expect } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";
import { openPlanning, setup, signedInOwner } from "./fixtures/order";
import { bound } from "./fixtures/server";
import { test } from "./fixtures/test";

test("verifies a recovery address after confirming the current account password", async ({
  page,
}) => {
  await ready;
  await setup(page);
  const api = "**/web/api/auth";
  const email = "casey@example.test";
  const password = "the fixture account password";
  const serverSetup = server.createSetup();
  const initial = client.startRegistration({ password });
  const stored = client.finishRegistration({
    password,
    clientRegistrationState: initial.clientRegistrationState,
    ...server.createRegistrationResponse({
      serverSetup,
      userIdentifier: signedInOwner,
      registrationRequest: initial.registrationRequest,
    }),
  }).registrationRecord;
  let passwordConfirmed = false;
  let loginState: string;
  await page.route(`${api}/setup`, (route) =>
    route.fulfill({
      json: {
        data: {
          needsSetup: false,
          methods: ["password", "email"],
          registration: "off",
          passwordMinLength: 15,
          passwordRecovery: true,
          emailCaptcha: false,
          administratorPasswordEnrollment: false,
          administratorMfaReset: false,
          endToEndByDefault: false,
          accessTokenChoice: false,
        },
      },
    })
  );
  await page.route(`${api}/email/change`, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(signedInOwner);
    expect(route.request().headers()["x-milestones-csrf"]).toBe("1");
    expect(route.request().postDataJSON()).toEqual({ email });
    return passwordConfirmed
      ? route.fulfill({ status: 202, json: { data: { expiresInSecs: 600 } } })
      : route.fulfill({
          status: 401,
          json: { error: "Confirm password", code: "REAUTH_REQUIRED" },
        });
  });
  await page.route(`${api}/opaque/login/start`, (route) => {
    const { username, credentialRequest } = route.request().postDataJSON();
    expect(username).toBe("casey");
    const running = server.startLogin({
      serverSetup,
      userIdentifier: signedInOwner,
      registrationRecord: stored,
      startLoginRequest: credentialRequest,
    });
    loginState = running.serverLoginState;
    return route.fulfill({
      json: {
        data: {
          login: "fixture-login",
          credentialResponse: running.loginResponse,
          expiresAt: "2030-01-01T00:00:00Z",
        },
      },
    });
  });
  await page.route(`${api}/opaque/confirm`, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(signedInOwner);
    expect(route.request().postData()).not.toContain(password);
    const { login, credentialFinalization, serverProof } = route.request().postDataJSON();
    expect(login).toBe("fixture-login");
    const { sessionKey } = server.finishLogin({
      serverLoginState: loginState,
      finishLoginRequest: credentialFinalization,
    });
    expect(serverProof).toBe(bound(new URL(page.url()).origin, sessionKey));
    passwordConfirmed = true;
    return route.fulfill({ status: 204 });
  });
  const code = "23456789";
  await page.route(`${api}/email/confirm`, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(signedInOwner);
    expect(route.request().postDataJSON()).toEqual({ code });
    return route.fulfill({
      json: {
        data: {
          id: signedInOwner,
          username: "casey",
          displayName: "Casey Chen",
          role: "administrator",
          pending: false,
          disabled: false,
          createdAt: "2026-03-25T00:00:00Z",
          updatedAt: "2026-03-25T00:00:00Z",
          email,
        },
      },
    });
  });
  await page.route(`${api}/email/device`, (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["x-milestones-owner"]).toBe(signedInOwner);
    return route.fulfill({
      json: { data: { device: "known-email-device", expiresAt: "2099-12-31T23:59:59Z" } },
    });
  });
  await openPlanning(page, () => page.goto("/"));
  await page.getByRole("button", { name: "Casey Chen menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Recovery Email", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Recovery Email" });
  await dialog.getByLabel("Email Address").fill(email);
  await dialog.getByRole("button", { name: "Send Verification Code" }).click();
  await dialog.getByLabel("Current Password").fill(password);
  await dialog.getByRole("button", { name: "Send Verification Code" }).click();
  const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  const digest = createHash("sha256")
    .update(`${new URL(page.url()).origin}\n${code}`)
    .digest()
    .subarray(0, 4);
  const tag = [...digest].map((byte) => alphabet[byte & 31]).join("");
  await dialog.getByLabel("Email Verification Code").fill(`${code}-${tag}`);
  await dialog.getByRole("button", { name: "Verify Email" }).click();
  await expect(dialog.getByRole("status")).toContainText(`${email} is verified`);
  await expect
    .poll(() =>
      page.evaluate(
        (email) => localStorage.getItem(`milestones.email-device:${location.origin}:${email}`),
        email
      )
    )
    .toContain("known-email-device");
  await dialog.getByRole("button", { name: "Back to Settings" }).click();
  await expect(page.getByRole("dialog", { name: "Settings" }).getByText(email)).toBeVisible();
});

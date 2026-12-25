import { expect } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";
import { setup } from "./fixtures/order";
import { test } from "./fixtures/test";

const endpoint = "/web/api/auth/opaque/password";
const owner = "01994860-38b2-7123-8316-78234be12230";
const current = "a fixture current password";
const replacement = "a fixture replacement password";

test("requires a recent factor and changes the password without sending it from Settings", async ({
  page,
}) => {
  await ready;
  const serverSetup = server.createSetup();
  const registration = (userIdentifier: string, registrationRequest: string) =>
    server.createRegistrationResponse({ serverSetup, userIdentifier, registrationRequest });
  const initial = client.startRegistration({ password: current });
  const stored = client.finishRegistration({
    password: current,
    clientRegistrationState: initial.clientRegistrationState,
    ...registration("initial", initial.registrationRequest),
  }).registrationRecord;
  let stepUp = true;
  let loginState: string;
  let records = 0;
  await setup(page);
  await page.route(`**${endpoint}/start`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.headers().authorization).toBeUndefined();
    const { credentialRequest, registrationRequest } = request.postDataJSON();
    expect(request.postData()).not.toContain(current);
    expect(request.postData()).not.toContain(replacement);
    if (stepUp) {
      stepUp = false;
      return route.fulfill({ status: 401, json: { error: "Step up", code: "STEP_UP_REQUIRED" } });
    }
    const login = server.startLogin({
      serverSetup,
      registrationRecord: stored,
      startLoginRequest: credentialRequest,
      userIdentifier: "initial",
    });
    loginState = login.serverLoginState;
    return route.fulfill({
      json: {
        data: {
          ...registration("replacement", registrationRequest),
          credentialResponse: login.loginResponse,
          change: "disposable-account-bound-change",
          expiresAt: "2027-01-01T00:00:00Z",
        },
      },
    });
  });
  await page.route(`**${endpoint}/finish`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.headers().authorization).toBeUndefined();
    const { change, credentialFinalization, registrationRecord } = request.postDataJSON();
    expect(change).toBe("disposable-account-bound-change");
    expect(request.postData()).not.toContain(current);
    expect(request.postData()).not.toContain(replacement);
    expect(
      server.finishLogin({
        serverLoginState: loginState,
        finishLoginRequest: credentialFinalization,
      }).sessionKey
    ).toBeTruthy();
    expect(registrationRecord).not.toBe(stored);
    records += 1;
    return route.fulfill({ status: 204 });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  await page.getByRole("button", { name: "Casey Chen menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Change Password", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Change Password" });
  const change = async () => {
    await form.getByLabel("Current Password").fill(current);
    await form.getByLabel("New Password", { exact: true }).fill(replacement);
    await form.getByLabel("Confirm New Password").fill(replacement);
    await form.getByRole("button", { name: "Change Password", exact: true }).click();
  };
  await change();
  await expect(form.getByRole("alert")).toContainText("sign in again with your second factor");
  expect(records).toBe(0);
  await expect(form.getByLabel("Current Password")).toHaveValue("");
  await change();
  await expect(form.getByRole("status")).toContainText("Password changed.");
  expect(records).toBe(1);
});

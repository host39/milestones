import { expect } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";
import { openPlanning, setup } from "./fixtures/order";
import { bound } from "./fixtures/server";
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
  const minimum = 26;
  await setup(page);
  await page.route("**/web/api/auth/setup", (route) =>
    route.fulfill({
      json: {
        data: {
          needsSetup: false,
          methods: ["password"],
          registration: "off",
          passwordMinLength: minimum,
          passwordRecovery: false,
          emailCaptcha: false,
          administratorPasswordEnrollment: false,
          administratorMfaReset: false,
          endToEndByDefault: false,
          accessTokenChoice: false,
        },
      },
    })
  );
  await page.addInitScript(() =>
    localStorage.setItem(`milestones.device:${location.origin}:casey`, "known-device")
  );
  await page.route(`**${endpoint}/start`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.headers().authorization).toBeUndefined();
    const { credentialRequest, registrationRequest, device } = request.postDataJSON();
    expect(device).toBe("known-device");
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
  await page.route(`**${endpoint}/finish`, async (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.headers().authorization).toBeUndefined();
    const { change, credentialFinalization, registrationRecord, serverProof } =
      request.postDataJSON();
    expect(change).toBe("disposable-account-bound-change");
    expect(request.postData()).not.toContain(current);
    expect(request.postData()).not.toContain(replacement);
    const { sessionKey } = server.finishLogin({
      serverLoginState: loginState,
      finishLoginRequest: credentialFinalization,
    });
    expect(serverProof).toBe(bound(new URL(page.url()).origin, sessionKey));
    expect(registrationRecord).not.toBe(stored);
    records += 1;
    return route.fulfill({ json: { data: { passkeysEnded: 0 } } });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await openPlanning(page, () => page.goto("/"));
  await page.getByRole("button", { name: "Casey Chen menu" }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Change Password", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Change Password" });
  const change = async (value = replacement) => {
    await form.getByLabel("Current Password").fill(current);
    await form.getByLabel("New Password", { exact: true }).fill(value);
    await form.getByLabel("Confirm New Password").fill(value);
    await form.getByRole("button", { name: "Change Password", exact: true }).click();
  };
  await change("a short replacement");
  await expect(form.getByRole("alert")).toContainText(`at least ${minimum} characters`);
  expect(stepUp).toBe(true);
  const challenged = page.waitForResponse(
    (response) => response.url().endsWith(`${endpoint}/start`) && response.status() === 401,
    { timeout: 15000 }
  );
  await change();
  await challenged;
  await expect(form.getByRole("alert")).toContainText("sign in again with your second factor");
  expect(records).toBe(0);
  await expect(form.getByLabel("Current Password")).toHaveValue("");
  const changed = page.waitForResponse(
    (response) => response.url().endsWith(`${endpoint}/finish`) && response.ok(),
    { timeout: 15000 }
  );
  await change();
  await changed;
  await expect(form.getByRole("status")).toContainText("Password changed.");
  expect(records).toBe(1);
});

import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";
import { calculatePKCECodeChallenge } from "oauth4webapi";
import { openPlanning } from "./fixtures/order";
import { bound } from "./fixtures/server";
import { test, unshared } from "./fixtures/test";

const username = "planner";
const password = "test planner password";
const createdAt = "2026-03-25T00:00:00Z";
const user = {
  id: "01994860-38b2-7123-8316-78234be12231",
  username,
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
  disabled: false,
  createdAt,
  updatedAt: createdAt,
};
const setup = {
  needsSetup: false,
  registration: "off",
  methods: ["password"],
  passwordMinLength: 15,
  passwordRecovery: false,
  emailCaptcha: false,
  administratorPasswordEnrollment: false,
  administratorMfaReset: false,
  endToEndByDefault: false,
  accessTokenChoice: false,
};

async function fill(page: Page, value = password) {
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(value);
}

async function signIn(page: Page, value = password) {
  await fill(page, value);
  await page.getByRole("button", { name: "Sign In", exact: true }).click();
}

test("the Android OIDC callback relays only a single code and state to Milestones", async ({
  page,
}) => {
  const callback = "/auth/android/callback";
  await page.goto(
    `${callback}?code=one%2Btwo&state=state&iss=https%3A%2F%2Fauth.example.com&id_token=ignore&target=https://other.example.com`
  );
  await expect(page).toHaveURL(new RegExp(`${callback}$`));
  await expect(page.getByRole("link", { name: "Return to Milestones" })).toHaveAttribute(
    "href",
    "app.milestones:/oauth2redirect?code=one%2Btwo&state=state&iss=https%3A%2F%2Fauth.example.com"
  );
  await page.goto(`${callback}?code=code&state=first&state=second`);
  await expect(page).toHaveURL(new RegExp(`${callback}$`));
  await expect(page.getByRole("link", { name: "Return to Milestones" })).toHaveCount(0);
});

test("signs in with a confined OIDC provider and rejects a mismatched callback", async ({
  page,
  baseURL,
}) => {
  test.setTimeout(60000);
  const origin = new URL(baseURL ?? "").origin;
  const issuer = "https://auth.example.com";
  const provider = { name: "Authelia", issuer, clientId: "milestones" };
  const signin = { ...user, pending: true };
  let authorization: URLSearchParams | undefined;
  let nonce = "";
  let issuedToken = "";
  let sessionExchanges = 0;
  let tokenExchanges = 0;
  let validState = false;
  const allow = { "access-control-allow-origin": origin };

  // The preview serves the static shell. The hosted server adds this origin only on OIDC pages.
  await page.route(/\/auth\/(oidc|callback)(\?|$)/, async (route) => {
    const response = await route.fetch();
    const html = await response.text();
    return route.fulfill({
      response,
      body: html.replace(
        "connect-src 'self' ipc: http://ipc.localhost;",
        `connect-src 'self' ${issuer};`
      ),
    });
  });
  await page.route("**/web/api/auth/**", async (route) => {
    const request = route.request();
    expect(request.headers().authorization).toBeUndefined();
    const endpoint = new URL(request.url()).pathname;
    if (endpoint.endsWith("/me")) {
      return sessionExchanges
        ? route.fulfill({ json: { data: signin } })
        : route.fulfill({ status: 401 });
    }
    if (endpoint.endsWith("/setup")) {
      return route.fulfill({
        json: { data: { ...setup, methods: ["password", "oidc"], oidc: provider } },
      });
    }
    expect(endpoint).toBe("/web/api/auth/oidc/session");
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.postDataJSON()).toEqual({ idToken: issuedToken, nonce: expect.any(String) });
    ({ nonce } = request.postDataJSON());
    expect(bound(origin, nonce)).toBe(authorization?.get("nonce"));
    sessionExchanges++;
    return route.fulfill({ json: { data: { user: signin, expiresAt: "2027-01-01T00:00:00Z" } } });
  });
  await page.route(`${issuer}/.well-known/openid-configuration`, (route) =>
    route.fulfill({
      headers: allow,
      json: {
        issuer,
        authorization_endpoint: `${issuer}/authorize`,
        token_endpoint: `${issuer}/token`,
      },
    })
  );
  await page.route(`${issuer}/authorize?**`, (route) => {
    authorization = new URL(route.request().url()).searchParams;
    expect(authorization.get("client_id")).toBe(provider.clientId);
    expect(authorization.get("code_challenge_method")).toBe("S256");
    expect(authorization.get("redirect_uri")).toBe(`${origin}/auth/callback`);
    const callback = new URL("/auth/callback", origin);
    callback.searchParams.set("code", "one-use-code");
    callback.searchParams.set("state", validState ? (authorization.get("state") ?? "") : "wrong");
    // Start a fresh browser navigation so Playwright applies the callback page's CSP route.
    return route.fulfill({
      contentType: "text/html",
      body: `<meta http-equiv="refresh" content="0;url=${callback.href.replaceAll("&", "&amp;")}">`,
    });
  });
  await page.route(`${issuer}/token`, async (route) => {
    tokenExchanges++;
    const params = new URLSearchParams(route.request().postData() ?? "");
    expect(params.get("code")).toBe("one-use-code");
    expect(await calculatePKCECodeChallenge(params.get("code_verifier") ?? "")).toBe(
      authorization?.get("code_challenge")
    );
    const now = Math.floor(Date.now() / 1000);
    const claims = {
      iss: issuer,
      aud: provider.clientId,
      sub: "fixture",
      iat: now,
      exp: now + 300,
      nonce: authorization?.get("nonce"),
    };
    const header = Buffer.from(JSON.stringify({ alg: "RS256" })).toString("base64url");
    const payload = Buffer.from(JSON.stringify(claims)).toString("base64url");
    issuedToken = `${header}.${payload}.Zml4dHVyZQ`;
    return route.fulfill({
      headers: allow,
      json: { id_token: issuedToken, access_token: "fixture-access-token", token_type: "Bearer" },
    });
  });

  const start = async () => {
    await page.getByRole("link", { name: "Sign In with Authelia" }).click();
    await page
      .getByRole("combobox", { name: "Account on This Browser", exact: true })
      .selectOption({ label: "Add Another Account" });
    await page.getByRole("textbox", { name: "New Account Name" }).fill("Work");
    await Promise.all([
      page.waitForURL((url) => url.origin === origin && url.pathname === "/auth/callback", {
        waitUntil: "commit",
        timeout: 15000,
      }),
      page.getByRole("button", { name: "Continue to Provider" }).click(),
    ]);
  };
  await page.goto("/");
  await expect(page.getByLabel("Password")).toBeVisible();
  await start();
  await expect(page.getByRole("alert")).toContainText("Could not complete provider sign-in");
  await expect(page).toHaveURL(`${origin}/auth/callback`);
  expect(tokenExchanges).toBe(0);
  expect(sessionExchanges).toBe(0);

  validState = true;
  await page.getByRole("link", { name: "Back to Milestones" }).click();
  await Promise.all([
    page.waitForResponse(
      (response) => response.url().endsWith("/web/api/auth/me") && response.ok(),
      { timeout: 15000 }
    ),
    start(),
  ]);
  await expect(page.getByRole("heading", { name: signin.displayName })).toBeVisible();
  await expect(page).toHaveURL(`${origin}/`);
  expect(tokenExchanges).toBe(1);
  expect(sessionExchanges).toBe(1);
  expect(await page.evaluate(() => localStorage.getItem("milestones.vault.sign-in"))).toBe(
    "oidc:work"
  );
});

test("offers provider sign-in in the connected desktop app", async ({ page, baseURL }) => {
  const origin = "https://milestones.example.com";
  const issuer = "https://auth.example.com";
  const oidc = { name: "Authelia", issuer, clientId: "milestones" };
  await page.addInitScript(() => Object.defineProperty(window, "isTauri", { value: true }));
  await page.route(`${origin}/**`, async (route) => {
    const { pathname } = new URL(route.request().url());
    if (pathname.endsWith("/me")) return route.fulfill({ status: 401 });
    if (pathname.endsWith("/setup")) {
      return route.fulfill({ json: { data: { ...setup, methods: ["oidc"], oidc } } });
    }
    return route.fulfill({ response: await route.fetch({ url: new URL(pathname, baseURL).href }) });
  });

  await page.goto(origin);
  await page.getByRole("link", { name: "Sign In with Authelia" }).click();
  await expect(page).toHaveURL(`${origin}/auth/oidc`);
  await page.getByRole("button", { name: "Continue to Provider" }).click();
  // The preview's policy keeps the page from reaching the provider.
  await expect(page.getByRole("alert")).toContainText("Could not complete provider sign-in");
});

test("first administrator setup, session restoration and logout stay on the cookie transport", async ({
  page,
}) => {
  test.setTimeout(90000);
  await ready;
  const serverSetup = server.createSetup();
  let record = "";
  let serverLoginState = "";
  let signedIn = false;
  let acceptCookie = true;
  let logoutFailed = true;
  const devices: (string | undefined)[] = [];
  const expiresAt = new Date(Date.now() + 120000).toISOString();
  const calls: string[] = [];
  const origins = new Set<string>();
  const workers: string[] = [];
  page.context().on("request", (request) => {
    origins.add(new URL(request.url()).origin);
  });
  page.on("worker", (worker) => {
    workers.push(new URL(worker.url()).origin);
  });
  await page.route("**/web/api/auth/**", async (route) => {
    const request = route.request();
    const endpoint = new URL(request.url()).pathname.slice("/web/api/auth/".length);
    calls.push(endpoint);
    expect(request.headers().authorization).toBeUndefined();
    expect(request.postData() ?? "").not.toContain(password);
    if (request.method() === "POST") expect(request.headers()["x-milestones-csrf"]).toBe("1");
    const body = request.postDataJSON();
    const reply = (data: object, status = 200) => route.fulfill({ status, json: { data } });
    switch (endpoint) {
      case "me":
        return signedIn ? reply(user) : route.fulfill({ status: 401 });
      case "setup":
        return reply({ ...setup, needsSetup: !record });
      case "opaque/register/start": {
        expect(body.username).toBe(username);
        const response = server.createRegistrationResponse({
          serverSetup,
          userIdentifier: username,
          registrationRequest: body.registrationRequest,
        });
        return reply({ ...response, registration: "register", expiresAt });
      }
      case "opaque/register/finish":
        expect(body).toEqual({
          registration: "register",
          displayName: user.displayName,
          setupToken: "setup-token",
          registrationRecord: expect.any(String),
        });
        record = body.registrationRecord;
        signedIn = true;
        return reply({ user, expiresAt }, 201);
      case "logout":
        if (logoutFailed) {
          logoutFailed = false;
          return route.fulfill({ status: 500 });
        }
        signedIn = false;
        return route.fulfill({ status: 204 });
      case "opaque/login/start": {
        devices.push(body.device);
        const login = server.startLogin({
          serverSetup,
          userIdentifier: username,
          registrationRecord: record,
          startLoginRequest: body.credentialRequest,
        });
        serverLoginState = login.serverLoginState;
        return reply({ login: "login", credentialResponse: login.loginResponse, expiresAt });
      }
      case "opaque/login/finish":
        expect(body.serverProof).toBe(
          bound(
            new URL(page.url()).origin,
            server.finishLogin({
              serverLoginState,
              finishLoginRequest: body.credentialFinalization,
            }).sessionKey
          )
        );
        signedIn = acceptCookie;
        return reply({ user, expiresAt, device: devices.at(-1) ? undefined : "known-device" });
      default:
        throw new Error(endpoint);
    }
  });
  await page.route("**/web/api/v1/{goals,projects}?*", (route) =>
    route.fulfill({ json: { items: [], total: 0 } })
  );
  await unshared(page);
  const completed = (endpoint: string, status: number) =>
    page.waitForResponse(
      (response) =>
        response.url().endsWith(`/web/api/auth/${endpoint}`) && response.status() === status,
      { timeout: 15000 }
    );
  await page.goto("/#/projects/offsite/board");
  const policy = page.locator('meta[http-equiv="Content-Security-Policy"]');
  await expect(policy).toHaveAttribute("content", /script-src 'self'; worker-src 'self';/);
  await expect(page.getByRole("heading", { name: "Create Administrator Account" })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await fill(page, "short");
  await page.getByLabel("Display name").fill(user.displayName);
  await page.getByLabel("Setup token").fill("setup-token");
  const create = page.getByRole("button", { name: "Create Administrator Account" });
  await create.click();
  await expect(page.getByRole("alert")).toContainText("Password must");
  expect(calls).toEqual(["me", "setup"]);
  await fill(page);
  await Promise.all([
    completed("opaque/register/finish", 201),
    completed("me", 200),
    create.click(),
  ]);
  const account = page.getByRole("button", { name: `${user.displayName} menu` });
  await expect(account).toBeVisible();
  await openPlanning(page, () => page.reload());
  await expect(account).toBeVisible();
  const logout = page.getByRole("button", { name: "Sign Out" });
  await account.click();
  await logout.click();
  await expect(page.getByRole("alert")).toContainText("sign-out");
  await account.click();
  await logout.click();
  await expect(page.getByRole("button", { name: "Create Account" })).toHaveCount(0);
  await Promise.all([completed("opaque/login/start", 200), signIn(page, "wrong password")]);
  await expect(page.getByRole("alert")).toContainText("Check your username and password", {
    timeout: 15000,
  });
  await expect(page.getByRole("alert")).not.toContainText("password recovery by email");
  expect(calls).not.toContain("opaque/login/finish");
  await Promise.all([completed("opaque/login/finish", 200), completed("me", 200), signIn(page)]);
  await expect(account).toBeVisible();
  const deviceKey = `milestones.device:${new URL(page.url()).origin}:${username}`;
  expect(await page.evaluate(() => [{ ...localStorage }, sessionStorage.length])).toEqual([
    { [deviceKey]: "known-device", "milestones.vault.sign-in": username },
    0,
  ]);

  signedIn = false;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
  acceptCookie = false;
  await Promise.all([completed("opaque/login/finish", 200), completed("me", 401), signIn(page)]);
  await expect(page.getByRole("alert")).toContainText("Allow cookies");
  await expect(account).toHaveCount(0);
  expect(devices).toEqual([undefined, undefined, "known-device"]);
  const origin = new URL(page.url()).origin;
  expect([...origins]).toEqual([origin]);
  expect(workers).toEqual([origin, origin, origin, origin]);
});

test("a server advertising email recovery offers it after password lockout", async ({ page }) => {
  await page.route("**/web/api/auth/**", (route) => {
    switch (new URL(route.request().url()).pathname.split("/").at(-1)) {
      case "me":
        return route.fulfill({ status: 401 });
      case "setup":
        return route.fulfill({ json: { data: { ...setup, passwordRecovery: true } } });
      case "start":
        return route.fulfill({ status: 429, json: { error: "Locked", code: "ACCOUNT_LOCKED" } });
      default:
        throw new Error(route.request().url());
    }
  });
  await page.goto("/");
  await signIn(page);
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("ask your administrator");
  await expect(alert).toContainText("password recovery by email");
});

for (const enrollment of [false, true]) {
  test(
    enrollment
      ? "enrolls with a TOTP challenge"
      : "verifies a challenge before rotating the password record",
    async ({ page }) => {
      test.setTimeout(60000);
      await ready;
      const serverSetup = server.createSetup();
      const registration = client.startRegistration({ password });
      const response = server.createRegistrationResponse({
        serverSetup,
        userIdentifier: username,
        registrationRequest: registration.registrationRequest,
      });
      const { registrationRecord } = client.finishRegistration({
        ...response,
        clientRegistrationState: registration.clientRegistrationState,
        password,
      });
      const expiresAt = new Date(Date.now() + 120000).toISOString();
      const status = enrollment ? "mfa_enrollment_required" : "mfa_required";
      const factors = enrollment ? [] : ["totp"];
      const tokenChoices = new Map(
        enrollment
          ? [
              ["999999", "end"],
              ["123456", "keep"],
            ]
          : []
      );
      let verified = false;
      let rotating = false;
      let rotated = false;
      const rotation = Promise.withResolvers<void>();
      await page.route("**/web/api/auth/**", async (route) => {
        const request = route.request();
        const endpoint = new URL(request.url()).pathname.slice("/web/api/auth/".length);
        const body = request.postDataJSON();
        const reply = (data: object, status = 200) => route.fulfill({ status, json: { data } });
        switch (endpoint) {
          case "setup":
            return reply({ ...setup, accessTokenChoice: enrollment });
          case "me":
            return verified ? reply({ ...user, pending: true }) : route.fulfill({ status: 401 });
          case "opaque/login/start": {
            const login = server.startLogin({
              serverSetup,
              userIdentifier: username,
              registrationRecord,
              startLoginRequest: body.credentialRequest,
            });
            return reply({ login: "login", credentialResponse: login.loginResponse, expiresAt });
          }
          case "opaque/login/finish":
            return reply(
              {
                status,
                challenge: "challenge",
                factors,
                expiresAt,
                rekey: "rotate",
              },
              202
            );
          case "mfa/totp/begin":
            expect(body).toEqual({ challenge: "challenge" });
            return reply({ secret: "AUTHENTICATOR", uri: "otpauth://totp/test" });
          case "mfa/totp/confirm":
          case "mfa/verify":
            expect(endpoint).toBe(enrollment ? "mfa/totp/confirm" : "mfa/verify");
            expect(body.challenge).toBe("challenge");
            expect(body.accessTokens).toBe(tokenChoices.get(body.code));
            if (body.code !== "123456")
              return route.fulfill({
                status: 401,
                json: { code: "INVALID_CODE", error: "sensitive detail" },
              });
            verified = true;
            return reply({ user, expiresAt });
          case "opaque/rekey/start": {
            expect(verified).toBe(true);
            expect(body.rekey).toBe("rotate");
            rotating = true;
            if (enrollment) {
              await rotation.promise;
              return route.fulfill({ status: 500 });
            }
            const response = server.createRegistrationResponse({
              serverSetup: server.createSetup(),
              userIdentifier: username,
              registrationRequest: body.registrationRequest,
            });
            return reply({ ...response, registration: "rotate", expiresAt });
          }
          case "opaque/rekey/finish":
            expect(body.registrationRecord).toBeTruthy();
            rotated = true;
            return route.fulfill({ status: 204 });
          default:
            throw new Error(endpoint);
        }
      });
      await page.goto("/");
      await Promise.all([
        page.waitForResponse(
          (response) =>
            response.url().endsWith("/opaque/login/finish") && response.status() === 202,
          { timeout: 15000 }
        ),
        signIn(page),
      ]);
      const tokens = page.getByRole("combobox", { name: "Personal Access Tokens" });
      if (enrollment) {
        await expect(page.getByText("AUTHENTICATOR", { exact: true })).toBeVisible();
        await expect(tokens).toHaveAttribute("required", "");
        await expect(tokens).toHaveValue("");
        await tokens.selectOption("end");
      } else {
        await expect(tokens).toHaveCount(0);
      }
      await page.getByLabel("Verification code").fill("999999");
      await page.getByRole("button", { name: "Verify" }).click();
      await expect(page.getByRole("alert")).toContainText("code didn’t work");
      expect(rotated).toBe(false);
      await expect(page.getByText(user.displayName)).toHaveCount(0);
      if (enrollment) await tokens.selectOption("keep");
      await page.getByLabel("Verification code").fill("123456");
      await page.getByRole("button", { name: "Verify" }).click();
      await expect(page.getByText(/waiting for an administrator/)).toBeVisible();
      await expect.poll(() => rotating, { timeout: 15000 }).toBe(true);
      rotation.resolve();
      if (!enrollment) await expect.poll(() => rotated, { timeout: 15000 }).toBe(true);
    }
  );
}

test("fails closed on malformed setup and unsupported sign-in methods", async ({ page }) => {
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
  let malformed = true;
  await page.route("**/web/api/auth/setup", (route) =>
    route.fulfill({ json: { data: malformed ? {} : { ...setup, methods: ["oidc"] } } })
  );
  await page.goto("/");
  await expect(page.getByRole("alert")).toContainText("sign-in service");
  malformed = false;
  await page.getByRole("button", { name: "Try Again" }).click();
  await expect(page.getByRole("alert")).toContainText("supported sign-in method");
  await expect(page.getByLabel("Password")).toHaveCount(0);
});

test("shows safe retry guidance when initial setup is rate limited", async ({ page }) => {
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
  await page.route("**/web/api/auth/setup", (route) => route.fulfill({ json: { data: setup } }));
  await page.route("**/web/api/auth/setup", (route) => route.abort(), { times: 1 });
  await page.route(
    "**/web/api/auth/setup",
    (route) =>
      route.fulfill({
        status: 429,
        json: {
          error: "Provider diagnostic",
          code: "RATE_LIMITED",
          details: { retryAfterSecs: 30 },
        },
      }),
    { times: 1 }
  );

  await page.goto("/");
  await expect(page.getByRole("alert")).toHaveText("Too many attempts. Try again in 30 seconds.");
  await page.getByRole("button", { name: "Try Again" }).click();
  await expect(page.getByRole("alert")).toContainText("sign-in service");
  await page.getByRole("button", { name: "Try Again" }).click();
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
});

test("another tab rechecks the account after sign-out", async ({ context, page }) => {
  let active = true;
  await context.route("**/web/api/auth/me", (route) =>
    active ? route.fulfill({ json: { data: user } }) : route.fulfill({ status: 401 })
  );
  await context.route("**/web/api/auth/setup", (route) =>
    route.fulfill({ json: { data: { ...setup, registration: "pending" } } })
  );
  await context.route("**/web/api/auth/logout", (route) => {
    active = false;
    return route.fulfill({ status: 401 });
  });
  await context.route("**/web/api/v1/{goals,projects}?*", (route) =>
    route.fulfill({ json: { items: [], total: 0 } })
  );
  await unshared(context);
  const other = await context.newPage();
  await Promise.all([
    openPlanning(page, () => page.goto("/")),
    openPlanning(other, () => other.goto("/")),
  ]);
  for (const tab of [page, other])
    await expect(tab.getByRole("button", { name: `${user.displayName} menu` })).toBeVisible();
  await other.getByRole("button", { name: `${user.displayName} menu` }).click();
  await other.getByRole("button", { name: "Sign Out" }).click();
  for (const tab of [page, other])
    await expect(tab.getByRole("heading", { name: "Sign In" })).toBeVisible();
  await page.getByRole("button", { name: "Create Account" }).click();
  await expect(page.getByLabel("Display name")).toBeVisible();
  await expect(page.getByLabel("Setup token")).toHaveCount(0);
});

test("uses a proxy session only on demand and shows pending approval", async ({ page }) => {
  let exchanged = false;
  let attempts = 0;
  await page.route("**/web/api/auth/**", (route) => {
    const request = route.request();
    expect(request.headers().authorization).toBeUndefined();
    expect(request.headers()["remote-user"]).toBeUndefined();
    const path = new URL(request.url()).pathname;
    const pending = { ...user, role: "user", pending: true };
    if (path === "/web/api/auth/me") {
      return route.fulfill(exchanged ? { json: { data: pending } } : { status: 401 });
    }
    if (path === "/web/api/auth/setup") {
      return route.fulfill({ json: { data: { ...setup, methods: ["password", "forward"] } } });
    }
    expect(path).toBe("/web/api/auth/forward/session");
    expect(request.method()).toBe("POST");
    expect(request.postData()).toBeNull();
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    if (++attempts === 1) return route.fulfill({ status: 401 });
    exchanged = true;
    return route.fulfill({ json: { data: { user: pending, expiresAt: createdAt } } });
  });
  await page.goto("/");
  const forward = page.getByRole("button", { name: "Sign In with Reverse Proxy" });
  await expect(page.getByLabel("Password", { exact: true })).toBeVisible();
  expect(attempts).toBe(0);
  await forward.click();
  await expect(page.getByRole("alert")).toHaveText(
    "Sign in through your reverse proxy and try again."
  );
  await page
    .getByRole("combobox", { name: "Proxy Account on This Browser" })
    .selectOption({ label: "Add Another Account" });
  await page.getByRole("textbox", { name: "New Account Name" }).fill("Work");
  await forward.click();
  await expect(
    page.getByText("Your account is waiting for an administrator’s approval.")
  ).toBeVisible();
  expect(attempts).toBe(2);
  expect(await page.evaluate(() => localStorage.getItem("milestones.vault.sign-in"))).toBe(
    "forward:work"
  );
});

test("reviews the proxy identity before creating the first administrator", async ({ page }) => {
  let approved = false;
  let claims = 0;
  await page.route("**/web/api/auth/**", (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const pending = { ...user, role: "user", pending: true };
    switch (path) {
      case "/web/api/auth/me":
        return route.fulfill(approved ? { json: { data: user } } : { status: 401 });
      case "/web/api/auth/setup":
        return route.fulfill({
          json: { data: { ...setup, methods: ["forward"], needsSetup: true } },
        });
      case "/web/api/auth/forward/session":
        expect(request.postData()).toBeNull();
        return route.fulfill({ json: { data: { user: pending, expiresAt: createdAt } } });
      default:
        expect(path).toBe("/web/api/auth/forward/setup");
        expect(request.headers().authorization).toBeUndefined();
        expect(request.headers()["x-milestones-owner"]).toBe(user.id);
        expect(request.headers()["x-milestones-csrf"]).toBe("1");
        expect(request.postDataJSON()).toEqual({ setupToken: "test-setup-token" });
        claims++;
        approved = true;
        return route.fulfill({ json: { data: user } });
    }
  });
  await page.route("**/web/api/v1/**", (route) => route.fulfill({ json: { items: [], total: 0 } }));
  await unshared(page);
  await page.goto("/");
  const panel = page.getByRole("region", { name: "Reverse proxy sign-in" });
  await panel.getByRole("button", { name: "Sign In with Reverse Proxy" }).click();
  await expect(panel.getByText(user.displayName)).toBeVisible();
  await panel.getByLabel("Setup token").fill("test-setup-token");
  expect(claims).toBe(0);
  await panel.getByRole("button", { name: "Create Administrator Account" }).click();
  await expect(page.getByRole("button", { name: `${user.displayName} menu` })).toBeVisible();
  expect(claims).toBe(1);
});

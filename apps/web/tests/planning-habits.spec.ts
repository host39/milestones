import type { AppLinkDto } from "@milestones/contracts";
import { expect } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";
import { projectUrl, setup, task, viewsPath } from "./fixtures/order";
import { bound } from "./fixtures/server";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const apiOrigin = "https://habits.example.com";
const webOrigin = "https://habits-web.example.com";
const foreign = "https://other.example.com";
const username = "habits-account";
const password = "test Habits account password";
const token = "test-habits-session";
const owner = "01994860-38b2-7123-8316-78234be12230";
const taskPath = `${viewsPath.replace(/\/views$/, "")}/tasks/${task.id}`;

test.use({ timezoneId: "Pacific/Honolulu" });

test("links, reads and unlinks a habit using only the configured Habits server", async ({
  baseURL,
  page,
}) => {
  test.setTimeout(90_000);
  if (!baseURL) throw new Error("This fixture needs the Milestones browser origin.");
  const origin = new URL(baseURL).origin;
  await page.clock.setFixedTime(new Date("2026-03-27T01:00:00Z"));
  const planning = await setup(page);
  const links: AppLinkDto[] = [{ app: "habits", server: foreign, id: "another-habit" }];
  const mutations: string[] = [];
  let denied = false;
  let deviceOnly = false;
  let remoteFinished = false;
  let nextOccurrence: string | null = "2026-03-28";
  let signedOut = false;
  let peerRevoked = 0;

  await page.route("/", async (route) => {
    const response = await route.fetch();
    const body = await response.text();
    // Preview serves the static build. The hosted server applies the configured policy.
    return route.fulfill({
      response,
      body: body.replace("connect-src 'self'", `connect-src 'self' ${apiOrigin}`),
    });
  });
  await page.route("/habits-connection.json", (route) =>
    route.fulfill({ json: { apiOrigin, webOrigin } })
  );
  await page.route("**/web/api/auth/me", (route) =>
    signedOut ? route.fulfill({ status: 401 }) : route.fallback()
  );
  await page.route("**/web/api/auth/setup", (route) =>
    route.fulfill({
      json: {
        data: {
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
        },
      },
    })
  );
  await page.route("**/web/api/auth/logout", (route) => {
    signedOut = true;
    expect(route.request().headers().authorization).toBeUndefined();
    return route.fulfill({ status: 204 });
  });
  await page.route(taskPath, (route) => {
    expect(route.request().method()).toBe("GET");
    return route.fulfill({
      json: { data: planning.task },
      headers: { ETag: `"${planning.task.revision}"` },
    });
  });
  await page.route(`${taskPath}/links**`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    expect(request.headers().authorization).toBeUndefined();
    if (request.method() === "GET") {
      return route.fulfill({
        json: { items: links, total: links.length },
        headers: { ETag: `"${planning.task.revision}"` },
      });
    }
    const input: AppLinkDto = request.postDataJSON();
    expect(request.headers()["if-match"]).toBe(`"${planning.task.revision}"`);
    if (request.url().endsWith("/unlink")) {
      expect(links[0]).toEqual(input);
      links.shift();
      mutations.push("unlink");
    } else {
      expect(input).toEqual({ app: "habits", server: apiOrigin, id: "walk" });
      links.push(input);
      mutations.push("link");
    }
    planning.task = { ...planning.task, revision: String(BigInt(planning.task.revision) + 1n) };
    return route.fulfill({ status: 204 });
  });

  await ready;
  const serverSetup = server.createSetup();
  const registration = client.startRegistration({ password });
  const challenge = server.createRegistrationResponse({
    serverSetup,
    userIdentifier: username,
    registrationRequest: registration.registrationRequest,
  });
  const { registrationRecord } = client.finishRegistration({
    ...challenge,
    clientRegistrationState: registration.clientRegistrationState,
    password,
  });
  const expiresAt = new Date(Date.now() + 120000).toISOString();
  let serverLoginState = "";
  const foreignRequests: string[] = [];
  page.on("request", (request) => {
    if (request.url().startsWith(foreign)) foreignRequests.push(request.url());
  });
  await page.route(`${apiOrigin}/**`, async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const headers = {
      "access-control-allow-origin": origin,
      "access-control-allow-methods": "GET, POST, OPTIONS",
      "access-control-allow-headers": "authorization, content-type",
    };
    if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers });
    expect(request.headers().cookie).toBeUndefined();
    expect(request.postData() ?? "").not.toContain(password);
    if (path === "/api/auth/opaque/login/start") {
      expect(request.headers().authorization).toBeUndefined();
      const body = request.postDataJSON();
      expect(body.username).toBe(username);
      const login = server.startLogin({
        serverSetup,
        userIdentifier: username,
        registrationRecord,
        startLoginRequest: body.credentialRequest,
      });
      serverLoginState = login.serverLoginState;
      return route.fulfill({
        headers,
        json: { data: { login: "login", credentialResponse: login.loginResponse, expiresAt } },
      });
    }
    if (path === "/api/auth/opaque/login/finish") {
      const body = request.postDataJSON();
      const { sessionKey } = server.finishLogin({
        serverLoginState,
        finishLoginRequest: body.credentialFinalization,
      });
      expect(body.serverProof).toBe(bound(apiOrigin, sessionKey));
      remoteFinished = true;
      return route.fulfill({
        headers,
        json: {
          data: {
            token,
            expiresAt,
            user: {
              id: owner,
              username,
              displayName: "Habit Owner",
              role: "user",
              pending: false,
              disabled: false,
              createdAt: task.createdAt,
              updatedAt: task.updatedAt,
            },
          },
        },
      });
    }
    expect(request.headers().authorization).toBe(`Bearer ${token}`);
    if (path === "/api/auth/logout") {
      peerRevoked++;
      return route.fulfill({ status: 204, headers });
    }
    if (path === "/api/v1/habits")
      return route.fulfill({
        headers,
        json: { items: [{ id: "walk", name: "Walk", archived: false }], total: 1 },
      });
    expect(path).toBe("/api/v1/habits/walk/summary");
    expect(new URL(request.url()).search).toBe("?on=2026-03-26");
    if (deviceOnly) return route.fulfill({ status: 403, headers, json: { code: "VAULT_CLOSED" } });
    if (denied) return route.fulfill({ status: 401, headers });
    return route.fulfill({
      headers,
      json: { data: { totalCompletions: 7, lastCompletion: "2026-03-26", nextOccurrence } },
    });
  });

  await page.goto(`${projectUrl}/${viewIds.board}`);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details", exact: true });
  await editor.getByText("Habits", { exact: true }).click();
  await expect(editor.getByText("Linked to a different Habits server.")).toBeVisible();
  await expect(editor.getByRole("link", { name: "Open in Habits" })).toHaveCount(0);
  await editor.getByRole("button", { name: "Unlink Habit" }).click();
  await expect(editor.getByText("Linked to a different Habits server.")).toHaveCount(0);
  const picker = editor.getByRole("combobox", { name: "Habit", exact: true });
  async function connect() {
    await editor.getByLabel("Habits Username").fill(username);
    await editor.getByLabel("Habits Password").fill(password);
    const listed = page.waitForResponse((response) => {
      const url = new URL(response.url());
      return response.ok() && url.origin === apiOrigin && url.pathname === "/api/v1/habits";
    });
    await editor.getByRole("button", { name: "Sign In to Habits" }).click();
    await listed;
    await expect(picker).toBeVisible();
  }
  await connect();
  await picker.selectOption("walk");
  await editor.getByRole("button", { name: "Link Habit" }).click();
  await expect(editor.getByRole("link", { name: "Open in Habits" })).toHaveAttribute(
    "href",
    `${webOrigin}/habits/walk`
  );
  await expect(editor.getByText("7", { exact: true })).toBeVisible();
  await expect(editor.getByText("2026-03-26", { exact: true })).toBeVisible();
  await expect(editor.getByText("2026-03-28", { exact: true })).toBeVisible();

  nextOccurrence = null;
  await editor.getByRole("button", { name: "Refresh Summary" }).click();
  await expect(editor.getByText("None Scheduled", { exact: true })).toBeVisible();

  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByRole("button", { name: task.title, exact: true }).click();
  await editor.getByText("Habits", { exact: true }).click();
  await expect(editor.getByText("7", { exact: true })).toBeVisible();

  deviceOnly = true;
  const unavailable = page.waitForResponse(
    (response) =>
      response.url().startsWith(`${apiOrigin}/api/v1/habits/walk/summary?`) &&
      response.status() === 403
  );
  await editor.getByRole("button", { name: "Refresh Summary" }).click();
  await unavailable;
  await expect(editor.getByText("This Habits account is set to Only My Devices")).toBeVisible();
  deviceOnly = false;
  denied = true;
  await editor.getByRole("button", { name: "Refresh Summary" }).click();
  await expect(editor.getByText("Your Habits session expired. Sign in again.")).toBeVisible();
  await expect(editor.getByText("7", { exact: true })).toHaveCount(0);
  await editor.getByRole("button", { name: "Unlink Habit" }).click();
  await expect(editor.getByRole("link", { name: "Open in Habits" })).toHaveCount(0);
  await connect();
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByRole("button", { name: "Casey Chen menu" }).click();
  await page.getByRole("button", { name: "Sign Out", exact: true }).click();
  await expect.poll(() => peerRevoked).toBe(1);

  expect(remoteFinished).toBe(true);
  expect(foreignRequests).toEqual([]);
  expect(mutations).toEqual(["unlink", "link", "unlink"]);
});

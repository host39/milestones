import { readFile } from "node:fs/promises";
import { createRequire, stripTypeScriptTypes } from "node:module";
import { expect, type Page } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";
import { bound } from "./fixtures/server";
import { test } from "./fixtures/test";
import { encryption, user } from "./fixtures/vault";

test.use({ deviceFixture: false });

const resolve = createRequire(import.meta.url).resolve;
const vaultPackage = new URL("./", import.meta.resolve("@rsauth/vault/package.json"));
const accounts = [
  "018d0000-0000-7000-8000-000000000001",
  "018d0000-0000-7000-8000-000000000002",
] as const;

test("session cleanup forgets only the departing account's kept key", async ({ page }) => {
  await page.route("**/session-test/", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><script type="importmap">
        {"imports":{
          "@rsauth/vault/kept":"./kept.js",
          "#vault":"./vault.js",
          "#failure":"./failure.js",
          "#webauthn":"./webauthn.js",
          "#pkg/":"./"
        }}
      </script>`,
    })
  );
  const modules = {
    "storage.js": new URL("../src/encryption/storage.ts", import.meta.url),
    "kept.js": resolve("@rsauth/vault/kept"),
    "vault.js": resolve("@rsauth/vault"),
    "failure.js": new URL("ts/failure.ts", vaultPackage),
    "webauthn.js": new URL("ts/webauthn.ts", vaultPackage),
  };
  for (const [name, path] of Object.entries(modules)) {
    const source = stripTypeScriptTypes(await readFile(path, "utf8"));
    await page.route(`**/session-test/${name}`, (route) =>
      route.fulfill({ contentType: "text/javascript", body: source })
    );
  }
  for (const [name, contentType] of [
    ["rsauth_vault_wasm.js", "text/javascript"],
    ["rsauth_vault_wasm_bg.wasm", "application/wasm"],
  ]) {
    const body = await readFile(new URL(`pkg/${name}`, vaultPackage));
    await page.route(`**/session-test/${name}`, (route) => route.fulfill({ contentType, body }));
  }

  await page.goto("/session-test/");
  const initial = await page.evaluate(async ([first, second]) => {
    const storage = "./storage.js";
    const kept = "./kept.js";
    const vault = "./vault.js";
    const { endSession, rememberVerifiedSession } = await import(storage);
    const { keepUnlocked } = await import(kept);
    const { generateKeys, keyId, loadVault } = await import(vault);
    await loadVault();
    await rememberVerifiedSession(first);
    const departing = await keepUnlocked(location.origin, first);
    const firstKey = generateKeys();
    const firstSaved = await departing.save(firstKey);
    await rememberVerifiedSession(second);
    const remaining = await keepUnlocked(location.origin, second);
    const secondKey = generateKeys();
    const secondSaved = await remaining.save(secondKey);
    const firstLoaded = (await departing.load()) === firstKey;
    await endSession(first);
    const firstForgotten = (await departing.load()) === null;
    const secondRemains = (await remaining.load()) === secondKey;
    departing.close();
    remaining.close();
    return {
      firstSaved,
      secondSaved,
      firstLoaded,
      firstForgotten,
      secondRemains,
      kid: keyId(secondKey),
    };
  }, accounts);
  expect(initial).toEqual({
    firstSaved: true,
    secondSaved: true,
    firstLoaded: true,
    firstForgotten: true,
    secondRemains: true,
    kid: expect.any(String),
  });

  await page.reload();
  const afterReload = await page.evaluate(
    async ({ accounts: [first, second], kid }) => {
      const storage = "./storage.js";
      const kept = "./kept.js";
      const vault = "./vault.js";
      const { endSession, verifiedSessionOwner } = await import(storage);
      const { keepUnlocked } = await import(kept);
      const { generateKeys, keyId, loadVault } = await import(vault);
      await loadVault();
      const former = await keepUnlocked(location.origin, first);
      const verified = await keepUnlocked(location.origin, second);
      const firstForgotten = (await former.load()) === null;
      const secondKey = await verified.load();
      const secondSurvivedReload = secondKey !== null && keyId(secondKey) === kid;
      const firstKey = generateKeys();
      const firstSaved = await former.save(firstKey);
      const owner = await verifiedSessionOwner();
      await endSession(owner);
      const secondForgotten = (await verified.load()) === null;
      const firstRemains = (await former.load()) === firstKey;
      former.close();
      verified.close();
      return {
        owner,
        firstForgotten,
        secondSurvivedReload,
        firstSaved,
        secondForgotten,
        firstRemains,
      };
    },
    { accounts, kid: initial.kid }
  );
  expect(afterReload).toEqual({
    owner: accounts[1],
    firstForgotten: true,
    secondSurvivedReload: true,
    firstSaved: true,
    secondForgotten: true,
    firstRemains: true,
  });
});

test("signing one account out preserves the other account's unlocked vault on the same origin", async ({
  page: first,
  context,
}) => {
  test.setTimeout(60_000);
  await ready;
  const second = await context.newPage();
  const accounts = [
    { ...user, username: "first", displayName: "First Account" },
    {
      ...user,
      id: "01994860-38b2-7123-8316-78234be12231",
      username: "second",
      displayName: "Second Account",
    },
  ];
  const [firstUser, secondUser] = accounts;
  const firstVault = await encryption(first, undefined, firstUser);
  await encryption(second, undefined, secondUser);
  const password = "same-origin fixture password";
  const serverSetup = server.createSetup();
  const records = new Map(
    accounts.map(({ username }) => {
      const initial = client.startRegistration({ password });
      const reply = server.createRegistrationResponse({
        serverSetup,
        userIdentifier: username,
        registrationRequest: initial.registrationRequest,
      });
      const { registrationRecord } = client.finishRegistration({
        password,
        clientRegistrationState: initial.clientRegistrationState,
        ...reply,
      });
      return [username, registrationRecord];
    })
  );
  const expiresAt = new Date(Date.now() + 120_000).toISOString();
  const pending = new Map<string, string>();
  const completed: string[] = [];
  const departed: string[] = [];
  const secondLoginReady = Promise.withResolvers<void>();
  const finishSecondLogin = Promise.withResolvers<void>();

  await context.route("**/web/api/auth/opaque/login/*", async (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.postData()).not.toContain(password);
    const body = request.postDataJSON();
    if (new URL(request.url()).pathname.endsWith("/start")) {
      const registrationRecord = records.get(body.username);
      if (!registrationRecord) return route.fulfill({ status: 401 });
      const login = server.startLogin({
        serverSetup,
        userIdentifier: body.username,
        registrationRecord,
        startLoginRequest: body.credentialRequest,
      });
      pending.set(body.username, login.serverLoginState);
      return route.fulfill({
        json: {
          data: { login: body.username, credentialResponse: login.loginResponse, expiresAt },
        },
      });
    }
    const profile = accounts.find(({ username }) => username === body.login);
    const serverLoginState = pending.get(body.login);
    if (!profile || !serverLoginState) return route.fulfill({ status: 401 });
    pending.delete(body.login);
    const { sessionKey } = server.finishLogin({
      serverLoginState,
      finishLoginRequest: body.credentialFinalization,
    });
    expect(body.serverProof).toBe(bound(new URL(request.url()).origin, sessionKey));
    if (profile.username === secondUser.username) {
      secondLoginReady.resolve();
      await finishSecondLogin.promise;
    }
    completed.push(profile.username);
    return route.fulfill({
      headers: {
        "set-cookie": `fixture_session=${profile.username}; Path=/; HttpOnly; SameSite=Strict`,
      },
      json: { data: { user: profile, expiresAt } },
    });
  });
  const held = Promise.withResolvers<void>();
  function sessionRoutes(page: Page, holdFirstCookie = false) {
    return Promise.all([
      page.route("**/web/api/auth/setup", (route) =>
        route.fulfill({
          json: {
            data: {
              needsSetup: false,
              registration: "off",
              methods: ["password"],
              passwordMinLength: 15,
              passwordRecovery: false,
              administratorPasswordEnrollment: true,
              administratorMfaReset: false,
              emailCaptcha: false,
              endToEndByDefault: false,
              accessTokenChoice: false,
            },
          },
        })
      ),
      page.route("**/web/api/auth/me", async (route) => {
        const cookie = (await route.request().allHeaders()).cookie?.match(
          /\bfixture_session=(\w+)/
        )?.[1];
        // The second tab opened as a guest. Hold its recheck of the first cookie until
        // its own pending sign-in replaces that cookie. The normal session code ignores the stale reply.
        if (holdFirstCookie && cookie === firstUser.username) await held.promise;
        const profile = accounts.find(({ username }) => username === cookie);
        return profile
          ? route.fulfill({ json: { data: profile } })
          : route.fulfill({ status: 401 });
      }),
      page.route("**/web/api/auth/logout", async (route) => {
        const cookie = (await route.request().allHeaders()).cookie?.match(
          /\bfixture_session=(\w+)/
        )?.[1];
        if (cookie) departed.push(cookie);
        return route.fulfill({
          status: 204,
          headers: {
            "set-cookie": "fixture_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict",
          },
        });
      }),
    ]);
  }

  async function signIn(page: Page, username: string) {
    await page.getByLabel("Username").fill(username);
    await page.getByLabel("Password", { exact: true }).fill(password);
    await page.getByRole("button", { name: "Sign In", exact: true }).click();
  }

  function keptOwners(page: Page): Promise<string[]> {
    return page.evaluate(
      () =>
        new Promise((resolve, reject) => {
          const open = indexedDB.open("rsauth-kept");
          open.onerror = () => reject(open.error);
          open.onsuccess = () => {
            const db = open.result;
            if (!db.objectStoreNames.contains("kept")) {
              db.close();
              resolve([]);
              return;
            }
            const list = db.transaction("kept").objectStore("kept").getAll();
            list.onerror = () => reject(list.error);
            list.onsuccess = () => {
              resolve(
                list.result
                  .filter((entry) => entry.sealed)
                  .map((entry) => entry.account)
                  .sort()
              );
              db.close();
            };
          };
        })
    );
  }

  await Promise.all([sessionRoutes(first), sessionRoutes(second, true)]);
  try {
    await Promise.all([first.goto("/"), second.goto("/")]);
    await expect(second.getByRole("heading", { name: "Sign In" })).toBeVisible();
    await signIn(second, secondUser.username);
    await secondLoginReady.promise;
    await signIn(first, firstUser.username);
    await expect(first.getByRole("button", { name: "First Account menu" })).toBeVisible({
      timeout: 15_000,
    });
    await expect.poll(() => keptOwners(first)).toEqual([firstUser.id]);
    await first.close();

    finishSecondLogin.resolve();
    await expect(second.getByRole("button", { name: "Second Account menu" })).toBeVisible({
      timeout: 15_000,
    });
    held.resolve();
    await expect.poll(() => keptOwners(second)).toEqual([firstUser.id, secondUser.id]);
    await second.getByRole("button", { name: "Second Account menu" }).click();
    await second.getByRole("button", { name: "Sign Out", exact: true }).click();
    await expect(second.getByRole("heading", { name: "Sign In" })).toBeVisible();
    expect(completed).toEqual(["first", "second"]);
    expect(departed).toEqual(["second"]);
    await expect.poll(() => keptOwners(second)).toEqual([firstUser.id]);
    await second.close();

    const returning = await context.newPage();
    await encryption(returning, firstVault, firstUser);
    await sessionRoutes(returning);
    let serverOpens = 0;
    await returning.route("**/web/api/auth/vault/open", (route) => {
      serverOpens++;
      return route.abort();
    });
    await returning.goto("/");
    await signIn(returning, firstUser.username);
    await expect(returning.getByRole("button", { name: "First Account menu" })).toBeVisible({
      timeout: 15_000,
    });
    expect(serverOpens).toBe(0);
  } finally {
    finishSecondLogin.resolve();
    held.resolve();
  }
});

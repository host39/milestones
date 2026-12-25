const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { readFileSync, writeFileSync } = require("node:fs");
const { client, ready } = require("@serenity-kit/opaque");

const baseUrl = new URL(process.argv[2]);
assert.equal(baseUrl.hostname, "127.0.0.1", "Use a disposable local stack");
const setupToken = process.env.AUTH_SETUP_TOKEN;
assert.ok(setupToken, "Use the setup token generated for the disposable stack");
const origin = process.env.WEB_ORIGIN;
assert.ok(origin, "Set WEB_ORIGIN to the public URL of the stack");

const username = "smoke_admin";
const password = "disposable compose smoke password";
const administrator = "192.0.2.2";
const visitor = "192.0.2.1";
const attachment = "Backup and restore fixture.\n";

async function submit(path, address, body, expected) {
  const response = await fetch(new URL(`/api/auth/opaque/${path}`, baseUrl), {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Forwarded-For": address,
    },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(5_000),
  });
  const payload = await response.json();
  assert.equal(response.status, expected, `${path}: ${payload.code ?? response.statusText}`);
  return payload;
}

async function checkSignIn() {
  await ready;
  const { clientRegistrationState, registrationRequest } = client.startRegistration({ password });
  const {
    data: { registration, registrationResponse },
  } = await submit("register/start", administrator, { username, registrationRequest }, 200);
  const { registrationRecord } = client.finishRegistration({
    clientRegistrationState,
    registrationResponse,
    password,
  });
  await submit(
    "register/finish",
    administrator,
    { registration, registrationRecord, displayName: "Smoke Administrator", setupToken },
    201
  );

  const { startLoginRequest: failedRequest } = client.startLogin({ password: "wrong password" });
  for (let attempt = 0; attempt < 40; attempt++) {
    await submit(
      "login/start",
      visitor,
      { username: `unknown_${attempt}`, credentialRequest: failedRequest },
      attempt < 30 ? 200 : 429
    );
  }

  return signIn();
}

async function signIn() {
  const { clientLoginState, startLoginRequest } = client.startLogin({ password });
  const {
    data: { login, credentialResponse },
  } = await submit(
    "login/start",
    administrator,
    { username, credentialRequest: startLoginRequest },
    200
  );
  const accepted = client.finishLogin({
    clientLoginState,
    loginResponse: credentialResponse,
    password,
  });
  assert.ok(accepted, "The registered account can prove its password");
  const serverProof = createHash("sha256")
    .update(`${origin}\n${accepted.sessionKey}`)
    .digest("base64url");
  const { data } = await submit(
    "login/finish",
    administrator,
    { login, credentialFinalization: accepted.finishLoginRequest, serverProof },
    200
  );
  assert.equal(data.user.role, "administrator");
  return data.token;
}

async function api(path, token, options, expected) {
  const response = await fetch(new URL(path, baseUrl), {
    ...options,
    headers: {
      ...options.headers,
      Authorization: `Bearer ${token}`,
    },
    signal: AbortSignal.timeout(5_000),
  });
  assert.equal(response.status, expected, path);
  return response;
}

async function saveFixture(path, token) {
  const goal = await api(
    "/api/v1/goals",
    token,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ title: "Recovery fixture" }),
    },
    201
  );
  const goalPath = goal.headers.get("location");
  assert.ok(goalPath?.startsWith("/api/v1/goals/"));
  const form = new FormData();
  form.append("file", new Blob([attachment], { type: "text/plain" }), "recovery.txt");
  const file = await api(`${goalPath}/attachments`, token, { method: "POST", body: form }, 201);
  const download = file.headers.get("location");
  assert.ok(download?.startsWith(`${goalPath}/attachments/`));
  writeFileSync(path, JSON.stringify({ token, goalPath, download }), { flag: "wx", mode: 0o600 });
}

async function checkRecovery(path) {
  await ready;
  const fixture = JSON.parse(readFileSync(path, "utf8"));
  await api(fixture.goalPath, fixture.token, {}, 401);
  const token = await signIn();
  const goal = await api(fixture.goalPath, token, {}, 200);
  assert.equal((await goal.json()).data.title, "Recovery fixture");
  const response = await api(fixture.download, token, {}, 200);
  assert.equal(await response.text(), attachment);
}

const [action, fixture] = process.argv.slice(3);
const check =
  action === "restore"
    ? checkRecovery(fixture)
    : checkSignIn().then((token) => action === "backup" && saveFixture(fixture, token));
check.catch((error) => {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
});

const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { readFileSync, writeFileSync } = require("node:fs");
const { client, ready } = require("@serenity-kit/opaque");
const { openDevice } = require("./check-compose-device.cjs");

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
const laterName = "added-after-backup.txt";
const goals = "/api/v1/goals";
const [action, fixture, directory] = process.argv.slice(3);
if (action)
  assert.ok(fixture && directory, "Supply a fixture path and the prebuilt device directory");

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
  const { id, displayName: name } = data.user;
  return { token: data.token, account: { id, name, username } };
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

function device(session, state) {
  return openDevice({ directory, baseUrl, ...session, state });
}

function deviceReply([status, headers, body], expected) {
  assert.equal(status, expected, "Device planning response");
  return new Response(body, { status, headers: JSON.parse(headers) });
}

async function addGoal(engine, title) {
  const response = deviceReply(
    await engine.request("POST", goals, "[]", JSON.stringify({ title })),
    201
  );
  const path = response.headers.get("location");
  assert.ok(path?.startsWith(`${goals}/`));
  return path;
}

async function upload(engine, goal, name, contents) {
  const path = `${goal}/attachments`;
  const response = deviceReply(
    await engine.upload(path, name, "text/plain", new TextEncoder().encode(contents)),
    201
  );
  const {
    data: { id },
  } = await response.json();
  return id;
}

function writeFixture(path, state, flag) {
  writeFileSync(path, JSON.stringify(state), { flag, mode: 0o600 });
}

function fileRecord(state, id) {
  return Object.values(state.copies)
    .flatMap((spaces) => Object.values(spaces))
    .flat()
    .find((record) => record.kind === "attachment" && record.id === id);
}

async function saveFixture(path, session) {
  await api(goals, session.token, {}, 404);
  const state = { copies: {} };
  const engine = await device(session, state);
  const goal = await addGoal(engine, "Recovery fixture");
  const file = await upload(engine, goal, "recovery.txt", attachment);
  await engine.sync();
  writeFixture(path, { session, goal, file, state }, "wx");
}

async function addAfterBackup(path) {
  const saved = JSON.parse(readFileSync(path, "utf8"));
  const engine = await device(saved.session, saved.state);
  saved.later = await upload(
    engine,
    saved.goal,
    laterName,
    "This file was added after the snapshot.\n"
  );
  await engine.sync();
  assert.ok(
    fileRecord(saved.state, saved.later),
    "the later attachment metadata is kept on the device"
  );
  writeFixture(path, saved, "w");
}

async function checkRecovery(path) {
  await ready;
  const saved = JSON.parse(readFileSync(path, "utf8"));
  const laterRecord = fileRecord(saved.state, saved.later);
  assert.ok(laterRecord, "the returning device has the later attachment metadata");
  await api("/api/auth/me", saved.session.token, {}, 401);
  const session = await signIn();
  assert.equal(session.account.id, saved.session.account.id);
  const returning = await device(session, saved.state);
  await returning.sync();
  const goal = deviceReply(await returning.request("GET", saved.goal, "[]"), 200);
  assert.equal((await goal.json()).data.title, "Recovery fixture");
  const [name, , bytes] = await returning.download(`${saved.goal}/attachments/${saved.file}`);
  assert.equal(name, "recovery.txt");
  assert.deepEqual(bytes, new TextEncoder().encode(attachment));
  const notices = JSON.parse(await returning.problems());
  assert.ok(
    notices.some((notice) => notice.code === "FILE_MISSING" && notice.title === laterName),
    "the restored device names the missing attachment"
  );
  assert.deepEqual(fileRecord(saved.state, saved.later), laterRecord);

  const newGoal = await addGoal(returning, "Work after recovery");
  const fresh = await device(session, { copies: {} });
  const current = deviceReply(await fresh.request("GET", newGoal, "[]"), 200);
  assert.equal((await current.json()).data.title, "Work after recovery");
}

async function check() {
  switch (action) {
    case "backup":
      return saveFixture(fixture, await checkSignIn());
    case "after-backup":
      return addAfterBackup(fixture);
    case "restore":
      return checkRecovery(fixture);
    case undefined:
      return checkSignIn();
    default:
      throw new Error("Unknown Compose sign-in check action");
  }
}

check().catch((error) => {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
});

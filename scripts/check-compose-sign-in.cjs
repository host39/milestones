const assert = require("node:assert/strict");
const { client, ready } = require("@serenity-kit/opaque");

const baseUrl = new URL(process.argv[2]);
assert.equal(baseUrl.hostname, "127.0.0.1", "Use a disposable local stack");
const setupToken = process.env.AUTH_SETUP_TOKEN;
assert.ok(setupToken, "Use the setup token generated for the disposable stack");

const username = "smoke_admin";
const password = "disposable compose smoke password";
const administrator = "192.0.2.2";
const visitor = "192.0.2.1";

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
  const { data } = await submit(
    "login/finish",
    administrator,
    { login, credentialFinalization: accepted.finishLoginRequest },
    200
  );
  assert.equal(data.user.role, "administrator");
}

checkSignIn().catch((error) => {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
});

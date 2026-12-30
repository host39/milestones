const assert = require("node:assert/strict");
const { randomUUID } = require("node:crypto");
const { once } = require("node:events");
const { createServer } = require("node:http");
const { request } = require("node:https");
const { Readable } = require("node:stream");
const { auth } = require("@modelcontextprotocol/sdk/client/auth.js");
const { Client } = require("@modelcontextprotocol/sdk/client/index.js");
const {
  StreamableHTTPClientTransport,
} = require("@modelcontextprotocol/sdk/client/streamableHttp.js");

function fixtureFetch(origin, port, ca) {
  return async (input, init) => {
    const outgoing = new Request(input, init);
    const url = new URL(outgoing.url);
    assert.equal(url.origin, origin.origin, "Use only the disposable fixture origin");
    const body = outgoing.body ? Buffer.from(await outgoing.arrayBuffer()) : undefined;
    return new Promise((resolve, reject) => {
      // Keep the original hostname and certificate verification on the fixture's mapped port.
      const socket = request(
        {
          hostname: "127.0.0.1",
          servername: origin.hostname,
          port,
          path: url.pathname + url.search,
          method: outgoing.method,
          headers: { ...Object.fromEntries(outgoing.headers), host: origin.host },
          ca,
          signal: AbortSignal.any([outgoing.signal, AbortSignal.timeout(10_000)]),
        },
        (incoming) => {
          const status = incoming.statusCode;
          const body = [204, 205, 304].includes(status) ? null : Readable.toWeb(incoming);
          resolve(new Response(body, { status, headers: incoming.headers }));
        }
      );
      socket.once("error", reject);
      socket.end(body);
    });
  };
}

async function verifyMcp(page, origin, port, ca) {
  const title = "MCP SDK fixture";
  await page.getByRole("button", { name: "New", exact: true }).click();
  await page.getByText("New Project", { exact: true }).click();
  await page.getByLabel("Project Name").fill(title);
  const [saved] = await Promise.all([
    page.waitForResponse(
      (response) =>
        new URL(response.url()).pathname === "/web/api/v1/sealed/changes" &&
        response.request().method() === "POST"
    ),
    page.getByRole("button", { name: "Create Project", exact: true }).click(),
  ]);
  assert.ok(saved.ok(), `The browser saved the sealed project (${saved.status()})`);
  await page.getByRole("heading", { name: title, exact: true }).waitFor();
  const projectId = new URL(page.url()).hash.match(/^#\/projects\/([^/]+)/)?.[1];
  assert.ok(projectId, "The browser opened the new project");

  const callback = createServer((_request, response) => response.end("Milestones fixture"));
  await once(callback.listen(0, "127.0.0.1"), "listening");
  const redirectUrl = `http://127.0.0.1:${callback.address().port}/callback`;
  const oauthState = randomUUID();
  const serverUrl = new URL("/mcp", origin);
  const fetchFn = fixtureFetch(origin, port, ca);
  let registration;
  let tokens;
  let verifier;
  let authorization;
  const authProvider = {
    redirectUrl,
    clientMetadata: {
      client_name: "Milestones SDK smoke check",
      redirect_uris: [redirectUrl],
      token_endpoint_auth_method: "none",
    },
    state: () => oauthState,
    clientInformation: () => registration,
    saveClientInformation: (value) => {
      registration = value;
    },
    tokens: () => tokens,
    saveTokens: (value) => {
      tokens = value;
    },
    codeVerifier: () => verifier,
    saveCodeVerifier: (value) => {
      verifier = value;
    },
    redirectToAuthorization: (url) => {
      authorization = url;
    },
  };
  const client = new Client({ name: "milestones-smoke", version: "1.0.0" });
  try {
    assert.equal(await auth(authProvider, { serverUrl, scope: "read", fetchFn }), "REDIRECT");
    assert.equal(authorization.origin, origin.origin);
    assert.equal(authorization.searchParams.get("code_challenge_method"), "S256");
    const consent = await page.context().newPage();
    await consent.goto(authorization.href);
    await Promise.all([
      consent.waitForURL((url) => url.href.startsWith(`${redirectUrl}?`)),
      consent.getByRole("button", { name: "Allow", exact: true }).click(),
    ]);
    const reply = new URL(consent.url());
    assert.ok(reply.searchParams.get("state") === oauthState, "OAuth state matched");
    const authorizationCode = reply.searchParams.get("code");
    assert.ok(authorizationCode, "Milestones issued an OAuth authorization code");
    const transport = new StreamableHTTPClientTransport(serverUrl, {
      authProvider,
      fetch: fetchFn,
    });
    await transport.finishAuth(authorizationCode);
    assert.equal(tokens.scope, "read");
    await client.connect(transport);
    const { tools } = await client.listTools();
    assert.ok(
      tools.some(({ name }) => name === "get_project"),
      "The SDK discovered get_project"
    );
    const result = await client.callTool({ name: "get_project", arguments: { projectId } });
    assert.ok(!result.isError && result.content[0]?.type === "text", "The SDK read a project");
    assert.equal(JSON.parse(result.content[0].text).title, title);
  } finally {
    callback.closeAllConnections();
    callback.close();
    await client.close();
  }
  console.log("Verified Milestones OAuth consent and a project read through the official MCP SDK.");
}

module.exports = { verifyMcp };

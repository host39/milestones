const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { chromium } = require("playwright-core");
const { verifyMcp } = require("./check-compose-mcp.cjs");

const [executablePath, port, forwardAccount, cookieJar, caFile] = process.argv.slice(2);
const origin = new URL(process.env.WEB_ORIGIN);
const issuer = new URL(process.env.AUTHELIA_ORIGIN);
assert(executablePath && /^\d+$/.test(port) && forwardAccount && cookieJar && caFile);

function providerCookies() {
  const cookies = [];
  for (const line of readFileSync(cookieJar, "utf8").split("\n")) {
    const httpOnly = line.startsWith("#HttpOnly_");
    if (!line || (line.startsWith("#") && !httpOnly)) continue;
    const [domain, , path, secure, expires, name, value] = line
      .replace(/^#HttpOnly_/, "")
      .split("\t");
    assert(domain && path && name && value && secure === "TRUE", "invalid fixture provider cookie");
    cookies.push({
      domain,
      path,
      secure: true,
      httpOnly,
      expires: Number(expires) || -1,
      name,
      value,
    });
  }
  assert(cookies.length > 0, "Authelia issued a provider cookie");
  return cookies;
}

async function verify() {
  const mappings = [origin.hostname, issuer.hostname].map(
    (host) => `MAP ${host} 127.0.0.1:${port}`
  );
  const browser = await chromium.launch({
    executablePath,
    args: [`--host-resolver-rules=${mappings.join(", ")}`, "--no-proxy-server"],
  });
  try {
    const context = await browser.newContext();
    // Load only the existing provider session. Milestones still performs its
    // browser authorization and code exchange to open a separate session.
    await context.addCookies(providerCookies());
    const page = await context.newPage();
    page.setDefaultTimeout(15_000);

    await page.goto(origin.href);
    await page.getByRole("link", { name: "Sign In with Authelia" }).click();
    const authorization = page.waitForRequest((request) => {
      const url = new URL(request.url());
      return url.origin === issuer.origin && url.searchParams.get("response_type") === "code";
    });
    const token = page.waitForResponse(
      (response) => response.url() === new URL("/api/oidc/token", issuer).href
    );
    const session = page.waitForResponse(
      (response) => response.url() === new URL("/web/api/auth/oidc/session", origin).href
    );
    const [requested, exchanged, signedIn] = await Promise.all([
      authorization,
      token,
      session,
      page.getByRole("button", { name: "Continue to Provider" }).click(),
    ]);
    assert.equal(new URL(requested.url()).searchParams.get("code_challenge_method"), "S256");
    assert.equal(exchanged.status(), 200, "Authelia exchanged the authorization code");
    assert.equal(signedIn.status(), 200, "Milestones opened the OIDC session");
    await page.waitForURL(origin.href);
    const cookies = await page.context().cookies(origin.href);
    assert(
      cookies.some(
        (cookie) => cookie.name === "__Host-milestones" && cookie.secure && cookie.httpOnly
      ),
      "Milestones set a Secure, HttpOnly cookie"
    );

    await verifyMcp(page, origin, port, readFileSync(caFile));

    const result = await page.evaluate(async () => {
      const me = await fetch("/web/api/auth/me");
      const account = me.ok ? (await me.json()).data : null;
      const logout = await fetch("/web/api/auth/logout", {
        method: "POST",
        headers: { "X-Milestones-CSRF": "1" },
      });
      const after = await fetch("/web/api/auth/me");
      return { account, logout: logout.status, after: after.status };
    });
    assert(result.account?.id && result.account.pending === false, "OIDC account is active");
    assert.notEqual(
      result.account.id,
      forwardAccount,
      "OIDC and forward auth use distinct accounts"
    );
    assert.equal(result.logout, 204, "local sign-out succeeded");
    assert.equal(result.after, 401, "the former session cannot read the account");
  } finally {
    await browser.close();
  }
  console.log("Verified Authelia browser OIDC, S256 PKCE, session cookie and sign-out.");
}

verify().catch((error) => {
  console.error(error.message.replace(/([?&](?:code|state|nonce)=)[^\s&#"']+/g, "$1[redacted]"));
  process.exitCode = 1;
});

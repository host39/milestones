import {
  authRoutes,
  bindToServer,
  oidcSessionRequestSchema,
  setupStatusBodySchema,
} from "@rsauth/contracts";
import { completeProviderSignIn, request, sessionBody } from "@web/auth/api";
import { oidcCallback } from "@web/auth/oidc-paths";
import * as oauth from "oauth4webapi";
import { z } from "zod";

const storageKey = "milestones.oidc-flow";
const flowLifetime = 10 * 60 * 1000;
const serverSchema = z.object({
  issuer: z.url(),
  authorization_endpoint: z.url(),
  token_endpoint: z.url(),
  authorization_response_iss_parameter_supported: z.boolean().optional(),
  id_token_signing_alg_values_supported: z.array(z.string()).optional(),
});
const flowSchema = z.object({
  server: serverSchema,
  clientId: z.string().min(1),
  state: z.string().min(1),
  nonce: z.string().min(1),
  verifier: z.string().min(43).max(128),
  startedAt: z.number().int(),
  accountLabel: z.string().max(32),
});

async function provider() {
  const response = await request(authRoutes.setup);
  const { data } = setupStatusBodySchema.parse(await response.json());
  if (data.needsSetup || !data.methods.includes("oidc") || !data.oidc) {
    throw new Error("OIDC is unavailable.");
  }
  return data.oidc;
}

function validateServer(server: z.infer<typeof serverSchema>, issuer: string) {
  const authority = new URL(issuer);
  if (authority.protocol !== "https:" || server.issuer !== issuer) {
    throw new Error("Invalid OIDC issuer.");
  }
  for (const address of [server.authorization_endpoint, server.token_endpoint]) {
    const endpoint = new URL(address);
    if (
      endpoint.origin !== authority.origin ||
      endpoint.username ||
      endpoint.password ||
      endpoint.hash
    ) {
      throw new Error("Invalid OIDC endpoint.");
    }
  }
  return server;
}

const transport = {
  signal: () => AbortSignal.timeout(15_000),
  [oauth.customFetch]: (url: string, options: RequestInit) =>
    fetch(url, { ...options, credentials: "omit", referrerPolicy: "no-referrer" }),
};

const redirectUri = () => new URL(oidcCallback, location.origin).href;

export async function startOidc(accountLabel: string) {
  sessionStorage.removeItem(storageKey);
  const { issuer, clientId } = await provider();
  const issuerUrl = new URL(issuer);
  const response = await oauth.discoveryRequest(issuerUrl, { ...transport, algorithm: "oidc" });
  const discovery = await oauth.processDiscoveryResponse(issuerUrl, response);
  const server = validateServer(serverSchema.parse(discovery), issuer);
  const flow = {
    server,
    clientId,
    state: oauth.generateRandomState(),
    nonce: oauth.generateRandomNonce(),
    verifier: oauth.generateRandomCodeVerifier(),
    startedAt: Date.now(),
    accountLabel,
  };
  const target = new URL(server.authorization_endpoint);
  target.search = new URLSearchParams({
    response_type: "code",
    client_id: clientId,
    redirect_uri: redirectUri(),
    scope: "openid profile email",
    state: flow.state,
    nonce: await bindToServer(location.origin, flow.nonce),
    code_challenge: await oauth.calculatePKCECodeChallenge(flow.verifier),
    code_challenge_method: "S256",
  }).toString();
  sessionStorage.setItem(storageKey, JSON.stringify(flow));
  location.replace(target.href);
}

export async function finishOidc() {
  const callback = new URL(location.href);
  history.replaceState(null, "", oidcCallback);
  const saved = sessionStorage.getItem(storageKey);
  sessionStorage.removeItem(storageKey);
  if (!saved) throw new Error("OIDC sign-in was not started here.");
  const flow = flowSchema.parse(JSON.parse(saved));
  const age = Date.now() - flow.startedAt;
  if (age < 0 || age > flowLifetime) throw new Error("OIDC sign-in expired.");

  const { issuer, clientId } = await provider();
  if (flow.clientId !== clientId) throw new Error("OIDC settings changed.");
  const server = validateServer(flow.server, issuer);
  const client: oauth.Client = { client_id: clientId };
  const params = oauth.validateAuthResponse(server, client, callback, flow.state);
  const tokenResponse = await oauth.authorizationCodeGrantRequest(
    server,
    client,
    oauth.None(),
    params,
    redirectUri(),
    flow.verifier,
    transport
  );
  const { id_token: idToken } = await oauth.processAuthorizationCodeResponse(
    server,
    client,
    tokenResponse,
    { expectedNonce: await bindToServer(location.origin, flow.nonce), requireIdToken: true }
  );
  const body = oidcSessionRequestSchema.parse({ idToken, nonce: flow.nonce });
  const session = await request(authRoutes.oidcSession, body);
  if (session.status !== 200) throw new Error("OIDC sign-in failed.");
  const { data } = sessionBody.parse(await session.json());
  await completeProviderSignIn("oidc", flow.accountLabel, data.user.id);
  location.replace("/");
}

import { readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "..");
const apps = ["api", "apk", "dap", "ipa", "mcp", "web"];
const sources = [
  ...apps.map((app) => `apps/${app}/src`),
  ...["apk", "dap", "ipa"].map((app) => `apps/${app}/tauri.conf.json`),
  "apps/web/rsbuild.config.ts",
  "packages",
];
const manifests = ["package.json", "Cargo.toml", "packages/native/Cargo.toml"];
for (const app of apps) {
  manifests.push(`apps/${app}/package.json`, `apps/${app}/Cargo.toml`);
}

const ignored = new Set(["dist", "generated", "node_modules", "pkg", "target", "testing", "tests"]);
const source = /\.(?:css|html|js|json|mjs|rs|svg|ts|tsx)$/;
const hardcodedUrl = /(?:https?|wss?):\/\/([\w.-]+)/g;
const localHost = /^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|ipc\.localhost)$/;
const formatIdentifier = /^(?:schemas\.android\.com|schema\.tauri\.app|www\.w3\.org)$/;
const exampleHost = /(?:^|\.)example\.com$/;
const providerModule = path.join("apps", "api", "src", "config", "provider.rs");
const providerOrigins = new Set(["https://api.openai.com", "https://api.anthropic.com"]);
const tracking =
  /sentry|posthog|mixpanel|amplitude|segment|datadog|bugsnag|logrocket|hotjar|google-analytics|gtag|firebase|crashlytics|newrelic|opentelemetry-otlp|appcenter|countly|plausible|matomo|umami/i;

function files(entry) {
  const full = path.join(root, entry);
  if (statSync(full).isDirectory()) {
    return readdirSync(full)
      .filter((name) => !ignored.has(name))
      .flatMap((name) => files(path.join(entry, name)));
  }
  return source.test(entry) && !/\.test\.[jt]sx?$/.test(entry) ? [entry] : [];
}

const problems = [];
for (const file of sources.flatMap(files)) {
  const lines = readFileSync(path.join(root, file), "utf8").split("\n");
  for (const [index, line] of lines.entries()) {
    for (const match of line.matchAll(hardcodedUrl)) {
      const [url, host] = match;
      if (localHost.test(host) || formatIdentifier.test(host) || exampleHost.test(host)) continue;
      // Only the operator-enabled provider's fixed HTTPS origin literal is exempt.
      if (
        file === providerModule &&
        providerOrigins.has(url) &&
        line.slice(match.index - 1, match.index + url.length + 1) === `"${url}"`
      )
        continue;
      problems.push(`${file}:${index + 1}: unexpected external host ${host}`);
    }
  }
}

for (const file of manifests) {
  let contents;
  try {
    contents = readFileSync(path.join(root, file), "utf8");
  } catch (error) {
    if (error.code === "ENOENT") continue;
    throw error;
  }
  for (const [index, line] of contents.split("\n").entries()) {
    const name = line.match(/^\s*"?([@\w./-]+)"?\s*[:=]/)?.[1];
    if (name && tracking.test(name)) {
      problems.push(`${file}:${index + 1}: tracking dependency ${name}`);
    }
  }
}

if (problems.length > 0) {
  for (const problem of problems) process.stderr.write(`${problem}\n`);
  process.exitCode = 1;
}

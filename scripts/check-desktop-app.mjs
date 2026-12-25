// Uses an installed desktop app the way a person does, against a real server on this computer
// (`.github/workflows/desktop.yml`). No tool can click in WKWebView, so the HTTPS proxy in front of
// the server adds `scripts/desktop-app-page.js` to the page, which does it and reports back.
//
//   node scripts/check-desktop-app.mjs certificate            writes a certificate to trust
//   node scripts/check-desktop-app.mjs <step> <app> [server]  runs one step
//
// Steps, in order: `sample`, `sign-in`, `signed-in`, `signed-out`. They share `target/desktop-app`,
// the app's own settings and the database of the `DB_*` variables, so the app can be upgraded in
// between.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { createServer } from "node:https";
import { homedir } from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const root = path.resolve(import.meta.dirname, "..");
const run = path.join(root, "target/desktop-app");
const [key, certificate] = ["key.pem", "certificate.pem"].map((name) => path.join(run, name));
const origin = "https://localhost:8443";
const api = { host: "127.0.0.1", port: 3000 };
const { platform } = process;
const settings = path.join(
  {
    win32: process.env.APPDATA ?? "",
    darwin: path.join(homedir(), "Library/Application Support"),
  }[platform] ?? path.join(homedir(), ".config"),
  "app.milestones"
);

function output(command, ...args) {
  try {
    return execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return "";
  }
}

async function until(what, check, seconds = 60) {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(500)) {
    const value = await check();
    if (value) return value;
  }
  throw new Error(`Timed out: ${what}`);
}

const app = {
  running: () =>
    platform === "win32"
      ? output("tasklist", "/FI", "IMAGENAME eq milestones.exe").includes("milestones.exe")
      : output("pgrep", "-x", "milestones") !== "",
  windows: () =>
    ({
      win32: () => output("powershell", "-Command", "(Get-Process milestones).MainWindowTitle"),
      darwin: () =>
        output(
          "osascript",
          "-e",
          'tell application "System Events" to get name of windows of process "milestones"'
        ),
    })[platform]?.() ?? output("xdotool", "search", "--onlyvisible", "--name", "^Milestones$"),
  open(program) {
    assert(!this.running(), "Milestones is already running");
    const [command, ...args] = platform === "darwin" ? ["open", program] : [program];
    spawn(command, args, { stdio: "inherit" }).on("error", (error) => {
      throw error;
    });
  },
  async close() {
    if (platform === "darwin") output("osascript", "-e", 'quit app "Milestones"');
    else if (platform === "linux") output("pkill", "-x", "milestones");
    const closed = () => {
      // One window at a time: the app ends with the last one.
      if (platform === "win32")
        output("powershell", "-Command", "(Get-Process milestones).CloseMainWindow()");
      return !this.running();
    };
    await until("closing the app", closed, 20);
  },
};

/** The API with the built web app, and secrets that stay the same in every step. */
async function startServer(program) {
  execFileSync(program, ["setup"], { cwd: run });
  const secrets = readFileSync(path.join(run, ".env"), "utf8")
    .trim()
    .split("\n")
    .map((line) => line.split(/=(.*)/s).slice(0, 2));
  const env = {
    ...Object.fromEntries(secrets),
    ...process.env,
    ENVIRONMENT: "local",
    HOST: api.host,
    PORT: String(api.port),
    LOG_LEVEL: "warn",
    WEB_ORIGIN: origin,
    WEB_ROOT: path.join(root, "apps/web/dist"),
    AUTH_METHODS: "password",
    AUTH_PUBLIC_URL: origin,
  };
  const server = spawn(program, { env, stdio: "inherit" });
  await until("starting the server", async () => {
    assert.equal(server.exitCode, null, "The server stopped");
    return fetch(`http://${api.host}:${api.port}/health/ready`).then(
      (response) => response.ok,
      () => false
    );
  });
  return { server, setupToken: env.AUTH_SETUP_TOKEN };
}

/** TLS for the server, the page script, and what that script reports. */
async function startProxy(step, setupToken) {
  const reports = [];
  const script = `<script defer src="/check/page.js" data-step="${step}" data-token="${setupToken}"></script>`;
  const proxy = createServer(
    { key: readFileSync(key), cert: readFileSync(certificate) },
    async (incoming, outgoing) => {
      if (incoming.url === "/check/page.js") {
        outgoing.setHeader("content-type", "text/javascript");
        return outgoing.end(readFileSync(path.join(import.meta.dirname, "desktop-app-page.js")));
      }
      if (incoming.url === "/check/report") {
        reports.push(JSON.parse(Buffer.concat(await incoming.toArray()).toString()));
        return outgoing.end();
      }
      const headers = { ...incoming.headers };
      const page = headers.accept?.includes("text/html");
      if (page)
        for (const name of ["accept-encoding", "if-none-match", "if-modified-since"])
          delete headers[name];
      const forward = request(
        { ...api, method: incoming.method, path: incoming.url, headers },
        async (response) => {
          if (!page) {
            outgoing.writeHead(response.statusCode, response.headers);
            return response.pipe(outgoing);
          }
          const html = Buffer.concat(await response.toArray()).toString();
          const { "content-length": _, ...rest } = response.headers;
          outgoing.writeHead(response.statusCode, rest);
          outgoing.end(html.replace("</head>", `${script}</head>`));
        }
      );
      forward.on("error", () => outgoing.destroy());
      outgoing.on("close", () => forward.destroy());
      incoming.pipe(forward);
    }
  );
  await new Promise((resolve) => proxy.listen(8443, "127.0.0.1", resolve));
  return {
    proxy,
    /** What the page reports under this name. */
    reported: (name) =>
      until(
        name,
        () => {
          const failure = reports.find((report) => report.error);
          assert(!failure, failure?.error);
          return reports.find((report) => report.name === name);
        },
        90
      ),
  };
}

async function check(step, program, serverProgram) {
  mkdirSync(run, { recursive: true });
  mkdirSync(settings, { recursive: true });
  const address = path.join(settings, "server");
  if (step === "sample") {
    rmSync(address, { force: true });
    app.open(program);
    // On Windows the title can first be that of the helper window that spots a second launch.
    const shown = platform === "linux" ? /./ : /^Milestones$/;
    await until("showing the window", () => shown.test(app.windows().trim()));
    return app.close();
  }

  writeFileSync(address, `${origin}\n`);
  const { server, setupToken } = await startServer(serverProgram);
  const { proxy, reported } = await startProxy(step, setupToken);
  try {
    app.open(program);
    const { visible } = await reported("opened");
    assert.equal(visible, true, "The page is not on screen");
    if (step === "signed-in") {
      // WebKitGTK opens windows only for a real click.
      if (platform !== "linux") await reported("second window");
      const { file } = await reported("download");
      const saved = path.join(homedir(), "Downloads", file);
      await until(`saving ${saved}`, () => existsSync(saved), 20);
      rmSync(saved);
    }
    await reported("done");
    await app.close();
  } finally {
    proxy.closeAllConnections();
    proxy.close();
    server.kill();
  }
}

const [step, program, serverProgram] = process.argv.slice(2);
if (step === "certificate") {
  mkdirSync(run, { recursive: true });
  execFileSync("openssl", [
    ...["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"],
    ...["-days", "7", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost"],
    ...["-addext", "extendedKeyUsage=serverAuth", "-keyout", key, "-out", certificate],
  ]);
  console.log(certificate);
} else {
  assert(["sample", "sign-in", "signed-in", "signed-out"].includes(step), `Unknown step ${step}`);
  await check(step, path.resolve(program), serverProgram && path.resolve(serverProgram));
  console.log(`${step}: passed`);
  // An app that did not close keeps its handle open.
  process.exit();
}

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { gzipSync } from "node:zlib";
import { defineConfig, type RsbuildConfig, type RsbuildPlugin } from "@rsbuild/core";
import { pluginReact } from "@rsbuild/plugin-react";

function sha256(data: string | Uint8Array) {
  return createHash("sha256").update(data).digest("hex");
}

function publicShell(): RsbuildPlugin {
  return {
    name: "milestones-public-shell",
    setup(api) {
      api.processAssets(
        { stage: "report", targets: ["web"] },
        ({ assets, compilation, sources }) => {
          const index = assets["index.html"];
          const icons = assets["manifest.webmanifest"];
          if (!index || !icons)
            throw new Error("The public Milestones shell is missing build output.");
          const manifest = JSON.stringify({
            ...JSON.parse(icons.source().toString()),
            id: "/",
            start_url: "/",
            scope: "/",
            short_name: "Milestones",
            display: "standalone",
            background_color: "#f8fafc",
            theme_color: "#f8fafc",
          });
          compilation.updateAsset("manifest.webmanifest", new sources.RawSource(manifest));

          const files = Object.keys(assets)
            .filter((name) => /^static\/.+\.[a-f0-9]{10}\.(?:js|css|woff2|svg|png)$/.test(name))
            .sort();
          const worker = readFileSync(path.join(import.meta.dirname, "src/pwa/worker.js"), "utf8");
          const marker = '"__MILESTONES_PWA_BUILD__"';
          if (!files.length || !worker.includes(marker))
            throw new Error("Invalid public shell build.");
          const entries = [
            ...index
              .source()
              .toString()
              .matchAll(/(?:src|href)="(\/static\/[^"]+\.(?:js|css))"/g),
          ].map((match) => match[1]);
          if (!entries.length)
            throw new Error("index.html names no script or style of this build.");
          const shellDigest = sha256(index.buffer());
          const version = sha256(
            JSON.stringify([
              sha256(worker),
              sha256(manifest),
              shellDigest,
              files.map((name) => [name, sha256(assets[name].buffer())]),
            ])
          );
          const build = { version, shellDigest, entries, assets: files.map((name) => `/${name}`) };
          const script = worker.replace(marker, () => JSON.stringify(build));
          compilation.emitAsset("pwa-worker.js", new sources.RawSource(script));
        }
      );
    },
  };
}

/** The server sends the module of encrypted accounts compressed, which saves most of its size. */
function compressedModules(): RsbuildPlugin {
  return {
    name: "milestones-compressed-modules",
    setup(api) {
      api.processAssets(
        { stage: "report", targets: ["web"] },
        ({ assets, compilation, sources }) => {
          for (const name of Object.keys(assets).filter((name) => name.endsWith(".wasm")))
            compilation.emitAsset(
              `${name}.gz`,
              new sources.RawSource(gzipSync(assets[name].buffer(), { level: 9 }))
            );
        }
      );
    },
  };
}

function httpsServer(): RsbuildConfig["server"] {
  const pem = readFileSync(path.join(import.meta.dirname, ".run/localhost.pem"));
  return {
    host: "127.0.0.1",
    https: { key: pem, cert: pem },
    strictPort: true,
    allowedHosts: [],
    cors: false,
    printUrls: ({ port }) => [`https://localhost:${port}`],
    proxy: [
      {
        pathFilter: (pathname) => pathname === "/web/api" || pathname.startsWith("/web/api/"),
        target: "http://127.0.0.1:3000",
        changeOrigin: false,
      },
    ],
  };
}

export default defineConfig(({ command }) => ({
  plugins: [
    pluginReact(),
    command === "build" && publicShell(),
    command === "build" && compressedModules(),
  ],
  html: {
    title: "Milestones",
    template: "./src/index.html",
    favicon: "../../docs/brand/icons/favicon.svg",
    appIcon: {
      name: "Milestones",
      icons: [
        {
          src: "../../docs/brand/icons/android-chrome-192.png",
          size: 192,
          target: "web-app-manifest",
        },
        {
          src: "../../docs/brand/icons/android-chrome-512.png",
          size: 512,
          target: "web-app-manifest",
        },
        {
          src: "../../docs/brand/icons/apple-touch-icon-180.png",
          size: 180,
          target: "apple-touch-icon",
        },
      ],
    },
    meta: { viewport: "width=device-width, initial-scale=1, viewport-fit=cover" },
    tags:
      process.env.NODE_ENV === "production"
        ? [
            {
              tag: "meta",
              head: true,
              append: false,
              attrs: {
                "http-equiv": "Content-Security-Policy",
                content:
                  "default-src 'self'; script-src 'self'; worker-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self' ipc: http://ipc.localhost; object-src 'none'; frame-src 'none'; base-uri 'self'; form-action 'none'",
              },
            },
          ]
        : [],
  },
  server: {
    port: 4000,
    ...(command === "dev" && process.env.MILESTONES_WEB_HTTPS === "1" ? httpsServer() : {}),
  },
  resolve: {
    alias: {
      "@web": path.join(import.meta.dirname, "src"),
      "@contracts": path.join(import.meta.dirname, "../../packages/contracts/ts"),
    },
  },
}));

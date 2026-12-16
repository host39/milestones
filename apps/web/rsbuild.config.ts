import path from "node:path";
import { defineConfig } from "@rsbuild/core";
import { pluginReact } from "@rsbuild/plugin-react";

export default defineConfig({
  plugins: [pluginReact()],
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
  },
  resolve: {
    alias: {
      "@web": path.join(import.meta.dirname, "src"),
      "@contracts": path.join(import.meta.dirname, "../../packages/contracts/ts"),
    },
  },
});

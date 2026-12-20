import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests",
  use: {
    baseURL: "http://127.0.0.1:4000",
    channel: "chromium",
    serviceWorkers: "block",
    launchOptions: { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE },
  },
  webServer: {
    command: "pnpm exec rsbuild preview --host 127.0.0.1 --port 4000",
    url: "http://127.0.0.1:4000",
    reuseExistingServer: !process.env.CI,
  },
  workers: process.env.CI ? 2 : 1,
});

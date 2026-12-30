import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests/live",
  testMatch: ["recovery.live.ts", "recovery-disabled.live.ts"],
  timeout: 90_000,
  workers: 1,
  use: {
    baseURL: process.env.MILESTONES_RECOVERY_ORIGIN,
    channel: "chromium",
    serviceWorkers: "block",
    launchOptions: {
      executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE,
      args: [
        `--ignore-certificate-errors-spki-list=${process.env.MILESTONES_RECOVERY_CERTIFICATE}`,
      ],
    },
    trace: "off",
    screenshot: "off",
    video: "off",
  },
});

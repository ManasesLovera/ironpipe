import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests",
  forbidOnly: !!process.env.CI,
  use: { trace: "retain-on-failure", screenshot: "only-on-failure" },
});

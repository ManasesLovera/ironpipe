import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { chromium, defineConfig } from "@playwright/test";

// /tmp has a small quota on the development machine. Keep Chromium's profile and
// temporary files next to the other test data under ~/.cache; globalTeardown
// removes the directory afterwards. Workers inherit this environment from the runner.
const browserTmp =
  process.env.IRONPIPE_E2E_BROWSER_TMP ??
  path.join(os.homedir(), ".cache/ironpipe-orch/e2e-browser-tmp");
fs.mkdirSync(browserTmp, { recursive: true });
for (const key of ["TMPDIR", "TMP", "TEMP"]) process.env[key] = browserTmp;

/**
 * Playwright 1.66.1 looks for chromium-1260, while the preinstalled browser on this
 * machine is 1259. Use Playwright's own browser when present, otherwise fall back to
 * the newest Chromium already in the Playwright cache, so tests never need the internet.
 */
function findChromium(): string | undefined {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE) return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE;
  try {
    const expected = chromium.executablePath();
    if (expected && fs.existsSync(expected)) return undefined;
  } catch {
    // Fall through to the cache search.
  }
  const cache =
    process.env.PLAYWRIGHT_BROWSERS_PATH &&
    process.env.PLAYWRIGHT_BROWSERS_PATH !== "0"
      ? process.env.PLAYWRIGHT_BROWSERS_PATH
      : path.join(os.homedir(), ".cache/ms-playwright");
  let entries: string[] = [];
  try {
    entries = fs
      .readdirSync(cache)
      .filter((name) => /^chromium-\d+$/.test(name))
      .sort((a, b) => Number(b.split("-")[1]) - Number(a.split("-")[1]));
  } catch {
    return undefined;
  }
  for (const entry of entries) {
    for (const relative of [
      "chrome-linux64/chrome",
      "chrome-linux/chrome",
      "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
      "chrome-mac-arm64/Chromium.app/Contents/MacOS/Chromium",
    ]) {
      const candidate = path.join(cache, entry, relative);
      if (fs.existsSync(candidate)) return candidate;
    }
  }
  return undefined;
}

const executablePath = findChromium();

export default defineConfig({
  testDir: "./tests",
  outputDir: "./test-results",
  globalTeardown: "./tests/support/global-teardown.ts",
  fullyParallel: true,
  retries: 0,
  forbidOnly: !!process.env.CI,
  timeout: 60_000,
  expect: { timeout: 10_000 },
  reporter: "list",
  workers: process.env.E2E_WORKERS
    ? Number(process.env.E2E_WORKERS)
    : process.env.CI
      ? 2
      : undefined,
  use: {
    browserName: "chromium",
    headless: true,
    viewport: { width: 1440, height: 900 },
    actionTimeout: 10_000,
    navigationTimeout: 15_000,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
    video: "off",
    launchOptions: executablePath ? { executablePath } : undefined,
  },
});

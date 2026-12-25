import fs from "node:fs";
import os from "node:os";
import path from "node:path";

/** Removes the browser temporary directory created by the Playwright config. */
export default async function globalTeardown(): Promise<void> {
  const browserTmp =
    process.env.IRONPIPE_E2E_BROWSER_TMP ??
    path.join(os.homedir(), ".cache/ironpipe-orch/e2e-browser-tmp");
  fs.rmSync(browserTmp, { recursive: true, force: true });
}

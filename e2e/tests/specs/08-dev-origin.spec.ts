import { expect, test } from "../support/fixtures";
import { DEFAULT_PASSWORD, IronpipeServer, freePort } from "../support/server";
import { startVite, type ViteServer } from "../support/vite";

// `just dev` uses fixed ports and the real data directory, so this repeats its wiring on free
// ports. The CLI test `just_dev_public_url_matches_the_vite_port` covers the literal values.
test("creates a workflow through the Vite dev server", async ({ page }, testInfo) => {
  // Vite compiles the editor on the first visit.
  test.setTimeout(120_000);
  const vitePort = await freePort();
  const viteUrl = `http://localhost:${vitePort}`;
  const server = await IronpipeServer.start({ group: "dev-origin", publicUrl: viteUrl });
  let vite: ViteServer | undefined;
  try {
    vite = await startVite(vitePort, server.listenUrl);

    await page.goto(vite.url, { timeout: 60_000 });
    await page.getByLabel("Password", { exact: true }).fill(DEFAULT_PASSWORD, { timeout: 60_000 });
    await page.getByLabel("Confirm password").fill(DEFAULT_PASSWORD);
    await page.getByLabel("Full name").fill("Ada Lovelace");
    await page.getByLabel("Email").fill("ada@example.com");
    await page.getByRole("button", { name: "Create account" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible({
      timeout: 30_000,
    });

    await page.getByRole("button", { name: "New workflow", exact: true }).first().click();
    const dialog = page.getByRole("dialog", { name: "New workflow" });
    await dialog.getByLabel("Workflow name").fill("Made through Vite");
    const created = page.waitForResponse(
      (response) =>
        response.request().method() === "POST" &&
        new URL(response.url()).pathname === "/api/workflows",
    );
    await dialog.getByRole("button", { name: "Create workflow" }).click();

    const response = await created;
    expect(await response.request().headerValue("origin")).toBe(viteUrl);
    expect(response.status()).toBe(201);
    await expect(page).toHaveURL(/\/workflows\/[0-9a-f-]+$/i);
    await expect(page.getByLabel("Workflow name")).toHaveValue("Made through Vite", {
      timeout: 30_000,
    });
  } finally {
    if (testInfo.status !== testInfo.expectedStatus) {
      await testInfo.attach("server-log", { body: server.logText(), contentType: "text/plain" });
      await testInfo.attach("vite-log", { body: vite?.log() ?? "", contentType: "text/plain" });
    }
    await vite?.stop();
    await server.cleanup();
  }
});

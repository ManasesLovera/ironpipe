import { expect, test } from "../support/fixtures";
import { DEFAULT_PASSWORD } from "../support/server";

test.describe("setup and sign-in", () => {
  test("first-run setup validates the form, creates the owner, and lands in the app", async ({
    page,
    blankServer,
  }) => {
    await page.goto(blankServer.baseUrl);
    await expect(page).toHaveURL(/\/setup$/);
    await expect(page.getByRole("heading", { level: 1, name: "Set up ironpipe" })).toBeVisible();
    await expect(page.getByLabel("Setup code")).toHaveCount(0);

    // Short password and mismatched confirmation are shown on blur/submit.
    await page.getByLabel("Password", { exact: true }).fill("short");
    await page.getByLabel("Confirm password").fill("different");
    await page.getByRole("button", { name: "Create account" }).click();
    await expect(page.getByText("Use at least 8 characters.")).toBeVisible();
    await expect(page.getByText("The passwords do not match.")).toBeVisible();
    await expect(page.getByText("Enter your full name, up to 120 characters.")).toBeVisible();
    await expect(page.getByText("Enter a valid email, such as ada@example.com.")).toBeVisible();
    await expect(page).toHaveURL(/\/setup$/);

    await page.getByLabel("Password", { exact: true }).fill(DEFAULT_PASSWORD);
    await page.getByLabel("Confirm password").fill(DEFAULT_PASSWORD);
    await page.getByLabel("Full name").fill("Ada Lovelace");
    await page.getByLabel("Email").fill("ada@example.com");
    await page.getByLabel("Timezone").selectOption({ index: 0 });
    expect(await page.getByLabel("Timezone").inputValue()).not.toBe("");
    await page.getByRole("button", { name: "Create account" }).click();

    await expect(page).toHaveURL(blankServer.baseUrl + "/");
    await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
    await expect(page.getByText("No workflows yet")).toBeVisible();
    expect((await blankServer.api.setupState()).required).toBe(false);

    await page.goto(`${blankServer.baseUrl}/settings`);
    await expect(page.getByLabel("Full name")).toHaveValue("Ada Lovelace");
    await expect(page.getByLabel("Email")).toHaveValue("ada@example.com");
  });

  test("server bound to a non-local address requires the setup code from the log", async ({
    page,
    codeServer,
  }) => {
    await page.goto(codeServer.baseUrl);
    await expect(page).toHaveURL(/\/setup$/);
    const codeField = page.getByLabel("Setup code");
    await expect(codeField).toBeVisible();
    const code = codeServer.setupCode();
    expect(code, `Setup code should be printed in the server log:\n${codeServer.logText()}`).toBeTruthy();

    await codeField.fill("000000000000");
    await page.getByLabel("Full name").fill("Ada Lovelace");
    await page.getByLabel("Email").fill("ada@example.com");
    await page.getByLabel("Password", { exact: true }).fill(DEFAULT_PASSWORD);
    await page.getByLabel("Confirm password").fill(DEFAULT_PASSWORD);
    await page.getByRole("button", { name: "Create account" }).click();
    await expect(page.getByRole("alert")).toContainText("setup code is not correct");
    await expect(page).toHaveURL(/\/setup$/);

    await codeField.fill(code!);
    await page.getByRole("button", { name: "Create account" }).click();
    await expect(page).toHaveURL(codeServer.baseUrl + "/");
    await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
  });

  test("signs in with the right password, rejects the wrong one, and signs out", async ({
    page,
    server,
  }) => {
    // The server fixture already created the owner through the API; sign out its API session
    // is unnecessary because browser contexts have no cookies yet.
    await page.goto(`${server.baseUrl}/signin`);
    await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();

    await page.getByLabel("Password").fill("not-the-password");
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByText("That password is not correct. Try again.")).toBeVisible();
    await expect(page).toHaveURL(/\/signin$/);

    await page.getByLabel("Password").fill(DEFAULT_PASSWORD);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();

    // Session survives a reload.
    await page.reload();
    await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();

    await page.getByRole("button", { name: "Sign out" }).click();
    await expect(page).toHaveURL(/\/signin$/);
    await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();

    // A protected page redirects to sign-in when signed out.
    await page.goto(`${server.baseUrl}/settings`);
    await expect(page).toHaveURL(/\/signin$/);
  });

  test("an already set up server redirects setup to sign in", async ({ page, server }) => {
    await page.goto(`${server.baseUrl}/setup`);
    await expect(page).toHaveURL(/\/signin$/);
    await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
  });
});

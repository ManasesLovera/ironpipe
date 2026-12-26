import "@/components/app/test-env";

import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, cleanup, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { toast } from "sonner";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Providers } from "@/components/app/Providers";
import type { Settings, SettingsUpdate } from "@/lib/api";
import { sessionExpired } from "@/lib/status";
import { setTheme } from "@/lib/theme";
import { handlers } from "@/mocks/handlers";
import { data, resetMocks } from "@/mocks/state";
import { createAppRouter } from "@/router";

vi.setConfig({ testTimeout: 60_000 });
configure({ asyncUtilTimeout: 5000 });

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => {
  resetMocks();
  sessionStorage.clear();
  sessionExpired.set(false);
  setTheme("system");
});
afterEach(() => {
  cleanup();
  toast.dismiss();
  server.resetHandlers();
  sessionExpired.set(false);
  vi.unstubAllGlobals();
});

function openSettings() {
  const router = createAppRouter(createMemoryHistory({ initialEntries: ["/settings"] }));
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { router, user: userEvent.setup() };
}

function mainNav() {
  return screen.getByRole("navigation", { name: "Main" });
}

function stubClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText },
    configurable: true,
  });
}

describe("Account settings", () => {
  it("shows the saved profile, validates it, and saves it", async () => {
    const { user } = openSettings();
    const name = await screen.findByLabelText("Full name");
    const email = screen.getByLabelText("Email");
    expect(name).toHaveValue("Ada Lovelace");
    expect(email).toHaveValue("ada@example.com");
    const save = screen.getByRole("button", { name: "Save profile" });

    await user.clear(name);
    await user.click(save);
    expect(name).toHaveAccessibleDescription("Enter your full name, up to 120 characters.");
    expect(data.profile.full_name).toBe("Ada Lovelace");

    await user.type(name, " Grace Hopper ");
    await user.click(save);
    expect(await screen.findByText("Profile saved.")).toBeInTheDocument();
    expect(data.profile).toEqual({ full_name: "Grace Hopper", email: "ada@example.com" });
    expect(name).toHaveValue("Grace Hopper");
  });

  it("lets an upgraded owner with an empty profile fill it in", async () => {
    data.profile = { full_name: "", email: "" };
    const { user } = openSettings();
    const name = await screen.findByLabelText("Full name");
    expect(name).toHaveValue("");

    await user.type(name, "Grace Hopper");
    await user.type(screen.getByLabelText("Email"), "grace@example.com");
    await user.click(screen.getByRole("button", { name: "Save profile" }));

    expect(await screen.findByText("Profile saved.")).toBeInTheDocument();
    expect(data.profile.email).toBe("grace@example.com");
  });

  it("shows server errors and keeps what was typed", async () => {
    const failure = (issues: object[], status: number, message: string) =>
      HttpResponse.json({ error: { code: "failed", message, issues } }, { status });
    server.use(
      http.put("/api/me", () => failure([], 500, "Something went wrong."), { once: true }),
    );
    const { user } = openSettings();
    const email = await screen.findByLabelText("Email");
    await user.clear(email);
    await user.type(email, "grace@example.com");
    const save = screen.getByRole("button", { name: "Save profile" });

    await user.click(save);
    expect(await screen.findByRole("alert")).toHaveTextContent("Something went wrong.");
    expect(email).toHaveValue("grace@example.com");

    server.use(
      http.put("/api/me", () =>
        failure([{ path: "email", node_id: null, message: "The server rejects this email." }], 422, "Fix it."),
      ),
    );
    await user.click(save);
    expect(await screen.findByText("The server rejects this email.")).toBeInTheDocument();
    expect(email).toHaveAttribute("aria-invalid", "true");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
});

describe("General settings", () => {
  it("loads settings, validates on blur, saves, and reports which changes need a restart", async () => {
    let sent: Settings | undefined;
    server.use(
      http.put("/api/settings", async ({ request }) => {
        sent = (await request.json()) as Settings;
        data.settings = sent;
        const update: SettingsUpdate = {
          ...sent,
          restart_required: ["public_url", "max_concurrent_runs"],
        };
        return HttpResponse.json(update);
      }),
    );
    const { user } = openSettings();
    const url = await screen.findByLabelText("Public URL");
    expect(url).toHaveValue("http://localhost:7878");
    expect(screen.getByLabelText("Timezone")).toHaveValue("America/Santo_Domingo");
    expect(screen.getByLabelText("Run retention (days)")).toHaveValue(30);
    expect(screen.getByLabelText("Maximum concurrent runs")).toHaveValue(20);
    expect(screen.getByRole("button", { name: "Save settings" })).toBeDisabled();

    const retention = screen.getByLabelText("Run retention (days)");
    await user.clear(retention);
    await user.tab();
    expect(await screen.findByText("Enter a number of days from 1 to 3650.")).toBeInTheDocument();
    expect(retention).toHaveAttribute("aria-invalid", "true");
    expect(retention).toHaveAccessibleDescription(
      /Enter a number of days from 1 to 3650\./,
    );

    await user.type(retention, "14");
    await user.clear(url);
    await user.type(url, "ftp://hooks.example.com");
    await user.tab();
    expect(
      screen.getByText(
        "Enter a full URL starting with http:// or https://, such as http://localhost:7878.",
      ),
    ).toBeInTheDocument();
    expect(url).toHaveAttribute("aria-invalid", "true");

    await user.clear(url);
    await user.type(url, "https://hooks.example.com");
    await user.selectOptions(screen.getByLabelText("Timezone"), "UTC");
    const concurrency = screen.getByLabelText("Maximum concurrent runs");
    await user.clear(concurrency);
    await user.type(concurrency, "30");
    await user.click(screen.getByRole("button", { name: "Save settings" }));

    await waitFor(() => expect(sent).toBeDefined());
    expect(sent).toEqual({
      timezone: "UTC",
      run_retention_days: 14,
      public_url: "https://hooks.example.com",
      max_concurrent_runs: 30,
    });
    expect(
      await screen.findByText(
        "Restart ironpipe to apply the public URL and the maximum concurrent runs.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save settings" })).toBeDisabled();
    await waitFor(() =>
      expect(screen.getByLabelText("Public URL")).toHaveValue("https://hooks.example.com"),
    );

    const unload = new Event("beforeunload", { cancelable: true });
    window.dispatchEvent(unload);
    expect(unload.defaultPrevented).toBe(false);
  });

  it("shows server validation errors on fields and keeps the draft", async () => {
    server.use(
      http.put("/api/settings", () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "Fix the highlighted fields and try again.",
              run_id: null,
              issues: [
                { path: "public_url", message: "The public URL is not valid.", node_id: null },
              ],
            },
          },
          { status: 422 },
        ),
      ),
    );
    const { user } = openSettings();
    const url = await screen.findByLabelText("Public URL");
    await user.clear(url);
    await user.type(url, "https://bad.example");
    await user.click(screen.getByRole("button", { name: "Save settings" }));

    expect(await screen.findByText("The public URL is not valid.")).toBeInTheDocument();
    expect(url).toHaveAttribute("aria-invalid", "true");
    expect(url).toHaveAccessibleDescription(/The public URL is not valid\./);
    expect(url).toHaveValue("https://bad.example");
    expect(screen.getByRole("button", { name: "Save settings" })).toBeEnabled();
  });

  it("protects unsaved settings from leaving the page, in-app and on unload", async () => {
    const { router, user } = openSettings();
    await screen.findByLabelText("Public URL");

    // Clean pages navigate without asking.
    await user.click(within(mainNav()).getByRole("link", { name: "Workflows" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();

    await user.click(within(mainNav()).getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings"));
    const urlAgain = await screen.findByLabelText("Public URL");
    await user.clear(urlAgain);
    await user.type(urlAgain, "https://changed.example.com");

    const unload = new Event("beforeunload", { cancelable: true });
    window.dispatchEvent(unload);
    expect(unload.defaultPrevented).toBe(true);

    await user.click(within(mainNav()).getByRole("link", { name: "Workflows" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Discard unsaved changes?" });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(router.state.location.pathname).toBe("/settings");
    expect(screen.getByLabelText("Public URL")).toHaveValue("https://changed.example.com");

    await user.click(within(mainNav()).getByRole("link", { name: "Workflows" }));
    dialog = await screen.findByRole("alertdialog", { name: "Discard unsaved changes?" });
    await user.click(within(dialog).getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("disables fields while saving so edits made in flight are not lost", async () => {
    let sent: Settings | undefined;
    let release: (() => void) | undefined;
    server.use(
      http.put("/api/settings", async ({ request }) => {
        sent = (await request.json()) as Settings;
        await new Promise<void>((resolve) => {
          release = resolve;
        });
        data.settings = sent;
        return HttpResponse.json({ ...sent, restart_required: [] });
      }),
    );
    const { user } = openSettings();
    const url = await screen.findByLabelText("Public URL");
    const retention = screen.getByLabelText("Run retention (days)");

    await user.clear(retention);
    await user.type(retention, "14");
    await user.clear(url);
    await user.type(url, "https://slow.example.com");
    await user.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(release).toBeTypeOf("function"));

    expect(retention).toBeDisabled();
    expect(url).toBeDisabled();
    expect(screen.getByLabelText("Timezone")).toBeDisabled();
    expect(screen.getByLabelText("Maximum concurrent runs")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Save settings" })).toBeDisabled();

    // A change sent directly while saving is ignored rather than discarded later.
    fireEvent.input(retention, { target: { value: "7" } });
    expect(retention).toHaveValue(14);
    expect(sent).toMatchObject({
      run_retention_days: 14,
      public_url: "https://slow.example.com",
    });

    await act(async () => {
      release?.();
    });
    await waitFor(() => expect(retention).toBeEnabled());
    expect(retention).toHaveValue(14);
    expect(url).toHaveValue("https://slow.example.com");
    expect(retention).not.toBeDisabled();
    expect(screen.getByRole("button", { name: "Save settings" })).toBeDisabled();
  });

  it("lets the user discard local edits without leaving", async () => {
    const { user } = openSettings();
    const url = await screen.findByLabelText("Public URL");
    await user.clear(url);
    await user.type(url, "https://changed.example.com");
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(screen.getByLabelText("Public URL")).toHaveValue("http://localhost:7878");
    expect(screen.getByRole("button", { name: "Save settings" })).toBeDisabled();
  });

  it("picks up newer server values after a save instead of overwriting them", async () => {
    const sent: Settings[] = [];
    server.use(
      http.put("/api/settings", async ({ request }) => {
        const body = (await request.json()) as Settings;
        sent.push(body);
        data.settings = body;
        return HttpResponse.json({ ...body, restart_required: [] });
      }),
    );
    const { user } = openSettings();
    const retention = await screen.findByLabelText("Run retention (days)");

    await user.clear(retention);
    await user.type(retention, "14");
    await user.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ run_retention_days: 14 });
    expect(retention).toHaveValue(14);

    // Another session updates retention on the server; refetch on window focus
    // once the cached entry is past staleTime.
    data.settings = { ...data.settings, run_retention_days: 90 };
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 15_000);
    try {
      fireEvent(window, new Event("visibilitychange"));
      await waitFor(() => expect(retention).toHaveValue(90));
    } finally {
      nowSpy.mockRestore();
    }

    const concurrency = screen.getByLabelText("Maximum concurrent runs");
    await user.clear(concurrency);
    await user.type(concurrency, "25");
    await user.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).toMatchObject({
      run_retention_days: 90,
      max_concurrent_runs: 25,
    });
  });
});

describe("Theme setting", () => {
  it("changes the theme immediately and does not count as unsaved settings", async () => {
    const { router, user } = openSettings();
    await screen.findByLabelText("Public URL");

    await user.click(screen.getByRole("radio", { name: /^Dark/ }));
    expect(document.documentElement).toHaveClass("dark");
    expect(localStorage.getItem("ironpipe.theme")).toBe("dark");

    await user.click(screen.getByRole("radio", { name: /^Light/ }));
    expect(document.documentElement).toHaveClass("light");
    expect(localStorage.getItem("ironpipe.theme")).toBe("light");

    await user.click(within(mainNav()).getByRole("link", { name: "Workflows" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });
});

describe("Password settings", () => {
  it("validates, changes the password, clears the fields, and announces the result", async () => {
    let sent: { current_password: string; new_password: string } | undefined;
    server.use(
      http.post("/api/password", async ({ request }) => {
        sent = (await request.json()) as { current_password: string; new_password: string };
        return new HttpResponse(null, { status: 204 });
      }),
    );
    const { user } = openSettings();
    const current = await screen.findByLabelText("Current password");
    const next = screen.getByLabelText("New password");
    const confirm = screen.getByLabelText("Confirm new password");

    await user.click(screen.getByRole("button", { name: "Change password" }));
    expect(await screen.findByText("Enter your current password.")).toBeInTheDocument();
    expect(screen.getByText("Use at least 8 characters.")).toBeInTheDocument();
    expect(current).toHaveAttribute("aria-invalid", "true");
    expect(next).toHaveAttribute("aria-invalid", "true");
    expect(sent).toBeUndefined();

    await user.type(current, "old-password");
    await user.type(next, "short");
    await user.tab();
    expect(screen.getByText("Use at least 8 characters.")).toBeInTheDocument();

    await user.clear(next);
    await user.type(next, "new-password-123");
    await user.type(confirm, "different-password");
    await user.tab();
    expect(screen.getByText("The passwords do not match.")).toBeInTheDocument();
    expect(confirm).toHaveAttribute("aria-invalid", "true");

    await user.clear(confirm);
    await user.type(confirm, "new-password-123");
    await user.click(screen.getByRole("button", { name: "Change password" }));

    expect(await screen.findByText("Password changed. Other sessions were signed out.")).toBeInTheDocument();
    expect(sent).toEqual({
      current_password: "old-password",
      new_password: "new-password-123",
    });
    expect(current).toHaveValue("");
    expect(next).toHaveValue("");
    expect(confirm).toHaveValue("");
    expect(document.body.innerHTML).not.toContain("new-password-123");
  });

  it("shows a wrong current password error from the server on its field", async () => {
    server.use(
      http.post("/api/password", () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "Fix the highlighted fields and try again.",
              run_id: null,
              issues: [
                { path: "current_password", message: "That password is not correct.", node_id: null },
              ],
            },
          },
          { status: 422 },
        ),
      ),
    );
    const { user } = openSettings();
    const current = await screen.findByLabelText("Current password");
    await user.type(current, "wrong-password");
    await user.type(screen.getByLabelText("New password"), "new-password-123");
    await user.type(screen.getByLabelText("Confirm new password"), "new-password-123");
    await user.click(screen.getByRole("button", { name: "Change password" }));

    expect(await screen.findByText("That password is not correct.")).toBeInTheDocument();
    expect(current).toHaveAttribute("aria-invalid", "true");
    expect(current).toHaveAccessibleDescription(/That password is not correct\./);
    expect(screen.queryByText("Password changed. Other sessions were signed out.")).not.toBeInTheDocument();
  });
});

describe("Sessions settings", () => {
  it("revokes another session and signs out this device after confirmation", async () => {
    const { user } = openSettings();
    await screen.findByText("Firefox on Linux");
    expect(screen.getByText("This device")).toBeInTheDocument();
    expect(screen.getByText("Safari on iPhone")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Revoke session for Safari on iPhone" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Revoke this session?" });
    expect(within(dialog).getByText(/Safari on iPhone/)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await user.click(within(dialog).getByRole("button", { name: "Revoke session" }));
    await waitFor(() => expect(screen.queryByText("Safari on iPhone")).not.toBeInTheDocument());
    expect(screen.getByText("Firefox on Linux")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Sign out this device" }));
    dialog = await screen.findByRole("alertdialog", { name: "Sign out this device?" });
    expect(within(dialog).getByText(/You will need to sign in again/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Sign out device" }));
    expect(await screen.findByRole("dialog", { name: "Your session ended" })).toBeInTheDocument();
  });
});

describe("API tokens", () => {
  it("shows a new token once with a warning, copies it, and forgets it when closed", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    const { user } = openSettings();
    stubClipboard(writeText);
    await screen.findByText("Backup script");
    expect(screen.getByText(/Never used/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Create token" }));
    expect(await screen.findByText("Enter a name for the token.")).toBeInTheDocument();

    const name = screen.getByLabelText("Token name");
    await user.type(name, "CI deploy");
    await user.click(screen.getByRole("button", { name: "Create token" }));

    const dialog = await screen.findByRole("dialog", { name: "API token created" });
    expect(
      within(dialog).getByText("Copy this token now. You won't be able to see it again."),
    ).toBeInTheDocument();
    expect(within(dialog).getByText("mock-token-shown-once")).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Copy token" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("mock-token-shown-once"));
    expect(await within(dialog).findByText("Copied to clipboard.")).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(document.body.innerHTML).not.toContain("mock-token-shown-once");
    expect(screen.getByText("CI deploy")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create token" })).toHaveFocus();
  });

  it("explains how to copy when the clipboard fails", async () => {
    const { user } = openSettings();
    stubClipboard(vi.fn().mockRejectedValue(new Error("denied")));
    await screen.findByText("Backup script");
    await user.type(screen.getByLabelText("Token name"), "Backup");
    await user.click(screen.getByRole("button", { name: "Create token" }));
    const dialog = await screen.findByRole("dialog", { name: "API token created" });

    await user.click(within(dialog).getByRole("button", { name: "Copy token" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Could not copy automatically. Select the token and copy it.",
    );
    expect(within(dialog).getByText("mock-token-shown-once")).toBeInTheDocument();
  });

  it("deletes a token after confirmation", async () => {
    const { user } = openSettings();
    await screen.findByText("Backup script");
    await user.click(screen.getByRole("button", { name: "Delete token Backup script" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete token Backup script?" });
    expect(within(dialog).getByText(/stop working immediately/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Delete token" }));
    await waitFor(() => expect(screen.queryByText("Backup script")).not.toBeInTheDocument());
  });
});

describe("About section", () => {
  it("shows the version and explains when the server does not report storage details", async () => {
    openSettings();
    expect(await screen.findByText("0.1.0-mock")).toBeInTheDocument();
    expect(await screen.findAllByText("Not reported by this server")).toHaveLength(2);
  });

  it("shows data location and database size when the server reports them", async () => {
    server.use(
      http.get("/api/settings", () =>
        HttpResponse.json({
          ...data.settings,
          data_dir: "/var/lib/ironpipe",
          database_bytes: 2_621_440,
        }),
      ),
    );
    openSettings();
    expect(await screen.findByText("/var/lib/ironpipe")).toBeInTheDocument();
    expect(await screen.findByText("2.5 MB")).toBeInTheDocument();
    expect(screen.getByText("0.1.0-mock")).toBeInTheDocument();
  });
});

describe.each(["light", "dark"] as const)("settings accessibility in the %s theme", (theme) => {
  it("has no violations on the settings page", async () => {
    setTheme(theme);
    openSettings();
    await screen.findByText("Firefox on Linux");
    await screen.findByText("Backup script");
    await screen.findByText("0.1.0-mock");

    const result = await axe.run(
      { include: [document.body], exclude: ["option"] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(result.violations.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.html).join(" ")}`)).toEqual([]);
  });
});

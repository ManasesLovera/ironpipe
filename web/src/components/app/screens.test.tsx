import "./test-env";

import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { act, cleanup, configure, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { toast } from "sonner";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Providers } from "@/components/app/Providers";
import { api } from "@/lib/api";
import { registerCommands } from "@/lib/commands";
import { connectionLost, sessionExpired } from "@/lib/status";
import { setTheme } from "@/lib/theme";
import { handlers, WRONG_PASSWORD } from "@/mocks/handlers";
import { data, resetMocks, session, setSession } from "@/mocks/state";
import { createAppRouter } from "@/router";

// axe and the long timezone list are slow on a busy machine.
vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 5000 });

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => {
  resetMocks();
  sessionStorage.clear();
  connectionLost.set(false);
  sessionExpired.set(false);
  setTheme("system");
});
afterEach(() => {
  cleanup();
  toast.dismiss();
  server.resetHandlers();
});

function open(path: string) {
  const router = createAppRouter(createMemoryHistory({ initialEntries: [path] }));
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { router, user: userEvent.setup() };
}

const path = (router: ReturnType<typeof createAppRouter>) => router.state.location.pathname;

describe("sign-in", () => {
  it("is where a visitor without a session ends up", async () => {
    setSession("signed-out");
    const { router } = open("/");

    expect(await screen.findByLabelText("Password")).toHaveFocus();
    expect(path(router)).toBe("/signin");
  });

  it("explains a wrong password, then signs in", async () => {
    setSession("signed-out");
    const { router, user } = open("/signin");
    const password = await screen.findByLabelText("Password");

    await user.type(password, `${WRONG_PASSWORD}{Enter}`);
    expect(await screen.findByText("That password is not correct. Try again.")).toBeInTheDocument();
    expect(password).toHaveAttribute("aria-invalid", "true");
    expect(password).toHaveAccessibleDescription("That password is not correct. Try again.");

    await user.clear(password);
    await user.type(password, "correct-password{Enter}");
    await waitFor(() => expect(path(router)).toBe("/"));
    expect(await screen.findByRole("navigation", { name: "Main" })).toBeInTheDocument();
  });

  it("sends a new server to setup", async () => {
    setSession("fresh");
    const { router } = open("/signin");

    await waitFor(() => expect(path(router)).toBe("/setup"));
  });
});

describe("setup", () => {
  it("detects the timezone, validates on blur, and creates the owner", async () => {
    setSession("fresh");
    const { router, user } = open("/setup");
    const password = await screen.findByLabelText("Password");

    expect(screen.getByLabelText("Timezone")).toHaveValue(Intl.DateTimeFormat().resolvedOptions().timeZone);
    await user.type(password, "short");
    expect(screen.queryByText("Use at least 8 characters.")).not.toBeInTheDocument();
    await user.tab();
    expect(screen.getByText("Use at least 8 characters.")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Create account" }));
    expect(session).toBe("fresh");

    await user.type(password, "-but-longer");
    await user.type(screen.getByLabelText("Confirm password"), "short-but-longer");
    await user.type(screen.getByLabelText("Full name"), "  Grace Hopper ");
    await user.type(screen.getByLabelText("Email"), "grace@example.com");
    await user.click(screen.getByRole("button", { name: "Create account" }));
    await waitFor(() => expect(path(router)).toBe("/"));
    expect(session).toBe("signed-in");
    expect(data.profile).toEqual({ full_name: "Grace Hopper", email: "grace@example.com" });
  });

  it("requires a full name and a valid email", async () => {
    setSession("fresh");
    const { user } = open("/setup");
    const name = await screen.findByLabelText("Full name");
    const email = screen.getByLabelText("Email");
    expect(name).toBeRequired();
    expect(name).toHaveAttribute("autocomplete", "name");
    expect(email).toHaveAttribute("type", "email");
    expect(email).toHaveAttribute("autocomplete", "email");

    await user.type(screen.getByLabelText("Password"), "long-enough-password");
    await user.type(screen.getByLabelText("Confirm password"), "long-enough-password");
    await user.type(email, "grace@localhost");
    await user.click(screen.getByRole("button", { name: "Create account" }));

    expect(name).toHaveAccessibleDescription("Enter your full name, up to 120 characters.");
    expect(email).toHaveAccessibleDescription("Enter a valid email, such as ada@example.com.");
    expect(session).toBe("fresh");
  });

  it("shows the server's field errors on their fields until edited", async () => {
    setSession("fresh");
    server.use(
      http.post("/api/setup", () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "Fix the highlighted fields and try again.",
              issues: [{ path: "email", node_id: null, message: "The server rejects this email." }],
            },
          },
          { status: 422 },
        ),
      ),
    );
    const { user } = open("/setup");
    await user.type(await screen.findByLabelText("Full name"), "Grace Hopper");
    const email = screen.getByLabelText("Email");
    await user.type(email, "grace@example.com");
    await user.type(screen.getByLabelText("Password"), "long-enough-password");
    await user.type(screen.getByLabelText("Confirm password"), "long-enough-password");
    await user.click(screen.getByRole("button", { name: "Create account" }));

    expect(await screen.findByText("The server rejects this email.")).toBeInTheDocument();
    expect(email).toHaveAttribute("aria-invalid", "true");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    await user.type(email, "m");
    expect(screen.queryByText("The server rejects this email.")).not.toBeInTheDocument();
  });

  it("is closed once the server is set up", async () => {
    setSession("signed-out");
    const { router } = open("/setup");

    await waitFor(() => expect(path(router)).toBe("/signin"));
  });
});

describe("shared handling", () => {
  it("signs in again on top of the screen when the session ends", async () => {
    const { router, user } = open("/settings");
    await screen.findByRole("navigation", { name: "Main" });

    act(() => sessionExpired.set(true));
    const dialog = await screen.findByRole("dialog", { name: "Your session ended" });
    await user.keyboard("{Escape}");
    expect(dialog).toBeInTheDocument();

    await user.type(within(dialog).getByLabelText("Password"), "correct-password{Enter}");
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(path(router)).toBe("/settings");
  });

  it("shows a lost connection until the server answers again", async () => {
    const { user } = open("/");
    await screen.findByRole("navigation", { name: "Main" });
    server.use(
      http.get("/api/me", () => HttpResponse.error(), { once: true }),
      http.get("/healthz", () => HttpResponse.error(), { once: true }),
    );
    const banner = () => screen.queryByText("Connection lost. Trying to reconnect.");

    await act(async () => {
      await api.me().catch(() => {});
    });
    expect(banner()).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Retry now" }));
    expect(banner()).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry now" }));
    await waitFor(() => expect(banner()).not.toBeInTheDocument());
  });

  it("offers to try again when the first load fails", async () => {
    let failing = true;
    server.use(
      http.get("/api/me", () =>
        failing
          ? HttpResponse.json({ error: { code: "internal", message: "Something went wrong." } }, { status: 500 })
          : HttpResponse.json({ full_name: "Ada Lovelace", email: "ada@example.com", timezone: "UTC" }),
      ),
    );
    const { user } = open("/");

    expect(await screen.findByRole("alert", undefined, { timeout: 5000 })).toHaveTextContent("Something went wrong.");
    failing = false;
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("navigation", { name: "Main" })).toBeInTheDocument();
  });

  it("signs out", async () => {
    const { router, user } = open("/");

    await user.click(await screen.findByRole("button", { name: "Sign out" }));

    await waitFor(() => expect(path(router)).toBe("/signin"));
    expect(session).toBe("signed-out");
  });
});

describe("keyboard", () => {
  it("opens the command menu with Ctrl+K, runs a command, and returns focus", async () => {
    const { router, user } = open("/");
    const opener = await screen.findByRole("button", { name: "Commands" });
    opener.focus();

    await user.keyboard("{Control>}k{/Control}");
    expect(await screen.findByRole("combobox", { name: "Search commands" })).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(opener).toHaveFocus());

    await user.keyboard("{Control>}k{/Control}");
    await user.keyboard("credentials{Enter}");
    await waitFor(() => expect(path(router)).toBe("/credentials"));
  });

  it("lists commands that a screen adds, and leaves a handled Ctrl+K alone", async () => {
    const { user } = open("/");
    await screen.findByRole("navigation", { name: "Main" });
    let ran = false;
    const remove = registerCommands([{ id: "x", label: "Tidy up", group: "Editor", run: () => (ran = true) }]);
    const take = (event: KeyboardEvent) => event.preventDefault();

    document.addEventListener("keydown", take);
    await user.keyboard("{Control>}k{/Control}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    document.removeEventListener("keydown", take);

    await user.keyboard("{Control>}k{/Control}");
    await user.click(await screen.findByRole("option", { name: "Tidy up" }));
    expect(ran).toBe(true);
    act(remove);
  });

  it("changes the theme from its menu", async () => {
    const { user } = open("/");
    const button = await screen.findByRole("button", { name: "Theme" });
    button.focus();

    await user.keyboard("{Enter}");
    await screen.findByRole("menu");
    await user.keyboard("{ArrowDown}{Enter}");

    expect(document.documentElement).toHaveClass("dark");
    expect(localStorage.getItem("ironpipe.theme")).toBe("dark");
    await waitFor(() => expect(button).toHaveFocus());
  });

  it("starts a destructive dialog on Cancel, closes on Esc, and returns focus", async () => {
    const { user } = open("/gallery");
    const trigger = await screen.findByRole("button", { name: "Delete workflow" });
    trigger.focus();

    await user.keyboard("{Enter}");
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Support chatbot?" });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();

    await user.keyboard("{Escape}");
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(trigger).toHaveFocus();
  });
});

// jsdom computes no colors; contrast is checked from the tokens in tokens.test.ts.
describe.each(["light", "dark"] as const)("accessibility in the %s theme", (theme) => {
  async function check() {
    // The hundreds of timezone options add only run time; their select is checked.
    const result = await axe.run(
      { include: [document.body], exclude: ["option"] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(result.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
  }

  it.each([
    ["sign-in", "signed-out", "/signin", "Password"],
    ["setup", "fresh", "/setup", "Timezone"],
  ] as const)("has no violations on %s", async (_, state, url, label) => {
    setSession(state);
    setTheme(theme);
    open(url);
    await screen.findByLabelText(label);

    await check();
  });

  it("has no violations in the app shell", async () => {
    setTheme(theme);
    open("/");
    await screen.findByRole("navigation", { name: "Main" });

    await check();
  });

  it("has no violations in the gallery and its dialog", async () => {
    setTheme(theme);
    const { user } = open("/gallery");
    await screen.findByRole("heading", { name: "Component gallery" });
    await check();

    await user.click(screen.getByRole("button", { name: "Open commands" }));
    await screen.findByRole("dialog");
    await check();
  });
});

import "@/components/app/test-env";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, configure, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { toast } from "sonner";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Toaster } from "@/components/ui/sonner";
import type { Variables } from "@/lib/api";
import { setTheme } from "@/lib/theme";
import { handlers } from "@/mocks/handlers";
import { data, resetMocks } from "@/mocks/state";

import { VariablesPage } from "./index";

vi.setConfig({ testTimeout: 60_000 });
configure({ asyncUtilTimeout: 5000 });

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => {
  resetMocks();
  setTheme("system");
});
afterEach(() => {
  cleanup();
  toast.dismiss();
  server.resetHandlers();
});

function renderPageWithClient() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <main>
        <VariablesPage />
      </main>
      <Toaster />
    </QueryClientProvider>,
  );
  return { user: userEvent.setup(), client };
}

function renderPage() {
  return renderPageWithClient().user;
}

function mockSave() {
  let sent: Variables | undefined;
  server.use(
    http.put("/api/variables", async ({ request }) => {
      sent = (await request.json()) as Variables;
      data.variables = sent;
      return HttpResponse.json(sent);
    }),
  );
  return () => sent;
}

describe("VariablesPage", () => {
  it("edits a variable inline, cancels with Escape, and saves with Enter", async () => {
    const sent = mockSave();
    const user = renderPage();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    const name = screen.getByLabelText("Name");
    expect(name).toHaveValue("support_email");
    expect(screen.getByLabelText("Value")).toHaveValue("help@example.com");

    await user.clear(screen.getByLabelText("Value"));
    await user.type(screen.getByLabelText("Value"), "changed@example.com");
    await user.keyboard("{Escape}");
    expect(screen.queryByLabelText("Name")).not.toBeInTheDocument();
    expect(screen.getByText("help@example.com")).toBeInTheDocument();
    expect(sent()).toBeUndefined();

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    const value = screen.getByLabelText("Value");
    await user.clear(value);
    await user.type(value, "team@example.com{Enter}");

    expect(await screen.findByText("team@example.com")).toBeInTheDocument();
    expect(sent()).toEqual({ support_email: "team@example.com" });
    expect(screen.queryByLabelText("Name")).not.toBeInTheDocument();
  });

  it("adds a variable and blocks duplicate names before saving", async () => {
    const sent = mockSave();
    const user = renderPage();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "New variable" }));
    const name = screen.getByLabelText("Name");
    const value = screen.getByLabelText("Value");
    expect(name).toHaveFocus();

    await user.type(name, "support_email");
    await user.tab();
    expect(await screen.findByText("A variable named support_email already exists.")).toBeInTheDocument();
    expect(name).toHaveAttribute("aria-invalid", "true");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(sent()).toBeUndefined();
    expect(screen.getByText("A variable named support_email already exists.")).toBeInTheDocument();

    await user.clear(name);
    await user.type(name, "billing_email");
    await user.type(value, "billing@example.com");
    await user.keyboard("{Enter}");

    expect(await screen.findByText("billing_email")).toBeInTheDocument();
    expect(sent()).toEqual({
      support_email: "help@example.com",
      billing_email: "billing@example.com",
    });
    expect(screen.getByRole("button", { name: "New variable" })).toBeEnabled();
  });

  it("validates names and shows server validation issues inline", async () => {
    const user = renderPage();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "New variable" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Enter a variable name.")).toBeInTheDocument();

    const name = screen.getByLabelText("Name");
    await user.type(name, " bad name");
    await user.tab();
    expect(screen.getByText("Remove spaces from the variable name.")).toBeInTheDocument();

    server.use(
      http.put("/api/variables", () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "Fix the highlighted fields and try again.",
              run_id: null,
              issues: [{ path: "reserved_name", message: "That name is reserved.", node_id: null }],
            },
          },
          { status: 422 },
        ),
      ),
    );
    await user.clear(name);
    await user.type(name, "reserved_name");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("That name is reserved.")).toBeInTheDocument();
    expect(name).toHaveAttribute("aria-invalid", "true");
    expect(name).toHaveAccessibleDescription(/That name is reserved\./);
    expect(screen.queryByText("reserved_name", { selector: "span.font-mono" })).not.toBeInTheDocument();
  });

  it("renames a variable while keeping its value", async () => {
    const sent = mockSave();
    const user = renderPage();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    const name = screen.getByLabelText("Name");
    await user.clear(name);
    await user.type(name, "help_email");
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByText("help_email")).toBeInTheDocument();
    expect(screen.queryByText("support_email")).not.toBeInTheDocument();
    expect(sent()).toEqual({ help_email: "help@example.com" });
  });

  it("blocks renaming a variable onto an existing name", async () => {
    data.variables = {
      support_email: "help@example.com",
      billing_email: "billing@example.com",
    };
    const sent = mockSave();
    const user = renderPage();
    await screen.findByText("billing_email");

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    const name = screen.getByLabelText("Name");
    await user.clear(name);
    await user.type(name, "billing_email");
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(
      await screen.findByText("A variable named billing_email already exists."),
    ).toBeInTheDocument();
    expect(name).toHaveAttribute("aria-invalid", "true");
    expect(sent()).toBeUndefined();

    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByText("support_email")).toBeInTheDocument();
  });

  it("keeps variables added elsewhere when saving and deleting", async () => {
    const sent = mockSave();
    const user = renderPage();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    const value = screen.getByLabelText("Value");
    await user.clear(value);
    await user.type(value, "team@example.com");
    // Another tab adds a variable after this page loaded.
    data.variables.other_tab = "kept";
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByText("team@example.com")).toBeInTheDocument();
    expect(sent()).toEqual({
      support_email: "team@example.com",
      other_tab: "kept",
    });
    expect(await screen.findByText("other_tab")).toBeInTheDocument();

    data.variables.second_tab = "also kept";
    await user.click(screen.getByRole("button", { name: "Delete support_email" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete support_email?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete variable" }));
    await waitFor(() => expect(screen.queryByText("support_email")).not.toBeInTheDocument());
    expect(sent()).toEqual({ other_tab: "kept", second_tab: "also kept" });
    expect(screen.getByText("other_tab")).toBeInTheDocument();
    expect(screen.getByText("second_tab")).toBeInTheDocument();
  });

  it("rechecks duplicates against the fresh list before saving", async () => {
    const sent = mockSave();
    const user = renderPage();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    const name = screen.getByLabelText("Name");
    await user.clear(name);
    await user.type(name, "help_email");
    // Another tab has taken this name since the page loaded.
    data.variables.help_email = "taken";
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(
      await screen.findByText("A variable named help_email already exists."),
    ).toBeInTheDocument();
    expect(name).toHaveAttribute("aria-invalid", "true");
    expect(sent()).toBeUndefined();
    expect(await screen.findByText("help_email")).toBeInTheDocument();

    await user.clear(name);
    await user.type(name, "other_help");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("other_help")).toBeInTheDocument();
    expect(sent()).toEqual({
      help_email: "taken",
      other_help: "help@example.com",
    });
  });

  it("keeps the editor usable when a refetch removes the variable being edited", async () => {
    const { user, client } = renderPageWithClient();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    expect(screen.getByLabelText("Name")).toHaveValue("support_email");

    data.variables = {};
    await act(async () => {
      await client.invalidateQueries({ queryKey: ["variables"] });
    });

    expect(screen.getByLabelText("Name")).toHaveValue("support_email");
    expect(
      await screen.findByText("This variable is no longer on the server. Saving adds it back."),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByLabelText("Name")).not.toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "New variable" })[0]).toBeEnabled();
    expect(screen.getByText("No variables yet")).toBeInTheDocument();
  });

  it("deletes a variable after confirmation", async () => {
    const sent = mockSave();
    const user = renderPage();
    await screen.findByText("support_email");

    await user.click(screen.getByRole("button", { name: "Delete support_email" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete support_email?" });
    expect(within(dialog).getByText(/removed from \$vars/)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(screen.getByText("support_email")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Delete support_email" }));
    const again = await screen.findByRole("alertdialog", { name: "Delete support_email?" });
    await user.click(within(again).getByRole("button", { name: "Delete variable" }));
    await waitFor(() => expect(screen.queryByText("support_email")).not.toBeInTheDocument());
    expect(sent()).toEqual({});
  });

  it("shows a load error and retries", async () => {
    let fail = true;
    server.use(
      http.get("/api/variables", () =>
        fail
          ? HttpResponse.json(
              { error: { code: "internal", message: "Could not load variables.", run_id: null, issues: [] } },
              { status: 500 },
            )
          : HttpResponse.json({ support_email: "help@example.com" }),
      ),
    );
    const user = renderPage();
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load variables.");
    fail = false;
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("support_email")).toBeInTheDocument();
  });
});

describe.each(["light", "dark"] as const)("variables accessibility in the %s theme", (theme) => {
  it("has no violations on the list and inline editor", async () => {
    setTheme(theme);
    const user = renderPage();
    await screen.findByText("support_email");
    await waitFor(() => expect(screen.queryByText("Loading")).not.toBeInTheDocument());

    const result = await axe.run(
      { include: [document.body], exclude: ["option"] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(result.violations.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.html).join(" ")}`)).toEqual([]);

    await user.click(screen.getByRole("button", { name: "Edit support_email" }));
    await screen.findByLabelText("Name");
    const editing = await axe.run(
      { include: [document.body], exclude: ["option"] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(editing.violations.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.html).join(" ")}`)).toEqual([]);
  });
});

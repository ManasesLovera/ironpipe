import "@/components/app/test-env";

import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { cleanup, configure, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { toast } from "sonner";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Providers } from "@/components/app/Providers";
import type { Credential, CredentialInput } from "@/lib/api";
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
  setTheme("system");
});
afterEach(() => {
  cleanup();
  toast.dismiss();
  server.resetHandlers();
});

function openCredentials() {
  const router = createAppRouter(createMemoryHistory({ initialEntries: ["/credentials"] }));
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { router, user: userEvent.setup() };
}

const timestamp = "2026-12-24T15:00:00.000Z";

function mockCreate() {
  let sent: CredentialInput | undefined;
  server.use(
    http.post("/api/credentials", async ({ request }) => {
      sent = (await request.json()) as CredentialInput;
      const credential: Credential = {
        id: "cred_created",
        name: sent.name,
        type: sent.type,
        fields_set: Object.keys(sent.data),
        used_by: [],
        created_at: timestamp,
        updated_at: timestamp,
      };
      data.credentials.push(credential);
      return HttpResponse.json(credential, { status: 201 });
    }),
  );
  return () => sent;
}

function mockUpdate() {
  let sent: CredentialInput | undefined;
  server.use(
    http.put("/api/credentials/:id", async ({ request, params }) => {
      sent = (await request.json()) as CredentialInput;
      const existing = data.credentials.find((credential) => credential.id === params.id);
      if (!existing) return HttpResponse.json({ error: { code: "not_found", message: "Missing.", run_id: null, issues: [] } }, { status: 404 });
      const updated: Credential = {
        ...existing,
        name: sent.name,
        fields_set: [...new Set([...existing.fields_set, ...Object.keys(sent.data)])],
        updated_at: timestamp,
      };
      data.credentials = data.credentials.map((credential) =>
        credential.id === existing.id ? updated : credential,
      );
      return HttpResponse.json(updated);
    }),
  );
  return () => sent;
}

describe("CredentialsPage", () => {
  it("creates credentials from server types and never puts stored secrets in the page", async () => {
    const sent = mockCreate();
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "New credential" }));
    const dialog = await screen.findByRole("dialog", { name: "New credential" });
    await user.selectOptions(within(dialog).getByLabelText("Type"), "bearer");
    await user.type(within(dialog).getByLabelText("Name"), "GitHub API");
    const secret = "ghp_secret_value_123";
    const token = within(dialog).getByLabelText("Token");
    expect(token).toHaveAttribute("type", "password");
    await user.type(token, secret);
    await user.click(within(dialog).getByRole("button", { name: "Create credential" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(await screen.findByText("GitHub API")).toBeInTheDocument();
    expect(sent()).toEqual({
      name: "GitHub API",
      type: "bearer",
      data: { token: secret },
    });
    expect(document.body.innerHTML).not.toContain(secret);
    const row = screen.getByText("GitHub API").closest("li");
    expect(row).not.toBeNull();
    expect(within(row!).getByText("Bearer token")).toBeInTheDocument();
    expect(within(row!).getByText("Token")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Edit GitHub API" }));
    const editDialog = await screen.findByRole("dialog", { name: "Edit GitHub API" });
    expect(within(editDialog).getByLabelText("Token")).toHaveValue("");
    expect(
      within(editDialog).getByText(/A stored value is kept unless you enter a new one/),
    ).toBeInTheDocument();
    expect(document.body.innerHTML).not.toContain(secret);
  });

  it("keeps stored values when editing without typing a replacement, and replaces one when typed", async () => {
    const sent = mockUpdate();
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "Edit Local Ollama" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit Local Ollama" });
    expect(within(dialog).getByLabelText("Base URL")).toHaveValue("");
    expect(within(dialog).getByLabelText("API key")).toHaveValue("");

    const name = within(dialog).getByLabelText("Name");
    await user.clear(name);
    await user.type(name, "Ollama local");
    await user.click(within(dialog).getByRole("button", { name: "Save changes" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(sent()).toEqual({ name: "Ollama local", type: "ai", data: {} });
    expect(await screen.findByText("Ollama local")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Edit Ollama local" }));
    const editAgain = await screen.findByRole("dialog", { name: "Edit Ollama local" });
    const replacement = "sk-replacement-secret";
    await user.type(within(editAgain).getByLabelText("API key"), replacement);
    await user.click(within(editAgain).getByRole("button", { name: "Save changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

    expect(sent()).toEqual({
      name: "Ollama local",
      type: "ai",
      data: { api_key: replacement },
    });
    expect(document.body.innerHTML).not.toContain(replacement);
  });

  it("validates required fields on submit and links errors to inputs", async () => {
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "New credential" }));
    const dialog = await screen.findByRole("dialog", { name: "New credential" });
    await user.click(within(dialog).getByRole("button", { name: "Create credential" }));

    const name = within(dialog).getByLabelText("Name");
    expect(name).toHaveAttribute("aria-invalid", "true");
    expect(name).toHaveAccessibleDescription(/Enter a name for the credential\./);
    expect(within(dialog).getByLabelText("Username")).toHaveAttribute("aria-invalid", "true");
    expect(within(dialog).getByLabelText("Password")).toHaveAccessibleDescription(
      /Enter the password\./,
    );
    expect(await screen.findByText("Enter the username.")).toBeInTheDocument();
  });

  it("runs a connection test for testable credentials and reports pass and fail clearly", async () => {
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "Test connection for Local Ollama" }));
    expect(
      await screen.findByText(/Connection test passed for Local Ollama\./),
    ).toBeInTheDocument();
    expect(screen.getByText("Connected.")).toBeInTheDocument();

    server.use(
      http.post("/api/credentials/:id/test", () =>
        HttpResponse.json({ ok: false, message: "Could not reach the provider." }),
      ),
    );
    await user.click(screen.getByRole("button", { name: "Test connection for Local Ollama" }));
    expect(
      await screen.findByText(/Connection test failed for Local Ollama\./),
    ).toBeInTheDocument();
    expect(screen.getByText("Could not reach the provider.")).toBeInTheDocument();
  });

  it("names the affected workflows before deleting a used credential and confirms the deletion", async () => {
    let deletedUrl: string | undefined;
    server.use(
      http.delete("/api/credentials/:id", ({ request, params }) => {
        deletedUrl = request.url;
        data.credentials = data.credentials.filter((credential) => credential.id !== params.id);
        return new HttpResponse(null, { status: 204 });
      }),
    );
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "Delete Local Ollama" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Local Ollama?" });
    expect(within(dialog).getByText(/Daily sales report/)).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();

    await user.click(within(dialog).getByRole("button", { name: "Delete credential" }));
    await waitFor(() => expect(screen.queryByText("Local Ollama")).not.toBeInTheDocument());
    expect(deletedUrl).toContain("confirm=true");
  });

  it("deletes an unused credential without asking the server to confirm usage", async () => {
    data.credentials.push({
      id: "cred_unused",
      name: "Spare token",
      type: "bearer",
      fields_set: [],
      used_by: [],
      created_at: timestamp,
      updated_at: timestamp,
    });
    let deletedUrl: string | undefined;
    server.use(
      http.delete("/api/credentials/:id", ({ request, params }) => {
        deletedUrl = request.url;
        data.credentials = data.credentials.filter((credential) => credential.id !== params.id);
        return new HttpResponse(null, { status: 204 });
      }),
    );
    const { user } = openCredentials();
    await screen.findByText("Spare token");

    await user.click(screen.getByRole("button", { name: "Delete Spare token" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Spare token?" });
    expect(within(dialog).getByText(/stored secret is erased/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Delete credential" }));
    await waitFor(() => expect(screen.queryByText("Spare token")).not.toBeInTheDocument());
    expect(deletedUrl).not.toContain("confirm=");
  });

  it("keeps the delete dialog open with the server error when deletion fails", async () => {
    server.use(
      http.delete("/api/credentials/:id", () =>
        HttpResponse.json(
          {
            error: {
              code: "credential_in_use",
              message: "This credential is used by Daily sales report. Confirm the deletion to delete it anyway.",
              run_id: null,
              issues: [],
            },
          },
          { status: 409 },
        ),
      ),
    );
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "Delete Local Ollama" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Local Ollama?" });
    await user.click(within(dialog).getByRole("button", { name: "Delete credential" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "This credential is used by Daily sales report.",
    );
    expect(screen.getByText("Local Ollama")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  });
});

describe("Credential delete confirmation freshness", () => {
  it("refreshes usage when the delete dialog opens and sends confirm=true", async () => {
    const local = data.credentials[0]!;
    local.used_by = [];
    server.use(
      http.get("/api/credentials/:id", ({ params }) => {
        const found = data.credentials.find((credential) => credential.id === params.id);
        return found
          ? HttpResponse.json({
              ...found,
              used_by: [{ id: "wf_report", name: "Daily sales report" }],
            })
          : HttpResponse.json(
              { error: { code: "not_found", message: "Missing.", run_id: null, issues: [] } },
              { status: 404 },
            );
      }),
    );
    let deletedUrl: string | undefined;
    server.use(
      http.delete("/api/credentials/:id", ({ request, params }) => {
        deletedUrl = request.url;
        data.credentials = data.credentials.filter((credential) => credential.id !== params.id);
        return new HttpResponse(null, { status: 204 });
      }),
    );
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "Delete Local Ollama" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Local Ollama?" });
    expect(await within(dialog).findByText(/Daily sales report/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Delete credential" }));
    await waitFor(() => expect(screen.queryByText("Local Ollama")).not.toBeInTheDocument());
    expect(deletedUrl).toContain("confirm=true");
  });

  it("refreshes the named workflows after a credential_in_use conflict so the next click confirms", async () => {
    const local = data.credentials[0]!;
    local.used_by = [];
    let freshUsage = false;
    let getCalls = 0;
    let deletedUrl: string | undefined;
    server.use(
      http.get("/api/credentials/:id", ({ params }) => {
        getCalls += 1;
        const found = data.credentials.find((credential) => credential.id === params.id);
        if (!found) {
          return HttpResponse.json(
            { error: { code: "not_found", message: "Missing.", run_id: null, issues: [] } },
            { status: 404 },
          );
        }
        return HttpResponse.json({
          ...found,
          used_by: freshUsage ? [{ id: "wf_report", name: "Daily sales report" }] : [],
        });
      }),
      http.delete("/api/credentials/:id", ({ request, params }) => {
        const url = new URL(request.url);
        if (url.searchParams.get("confirm") !== "true") {
          freshUsage = true;
          return HttpResponse.json(
            {
              error: {
                code: "credential_in_use",
                message:
                  "This credential is used by Daily sales report. Confirm the deletion to delete it anyway.",
                run_id: null,
                issues: [],
              },
            },
            { status: 409 },
          );
        }
        deletedUrl = request.url;
        data.credentials = data.credentials.filter((credential) => credential.id !== params.id);
        return new HttpResponse(null, { status: 204 });
      }),
    );
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "Delete Local Ollama" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Local Ollama?" });
    await waitFor(() => expect(getCalls).toBe(1));
    expect(within(dialog).getByText(/stored secret is erased/)).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Delete credential" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "This credential is used by Daily sales report.",
    );
    await waitFor(() => expect(getCalls).toBe(2));
    await waitFor(() => {
      const descriptionId = dialog.getAttribute("aria-describedby");
      expect(descriptionId).toBeTruthy();
      expect(document.getElementById(descriptionId!)).toHaveTextContent(/Daily sales report/);
    });
    expect(deletedUrl).toBeUndefined();

    await user.click(within(dialog).getByRole("button", { name: "Delete credential" }));
    await waitFor(() => expect(screen.queryByText("Local Ollama")).not.toBeInTheDocument());
    expect(deletedUrl).toContain("confirm=true");
  });

  it("sends no confirmation when the fresh credential is no longer used", async () => {
    const local = data.credentials[0]!;
    server.use(
      http.get("/api/credentials/:id", () =>
        HttpResponse.json({ ...local, used_by: [] }),
      ),
    );
    let deletedUrl: string | undefined;
    server.use(
      http.delete("/api/credentials/:id", ({ request, params }) => {
        deletedUrl = request.url;
        data.credentials = data.credentials.filter((credential) => credential.id !== params.id);
        return new HttpResponse(null, { status: 204 });
      }),
    );
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");

    await user.click(screen.getByRole("button", { name: "Delete Local Ollama" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete Local Ollama?" });
    expect(await within(dialog).findByText(/stored secret is erased/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Delete credential" }));
    await waitFor(() => expect(screen.queryByText("Local Ollama")).not.toBeInTheDocument());
    expect(deletedUrl).not.toContain("confirm=");
  });
});

describe.each(["light", "dark"] as const)("credentials accessibility in the %s theme", (theme) => {
  it("has no violations on the list and create dialog", async () => {
    setTheme(theme);
    const { user } = openCredentials();
    await screen.findByText("Local Ollama");
    await waitFor(() => expect(screen.queryByText("Loading")).not.toBeInTheDocument());

    const result = await axe.run(
      { include: [document.body], exclude: ["option"] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(result.violations.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.html).join(" ")}`)).toEqual([]);

    await user.click(screen.getByRole("button", { name: "New credential" }));
    await screen.findByRole("dialog", { name: "New credential" });
    const withDialog = await axe.run(
      { include: [document.body], exclude: ["option"] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(withDialog.violations.map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.html).join(" ")}`)).toEqual([]);
  });
});

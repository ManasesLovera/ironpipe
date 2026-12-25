import "@/components/app/test-env";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, configure, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { useState } from "react";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Inspector } from "@/features/inspector";
import type {
  CredentialInput,
  NodeDescriptor,
  WorkflowNode,
} from "@/lib/api";
import { handlers } from "@/mocks/handlers";
import { resetMocks } from "@/mocks/state";

import { CredentialForm, EditCredentialForm } from "./index";

vi.setConfig({ testTimeout: 60_000 });
configure({ asyncUtilTimeout: 5000 });

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => resetMocks());
afterEach(() => {
  cleanup();
  server.resetHandlers();
  vi.unstubAllGlobals();
});

function withClient(ui: React.ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

describe("CredentialForm", () => {
  it("creates a credential for a fixed type and clears typed secrets afterward", async () => {
    let sent: CredentialInput | undefined;
    server.use(
      http.post("/api/credentials", async ({ request }) => {
        sent = (await request.json()) as CredentialInput;
        return HttpResponse.json(
          {
            id: "cred_office",
            name: sent.name,
            type: sent.type,
            fields_set: Object.keys(sent.data),
            used_by: [],
            created_at: "2026-12-24T15:00:00.000Z",
            updated_at: "2026-12-24T15:00:00.000Z",
          },
          { status: 201 },
        );
      }),
    );
    const onCreated = vi.fn();
    const user = userEvent.setup();
    withClient(<CredentialForm type="basic" onCreated={onCreated} onCancel={() => {}} />);

    expect(await screen.findByLabelText("Username")).toBeInTheDocument();
    expect(screen.queryByLabelText("Type")).not.toBeInTheDocument();

    await user.type(screen.getByLabelText("Name"), "  Office login  ");
    await user.type(screen.getByLabelText("Username"), "alice");
    const secret = "hunter2-secret";
    const password = screen.getByLabelText("Password");
    expect(password).toHaveAttribute("type", "password");
    await user.type(password, secret);
    await user.click(screen.getByRole("button", { name: "Create credential" }));

    await waitFor(() => expect(onCreated).toHaveBeenCalledOnce());
    expect(sent).toEqual({
      name: "Office login",
      type: "basic",
      data: { username: "alice", password: secret },
    });
    expect(onCreated.mock.calls[0]?.[0]).toMatchObject({ id: "cred_office", name: "Office login" });
    await waitFor(() => expect(screen.getByLabelText("Password")).toHaveValue(""));
    expect(document.body.innerHTML).not.toContain(secret);
  });

  it("validates required fields on blur and submit with linked errors", async () => {
    const user = userEvent.setup();
    withClient(<CredentialForm type="bearer" onCreated={() => {}} onCancel={() => {}} />);
    const name = await screen.findByLabelText("Name");

    await user.type(name, "Temp");
    await user.tab();
    expect(screen.queryByText("Enter the token.")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Create credential" }));
    expect(await screen.findByText("Enter the token.")).toBeInTheDocument();
    expect(name).not.toHaveAttribute("aria-invalid");
    const token = screen.getByLabelText("Token");
    expect(token).toHaveAttribute("aria-invalid", "true");
    expect(token).toHaveAccessibleDescription("Enter the token.");
  });

  it("shows server validation issues on the named fields", async () => {
    server.use(
      http.post("/api/credentials", () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "Fix the highlighted fields and try again.",
              run_id: null,
              issues: [
                { path: "name", message: "That name is taken.", node_id: null },
                { path: "data.token", message: "That token was rejected.", node_id: null },
              ],
            },
          },
          { status: 422 },
        ),
      ),
    );
    const onCreated = vi.fn();
    const user = userEvent.setup();
    withClient(<CredentialForm type="bearer" onCreated={onCreated} onCancel={() => {}} />);

    await user.type(await screen.findByLabelText("Name"), "Taken");
    await user.type(screen.getByLabelText("Token"), "some-token");
    await user.click(screen.getByRole("button", { name: "Create credential" }));

    expect(await screen.findByText("That name is taken.")).toBeInTheDocument();
    expect(screen.getByText("That token was rejected.")).toBeInTheDocument();
    expect(screen.getByLabelText("Name")).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByLabelText("Token")).toHaveAttribute("aria-invalid", "true");
    expect(onCreated).not.toHaveBeenCalled();
  });

  it("calls onCancel without saving", async () => {
    const onCancel = vi.fn();
    const user = userEvent.setup();
    withClient(<CredentialForm type="bearer" onCreated={() => {}} onCancel={onCancel} />);

    await user.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalledOnce();
  });

  it("edits a credential without exposing stored values", async () => {
    withClient(
      <EditCredentialForm
        credential={{
          id: "cred_ai",
          name: "Local Ollama",
          type: "ai",
          fields_set: ["base_url"],
          used_by: [],
          created_at: "2026-12-24T15:00:00.000Z",
          updated_at: "2026-12-24T15:00:00.000Z",
        }}
        onSaved={() => {}}
        onCancel={() => {}}
      />,
    );

    expect(await screen.findByLabelText("Name")).toHaveValue("Local Ollama");
    expect(screen.getByLabelText("Base URL")).toHaveValue("");
    expect(screen.getByLabelText("API key")).toHaveValue("");
    expect(
      screen.getAllByText(/A stored value is kept unless you enter a new one/),
    ).toHaveLength(1);
    expect(screen.queryByLabelText("Type")).not.toBeInTheDocument();
  });
  it("removes an optional stored value by sending an empty string", async () => {
    let sent: CredentialInput | undefined;
    server.use(
      http.put("/api/credentials/:id", async ({ request }) => {
        sent = (await request.json()) as CredentialInput;
        return HttpResponse.json({
          id: "cred_ai",
          name: sent.name,
          type: sent.type,
          fields_set: sent.data.api_key === "" ? ["base_url"] : ["base_url", "api_key"],
          used_by: [],
          created_at: "2026-12-24T15:00:00.000Z",
          updated_at: "2026-12-24T15:00:00.000Z",
        });
      }),
    );
    const onSaved = vi.fn();
    const user = userEvent.setup();
    withClient(
      <EditCredentialForm
        credential={{
          id: "cred_ai",
          name: "Local Ollama",
          type: "ai",
          fields_set: ["base_url", "api_key"],
          used_by: [],
          created_at: "2026-12-24T15:00:00.000Z",
          updated_at: "2026-12-24T15:00:00.000Z",
        }}
        onSaved={onSaved}
        onCancel={() => {}}
      />,
    );

    expect(await screen.findByLabelText("Base URL")).toBeInTheDocument();
    // Required stored fields cannot be removed.
    expect(
      screen.queryByRole("checkbox", { name: /Remove stored value for Base URL/ }),
    ).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("checkbox", { name: "Remove stored value for API key" }),
    );
    expect(screen.getByLabelText("API key")).toBeDisabled();
    expect(
      screen.getByText(/The stored value will be removed when you save/),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    expect(sent).toEqual({
      name: "Local Ollama",
      type: "ai",
      data: { api_key: "" },
    });
    expect(onSaved.mock.calls[0]?.[0]).toMatchObject({ fields_set: ["base_url"] });
  });
});

describe("Inspector integration", () => {
  it("creates and selects a credential through the exported CredentialForm slot", async () => {
    const descriptor: NodeDescriptor = {
      type: "ai.generate",
      version: 1,
      name: "AI",
      description: "Generate text.",
      group: "ai",
      icon: "sparkles",
      inputs: ["main"],
      safe_to_repeat: false,
      params: [
        {
          key: "credential",
          label: "Credential",
          help: null,
          kind: { type: "credential", value: "ai" },
          required: false,
          default: null,
          expressions: false,
          once: false,
          show_when: null,
        },
      ],
    };
    let latest: WorkflowNode = {
      id: "generate",
      type: "ai.generate",
      type_version: 1,
      name: "Generate",
      position: { x: 0, y: 0 },
      params: {},
    };
    function Harness() {
      const [node, setNode] = useState(latest);
      return (
        <Inspector
          node={node}
          descriptor={descriptor}
          onChange={(next) => {
            latest = next;
            setNode(next);
          }}
          onClose={() => {}}
          timezone="UTC"
          components={{ CredentialForm }}
        />
      );
    }
    const user = userEvent.setup();
    withClient(<Harness />);

    await user.click(await screen.findByRole("button", { name: "New credential" }));
    const dialog = await screen.findByRole("dialog", { name: "New credential" });
    await user.type(await within(dialog).findByLabelText("Name"), "Hosted");
    await user.type(within(dialog).getByLabelText("Base URL"), "http://ai.test/v1");
    await user.click(within(dialog).getByRole("button", { name: "Create credential" }));

    await waitFor(() =>
      expect(screen.getByRole("combobox", { name: "Credential" })).toHaveTextContent("Hosted"),
    );
    expect(latest.params.credential).toMatch(/^cred_/);
  });
});

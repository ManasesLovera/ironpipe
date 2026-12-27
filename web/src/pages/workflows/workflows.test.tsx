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
import type { WorkflowDetail } from "@/lib/api/types";
import { setTheme } from "@/lib/theme";
import { handlers } from "@/mocks/handlers";
import { data, resetMocks } from "@/mocks/state";
import { createAppRouter } from "@/router";

vi.setConfig({ testTimeout: 30_000 });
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

function openWorkflows() {
  const router = createAppRouter(createMemoryHistory({ initialEntries: ["/"] }));
  render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { router, user: userEvent.setup() };
}

function visibleWorkflowNames() {
  const table = screen.getByRole("table", { name: "Workflows" });
  return within(table)
    .getAllByRole("row")
    .slice(1)
    .map((row) => within(row).getAllByRole("cell")[0]?.textContent?.trim());
}

function makeWorkflow(index: number): WorkflowDetail {
  const id = `wf_bulk_${index}`;
  const ts = new Date(Date.UTC(2026, 11, 1, 0, index)).toISOString();
  return {
    id,
    draft: {
      format: 1,
      name: `Automation ${String(index).padStart(2, "0")}`,
      settings: {
        timezone: "UTC",
        timeout_ms: 300_000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          id: "start",
          type: "trigger.manual",
          type_version: 1,
          name: "Manual start",
          position: { x: 0, y: 0 },
          params: {},
        },
      ],
      edges: [],
    },
    revision: 1,
    published_version_id: index % 2 === 0 ? `${id}_v1` : null,
    archived: false,
    created_at: ts,
    updated_at: ts,
    problems: { errors: [], warnings: [] },
  };
}

describe("WorkflowsPage states", () => {
  it("shows a loading state while fetching workflows", async () => {
    let release: (() => void) | undefined;
    server.use(
      http.get("/api/workflows", async () => {
        await new Promise<void>((resolve) => {
          release = resolve;
        });
        return HttpResponse.json({ workflows: [], total: 0 });
      }),
    );

    openWorkflows();
    expect(await screen.findByRole("heading", { name: "Workflows" })).toBeInTheDocument();
    await waitFor(() => expect(release).toBeTypeOf("function"));
    expect(screen.getByText("Loading")).toBeInTheDocument();
    release?.();
    expect(await screen.findByText("No workflows yet")).toBeInTheDocument();
  });

  it("shows an empty state with a primary creation action", async () => {
    data.workflows = [];
    const { user } = openWorkflows();

    expect(await screen.findByText("No workflows yet")).toBeInTheDocument();
    const emptyButton = screen
      .getAllByRole("button", { name: "New workflow" })
      .find((el) => el.closest("header") === null);
    await user.click(emptyButton!);
    expect(await screen.findByRole("dialog", { name: "New workflow" })).toBeInTheDocument();
  });

  it("shows an error state and retries loading", async () => {
    let fail = true;
    server.use(
      http.get("/api/workflows", () =>
        fail
          ? HttpResponse.json(
              { error: { code: "internal", message: "Could not load workflows.", run_id: null, issues: [] } },
              { status: 500 },
            )
          : HttpResponse.json({ workflows: [], total: 0 }),
      ),
    );

    const { user } = openWorkflows();
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not load workflows.");

    fail = false;
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("No workflows yet")).toBeInTheDocument();
  });

  it("renders a long list cleanly with a total count", async () => {
    data.workflows = Array.from({ length: 55 }, (_, i) => makeWorkflow(i + 1));
    openWorkflows();

    expect(await screen.findByText("Automation 01")).toBeInTheDocument();
    expect(screen.getByText("Automation 55")).toBeInTheDocument();
    expect(screen.getByText("Showing 55 of 55 workflows")).toBeInTheDocument();
  });
});

describe("WorkflowsPage last run", () => {
  it("shows the latest run's status, or that there is none", async () => {
    const [ran, idle] = [makeWorkflow(1), makeWorkflow(2)];
    data.workflows = [ran, idle];
    data.runs = [{ ...data.runs[0]!, workflow_id: ran.id, status: "failed" }];
    openWorkflows();

    const ranRow = await screen.findByRole("row", { name: /Automation 01/ });
    expect(within(ranRow).getByText("Failed")).toBeInTheDocument();
    expect(within(ranRow).queryByText("No runs yet")).not.toBeInTheDocument();
    const idleRow = screen.getByRole("row", { name: /Automation 02/ });
    expect(within(idleRow).getByText("No runs yet")).toBeInTheDocument();
  });

  it("loads the list again on every visit", async () => {
    const workflow = makeWorkflow(1);
    data.workflows = [workflow];
    const run = { ...data.runs[0]!, workflow_id: workflow.id, status: "failed" as const };
    data.runs = [];
    const { router } = openWorkflows();
    expect(await screen.findByText("No runs yet")).toBeInTheDocument();

    await router.navigate({ to: "/credentials" });
    await waitFor(() => expect(screen.queryByText("No runs yet")).not.toBeInTheDocument());
    data.runs = [run];
    await router.navigate({ to: "/" });
    expect(await screen.findByText("Failed")).toBeInTheDocument();
    expect(screen.queryByText("No runs yet")).not.toBeInTheDocument();
  });
});

describe("WorkflowsPage search, sort, and row actions", () => {
  it("filters workflows by search and offers to clear when nothing matches", async () => {
    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");
    expect(screen.getByText("Daily sales report")).toBeInTheDocument();

    const search = screen.getByLabelText("Search workflows");
    await user.type(search, "chatbot");
    await waitFor(() => {
      expect(screen.queryByText("Daily sales report")).not.toBeInTheDocument();
    });
    expect(screen.getByText("Support chatbot")).toBeInTheDocument();

    await user.clear(search);
    await user.type(search, "nonexistent");
    expect(await screen.findByText("No matching workflows")).toBeInTheDocument();

    const clearButtons = screen.getAllByRole("button", { name: "Clear search" });
    await user.click(clearButtons[clearButtons.length - 1]!);
    expect(await screen.findByText("Daily sales report")).toBeInTheDocument();
  });

  it("sorts workflows from the sort selector", async () => {
    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");
    expect(visibleWorkflowNames()).toEqual(["Support chatbot", "Daily sales report"]);

    await user.click(screen.getByRole("combobox", { name: "Sort by" }));
    await user.click(await screen.findByRole("option", { name: "Name (A–Z)" }));
    await waitFor(() =>
      expect(visibleWorkflowNames()).toEqual(["Daily sales report", "Support chatbot"]),
    );

    await user.click(await screen.findByRole("combobox", { name: "Sort by" }));
    await user.click(await screen.findByRole("option", { name: "Recently updated" }));
    await waitFor(() =>
      expect(visibleWorkflowNames()).toEqual(["Support chatbot", "Daily sales report"]),
    );
  });

  it("duplicates and archives a workflow with confirmation", async () => {
    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "Actions for Support chatbot" }));
    await user.click(await screen.findByRole("menuitem", { name: "Duplicate" }));
    expect(await screen.findByText("Support chatbot copy")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Actions for Support chatbot copy" }));
    await user.click(await screen.findByRole("menuitem", { name: "Archive" }));

    const dialog = await screen.findByRole("alertdialog", { name: "Archive Support chatbot copy?" });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();

    await user.click(within(dialog).getByRole("button", { name: "Archive workflow" }));
    await waitFor(() => {
      expect(screen.queryByText("Support chatbot copy")).not.toBeInTheDocument();
    });
  });

  it("opens publish dialog for a draft workflow and publishes it", async () => {
    const { user } = openWorkflows();
    await screen.findByText("Daily sales report");

    await user.click(screen.getByRole("button", { name: "Actions for Daily sales report" }));
    await user.click(await screen.findByRole("menuitem", { name: "Publish" }));

    const dialog = await screen.findByRole("dialog", { name: "Publish Daily sales report" });
    await user.type(await within(dialog).findByLabelText("Version name"), "Initial release");
    await user.click(within(dialog).getByRole("button", { name: "Publish workflow" }));

    await waitFor(() => {
      expect(dialog).not.toBeInTheDocument();
    });
    expect(data.workflows.find((w) => w.id === "wf_report")?.published_version_id).toBeTruthy();
  });

  it("exports workflow JSON as a download", async () => {
    const createObjectURL = vi.fn(() => "blob:mock-export");
    const revokeObjectURL = vi.fn();
    Object.defineProperty(URL, "createObjectURL", { value: createObjectURL, configurable: true });
    Object.defineProperty(URL, "revokeObjectURL", { value: revokeObjectURL, configurable: true });
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});

    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "Actions for Support chatbot" }));
    await user.click(await screen.findByRole("menuitem", { name: "Export JSON" }));

    await waitFor(() => expect(clickSpy).toHaveBeenCalledTimes(1));
    expect(createObjectURL).toHaveBeenCalledTimes(1);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:mock-export");
    clickSpy.mockRestore();
  });

  it("keeps duplicate errors visible inline until dismissed", async () => {
    const wf = data.workflows.find((w) => w.draft.name === "Support chatbot")!;
    server.use(
      http.post(`/api/workflows/${wf.id}/duplicate`, () =>
        HttpResponse.json(
          { error: { code: "internal", message: "Could not duplicate workflow.", run_id: null, issues: [] } },
          { status: 500 },
        ),
      ),
    );

    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "Actions for Support chatbot" }));
    await user.click(await screen.findByRole("menuitem", { name: "Duplicate" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Could not duplicate workflow.");
    await user.click(screen.getByRole("button", { name: "Dismiss error" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("keeps export errors visible inline until dismissed", async () => {
    const wf = data.workflows.find((w) => w.draft.name === "Support chatbot")!;
    server.use(
      http.get(`/api/workflows/${wf.id}/export`, () =>
        HttpResponse.json(
          { error: { code: "internal", message: "Could not export workflow.", run_id: null, issues: [] } },
          { status: 500 },
        ),
      ),
    );

    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "Actions for Support chatbot" }));
    await user.click(await screen.findByRole("menuitem", { name: "Export JSON" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Could not export workflow.");
  });
});

describe("CreateWorkflowDialog", () => {
  it("validates name and creates a blank workflow", async () => {
    const { router, user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "New workflow" }));
    const dialog = await screen.findByRole("dialog", { name: "New workflow" });
    const nameInput = within(dialog).getByLabelText("Workflow name");

    await user.click(within(dialog).getByRole("button", { name: "Create workflow" }));
    expect(await within(dialog).findByText("Enter a workflow name.")).toBeInTheDocument();

    await user.type(nameInput, "Order alerts");
    await user.click(within(dialog).getByRole("button", { name: "Create workflow" }));

    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/workflows\/wf_/));
    expect(data.workflows.some((w) => w.draft.name === "Order alerts")).toBe(true);
  });

  it("creates a workflow from a bundled example", async () => {
    const { router, user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "New workflow" }));
    const dialog = await screen.findByRole("dialog", { name: "New workflow" });

    await user.click(within(dialog).getByRole("tab", { name: "Examples" }));
    const examples = within(dialog).getByRole("list", { name: "Bundled examples" });
    expect(within(examples).getByText("Support chatbot")).toBeInTheDocument();
    expect(within(examples).getByText("Error alert")).toBeInTheDocument();
    const useButtons = await within(dialog).findAllByRole("button", { name: "Use example" });
    await user.click(useButtons[0]!);

    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/workflows\/wf_/));
    expect(data.workflows.some((w) => w.draft.name === "Webhook to ticket")).toBe(true);
  });

  it("shows problems and creates nothing for an invalid JSON file or failed validation", async () => {
    const initialCount = data.workflows.length;
    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "New workflow" }));
    const dialog = await screen.findByRole("dialog", { name: "New workflow" });
    await user.click(within(dialog).getByRole("tab", { name: "Import file" }));

    const fileInput = dialog.querySelector('input[type="file"]') as HTMLInputElement;

    // 1. Malformed JSON syntax
    const badSyntax = new File(["{not valid json"], "broken.json", { type: "application/json" });
    await user.upload(fileInput, badSyntax);
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("not valid JSON");
    expect(data.workflows).toHaveLength(initialCount);

    // 2. Valid JSON that fails workflow validation on the server
    const invalidWorkflow = new File([JSON.stringify({ format: 99, name: "Bad" })], "invalid.json", {
      type: "application/json",
    });
    await user.upload(fileInput, invalidWorkflow);
    await user.click(within(dialog).getByRole("button", { name: "Import workflow" }));

    expect(await within(dialog).findByText("This is not an ironpipe workflow file.")).toBeInTheDocument();
    expect(data.workflows).toHaveLength(initialCount);
  });

  it("shows which credentials must be connected after a valid import", async () => {
    server.use(
      http.post("/api/workflows/import", async ({ request }) => {
        const draft = (await request.json()) as WorkflowDetail["draft"];
        const created: WorkflowDetail = {
          id: "wf_imported_cred",
          draft,
          revision: 1,
          published_version_id: null,
          archived: false,
          created_at: new Date().toISOString(),
          updated_at: new Date().toISOString(),
          problems: { errors: [], warnings: [] },
        };
        data.workflows.push(created);
        return HttpResponse.json(
          {
            workflow: created,
            required_credential_types: ["ai", "telegram"],
          },
          { status: 201 },
        );
      }),
    );

    const { router, user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "New workflow" }));
    const dialog = await screen.findByRole("dialog", { name: "New workflow" });
    await user.click(within(dialog).getByRole("tab", { name: "Import file" }));

    const fileInput = dialog.querySelector('input[type="file"]') as HTMLInputElement;
    const validFile = new File(
      [
        JSON.stringify({
          format: 1,
          name: "AI Telegram bot",
          settings: {
            timezone: "UTC",
            timeout_ms: 300_000,
            error_workflow: null,
            save_runs: "all",
          },
          nodes: [],
          edges: [],
        }),
      ],
      "ai-bot.json",
      { type: "application/json" },
    );

    await user.upload(fileInput, validFile);
    await user.click(within(dialog).getByRole("button", { name: "Import workflow" }));

    expect(await within(dialog).findByText("Credentials to connect")).toBeInTheDocument();
    expect(within(dialog).getByText("AI provider")).toBeInTheDocument();
    expect(within(dialog).getByText("Telegram bot")).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Open workflow" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/workflows/wf_imported_cred"));
  });

  it("resets to the requested tab when reopened", async () => {
    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");

    // Open, switch to Examples, and cancel.
    await user.click(screen.getByRole("button", { name: "New workflow" }));
    let dialog = await screen.findByRole("dialog", { name: "New workflow" });
    await user.click(within(dialog).getByRole("tab", { name: "Examples" }));
    expect(within(dialog).getByRole("tab", { name: "Examples" })).toHaveAttribute("aria-selected", "true");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(dialog).not.toBeInTheDocument());

    // Reopen via header button — must open on Blank, not Examples.
    await user.click(screen.getByRole("button", { name: "New workflow" }));
    dialog = await screen.findByRole("dialog", { name: "New workflow" });
    expect(within(dialog).getByRole("tab", { name: "Blank" })).toHaveAttribute("aria-selected", "true");
  });

  it("opens the import tab from the command menu even after another tab was used", async () => {
    const { user } = openWorkflows();
    await screen.findByText("Support chatbot");

    await user.click(screen.getByRole("button", { name: "New workflow" }));
    let dialog = await screen.findByRole("dialog", { name: "New workflow" });
    await user.click(within(dialog).getByRole("tab", { name: "Examples" }));
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(dialog).not.toBeInTheDocument());

    await user.click(screen.getByRole("button", { name: "Commands" }));
    await user.click(await screen.findByRole("option", { name: "Import workflow JSON" }));

    dialog = await screen.findByRole("dialog", { name: "New workflow" });
    expect(within(dialog).getByRole("tab", { name: "Import file" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });
});

describe.each(["light", "dark"] as const)("accessibility in %s theme", (theme) => {
  it("has no axe violations on the workflow list", async () => {
    setTheme(theme);
    openWorkflows();
    await screen.findByText("Support chatbot");

    const result = await axe.run(
      { include: [document.body] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(result.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
  });
});

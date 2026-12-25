import "@/components/app/test-env";
import "@/features/canvas/test-env";

import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import {
  act,
  cleanup,
  configure,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw";
import { setupServer } from "msw/node";
import { toast } from "sonner";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Providers } from "@/components/app/Providers";
import type {
  RunDetail,
  RunEvent,
  RunEventKind,
  RunStatus,
  RunStep,
  RunSummary,
  StepData,
  Workflow,
  WorkflowDetail,
} from "@/lib/api/types";
import { handlers } from "@/mocks/handlers";
import { data, resetMocks } from "@/mocks/state";
import { createAppRouter } from "@/router";

vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 5000 });

const server = setupServer(...handlers);
const baseEventSource = globalThis.EventSource;

beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => {
  resetMocks();
  toast.dismiss();
  // jsdom has no layout; give the data viewer's scroll area a size so rows draw.
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(560);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(800);
});
afterEach(() => {
  cleanup();
  toast.dismiss();
  server.resetHandlers();
  vi.restoreAllMocks();
  globalThis.EventSource = baseEventSource;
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

type AppRouter = ReturnType<typeof createAppRouter>;
const pathname = (router: AppRouter) => router.state.location.pathname;
const search = (router: AppRouter) => router.state.location.searchStr;

async function noAxeViolations() {
  const result = await axe.run(
    { include: [document.body], exclude: ["option"] },
    { rules: { "color-contrast": { enabled: false } } },
  );
  expect(result.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
}

function storedRun(id: string): RunDetail {
  const found = data.runs.find((run) => run.id === id);
  if (!found) throw new Error(`No mock run ${id}`);
  return structuredClone(found);
}

async function chooseOption(user: ReturnType<typeof userEvent.setup>, label: string, option: string) {
  const trigger = screen.getByLabelText(label);
  trigger.focus();
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("option", { name: option }));
}

describe("run lists", () => {
  it("lists every workflow's runs newest first with status, trigger, and duration", async () => {
    open("/runs");
    expect(await screen.findByRole("heading", { level: 1, name: "Runs" })).toBeInTheDocument();
    const table = await screen.findByRole("table", { name: "Runs" });
    const rows = within(table).getAllByRole("row");
    expect(rows).toHaveLength(5);

    const live = within(rows[1]!);
    expect(live.getByRole("link", { name: "Open run run_live" })).toBeInTheDocument();
    expect(live.getByText("Running")).toBeInTheDocument();
    expect(live.getByText("Daily sales report")).toBeInTheDocument();
    expect(live.getByText("—")).toBeInTheDocument();

    const failed = within(rows[2]!);
    expect(failed.getByRole("link", { name: "Open run run_failed" })).toBeInTheDocument();
    expect(failed.getByText("Failed")).toBeInTheDocument();
    expect(failed.getByText("Support chatbot")).toBeInTheDocument();
    expect(failed.getByText("Published")).toBeInTheDocument();
    expect(failed.getByText("chat")).toBeInTheDocument();
    expect(failed.getByText("1.4 s")).toBeInTheDocument();

    expect(screen.getByText("Showing all 4 runs")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Open workflow" })).not.toBeInTheDocument();
  });

  it("keeps filters in the URL across refresh and the back button", async () => {
    const { router, user } = open("/runs");
    await screen.findByRole("table", { name: "Runs" });
    expect(screen.getByLabelText("Status")).toHaveTextContent("All statuses");

    await chooseOption(user, "Status", "Failed");
    await waitFor(() => expect(search(router)).toContain("status=failed"));
    await waitFor(() => expect(screen.queryByRole("link", { name: "Open run run_ok" })).not.toBeInTheDocument());
    expect(await screen.findByRole("link", { name: "Open run run_failed" })).toBeInTheDocument();

    await chooseOption(user, "Mode", "Published");
    await waitFor(() => expect(search(router)).toContain("mode=published"));
    expect(search(router)).toContain("status=failed");
    expect(screen.getByLabelText("Status")).toHaveTextContent("Failed");
    expect(screen.getByLabelText("Mode")).toHaveTextContent("Published");
    expect(screen.queryByRole("link", { name: "Open run run_ok" })).not.toBeInTheDocument();

    await user.click(await screen.findByRole("link", { name: "Open run run_failed" }));
    await waitFor(() => expect(pathname(router)).toBe("/runs/run_failed"));
    expect(search(router)).toContain("status=failed");
    expect(search(router)).toContain("mode=published");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });

    act(() => router.history.back());
    await waitFor(() => expect(pathname(router)).toBe("/runs"));
    await screen.findByRole("table", { name: "Runs" });
    expect(search(router)).toContain("status=failed");
    expect(search(router)).toContain("mode=published");
    expect(screen.getByLabelText("Status")).toHaveTextContent("Failed");
    expect(screen.getByLabelText("Mode")).toHaveTextContent("Published");
    expect(screen.getByRole("link", { name: "Open run run_failed" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Open run run_ok" })).not.toBeInTheDocument();

    const href = router.state.location.href;
    cleanup();
    const refreshed = open(href);
    await screen.findByRole("table", { name: "Runs" });
    expect(refreshed.router.state.location.searchStr).toContain("status=failed");
    expect(screen.getByLabelText("Status")).toHaveTextContent("Failed");
    expect(screen.getByLabelText("Mode")).toHaveTextContent("Published");
    expect(screen.getByRole("link", { name: "Open run run_failed" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Open run run_ok" })).not.toBeInTheDocument();
  });

  it("scopes runs to one workflow and keeps filters on its links", async () => {
    const { router, user } = open("/workflows/wf_chat/runs");
    await screen.findByRole("table", { name: "Runs" });
    expect(screen.getByText("Run history for Support chatbot.")).toBeInTheDocument();
    expect(screen.queryByRole("columnheader", { name: "Workflow" })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open run run_ok" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open run run_failed" })).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Open run run_live" })).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open workflow" })).toHaveAttribute("href", "/workflows/wf_chat");
    expect(screen.getByRole("link", { name: "Open run run_ok" })).toHaveAttribute(
      "href",
      "/runs/run_ok?from=workflow",
    );

    await user.click(screen.getByRole("link", { name: "Open run run_ok" }));
    await waitFor(() => expect(pathname(router)).toBe("/runs/run_ok"));
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    expect(screen.getByRole("link", { name: "All runs" })).toHaveAttribute("href", "/runs");
    expect(screen.getByRole("link", { name: "Workflow runs" })).toHaveAttribute(
      "href",
      "/workflows/wf_chat/runs",
    );

    act(() => router.history.back());
    await waitFor(() => expect(pathname(router)).toBe("/workflows/wf_chat/runs"));
    await screen.findByRole("table", { name: "Runs" });

    cleanup();
    const filtered = open("/workflows/wf_chat/runs?status=failed&mode=published");
    await screen.findByRole("table", { name: "Runs" });
    const failed = screen.getByRole("link", { name: "Open run run_failed" });
    expect(failed.getAttribute("href")).toContain("status=failed");
    expect(failed.getAttribute("href")).toContain("mode=published");
    expect(failed.getAttribute("href")).toContain("from=workflow");
    expect(screen.queryByRole("link", { name: "Open run run_ok" })).not.toBeInTheDocument();
    await filtered.user.click(failed);
    await waitFor(() => expect(pathname(filtered.router)).toBe("/runs/run_failed"));
    const workflowRuns = await screen.findByRole("link", { name: "Workflow runs" });
    expect(workflowRuns.getAttribute("href")).toContain("/workflows/wf_chat/runs");
    expect(workflowRuns.getAttribute("href")).toContain("status=failed");
    expect(workflowRuns.getAttribute("href")).toContain("mode=published");
    await filtered.user.click(workflowRuns);
    await waitFor(() => expect(pathname(filtered.router)).toBe("/workflows/wf_chat/runs"));
    await screen.findByRole("table", { name: "Runs" });
    expect(screen.getByLabelText("Status")).toHaveTextContent("Failed");
    expect(screen.getByLabelText("Mode")).toHaveTextContent("Published");
  });

  it("explains empty lists and clears filters", async () => {
    server.use(http.get("/api/runs", () => HttpResponse.json({ runs: [], next: null })));
    const { router, user } = open("/runs?status=cancelled");
    expect(await screen.findByRole("heading", { name: "No matching runs" })).toBeInTheDocument();
    expect(screen.getByText("No runs match these filters.")).toBeInTheDocument();
    const clearButtons = screen.getAllByRole("button", { name: "Clear filters" });
    await user.click(clearButtons.at(-1)!);
    await waitFor(() => expect(search(router)).not.toContain("status"));
    expect(await screen.findByRole("heading", { name: "No runs yet" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Browse workflows" })).toHaveAttribute("href", "/");
  });

  it("loads 10,000 runs by page", async () => {
    const total = 10_000;
    const requests: URL[] = [];
    const makeRun = (index: number): RunSummary => {
      const n = String(index).padStart(5, "0");
      const created = new Date(Date.UTC(2026, 11, 25, 12, 0, 0) - index * 1000).toISOString();
      return {
        id: `run_${n}`,
        workflow_id: "wf_chat",
        workflow_name: "Support chatbot",
        version_id: null,
        trigger_node: "chat",
        mode: "manual",
        status: "success",
        parent_run_id: null,
        error: null,
        created_at: created,
        started_at: created,
        ended_at: new Date(Date.parse(created) + 500).toISOString(),
      };
    };
    server.use(
      http.get("/api/runs", ({ request }) => {
        const url = new URL(request.url);
        requests.push(url);
        const limit = Number(url.searchParams.get("limit") ?? "50");
        const after = url.searchParams.get("after_id");
        const start = after ? Number(after.split("_")[1]) + 1 : 0;
        const count = Math.min(limit, total - start);
        const runs = Array.from({ length: count }, (_, offset) => makeRun(start + offset));
        const nextStart = start + count;
        return HttpResponse.json({
          runs,
          next:
            nextStart < total
              ? { created_at: runs.at(-1)!.created_at, id: runs.at(-1)!.id }
              : null,
        });
      }),
    );
    const { user } = open("/runs");
    await screen.findByRole("table", { name: "Runs" });
    expect(screen.getAllByRole("link", { name: /^Open run / })).toHaveLength(50);
    expect(screen.queryByRole("link", { name: "Open run run_01000" })).not.toBeInTheDocument();
    expect(screen.getByText("Showing 50 runs")).toBeInTheDocument();
    expect(requests).toHaveLength(1);
    expect(requests[0]!.searchParams.get("limit")).toBe("50");
    expect(requests[0]!.searchParams.has("after_id")).toBe(false);

    await user.click(screen.getByRole("button", { name: "Load more runs" }));
    await waitFor(() => expect(screen.getAllByRole("link", { name: /^Open run / })).toHaveLength(100));
    expect(screen.getByRole("link", { name: "Open run run_00050" })).toBeInTheDocument();
    expect(screen.getByText("Showing 100 runs")).toBeInTheDocument();
    expect(requests).toHaveLength(2);
    expect(requests[1]!.searchParams.get("limit")).toBe("50");
    expect(requests[1]!.searchParams.get("after_id")).toBe("run_00049");
    expect(requests[1]!.searchParams.get("after_created_at")).toBeTruthy();
  });

  it("polls an idle list so a new run appears without Refresh", async () => {
    const base = storedRun("run_ok");
    const makeSummary = (overrides: Partial<RunSummary> = {}): RunSummary => ({
      id: base.id,
      workflow_id: base.workflow_id,
      workflow_name: base.workflow_name,
      version_id: base.version_id,
      trigger_node: base.trigger_node,
      mode: base.mode,
      status: base.status,
      parent_run_id: base.parent_run_id,
      error: base.error,
      created_at: base.created_at,
      started_at: base.started_at,
      ended_at: base.ended_at,
      ...overrides,
    });
    let rows: RunSummary[] = [makeSummary()];
    server.use(http.get("/api/runs", () => HttpResponse.json({ runs: rows, next: null })));
    open("/runs");
    await screen.findByRole("link", { name: "Open run run_ok" });
    expect(screen.queryByRole("link", { name: "Open run run_new" })).not.toBeInTheDocument();

    rows = [
      makeSummary({
        id: "run_new",
        status: "running",
        mode: "published",
        created_at: "2026-12-25T14:00:00.000Z",
        started_at: "2026-12-25T14:00:00.000Z",
        ended_at: null,
      }),
      ...rows,
    ];
    await waitFor(
      () => expect(screen.getByRole("link", { name: "Open run run_new" })).toBeInTheDocument(),
      { timeout: 9000 },
    );
    expect(screen.getByText("Running")).toBeInTheDocument();
  });

  it("updates the list live while a run is active", async () => {
    let status: RunStatus = "running";
    const base = storedRun("run_live");
    const summary = (): RunSummary => ({
      id: base.id,
      workflow_id: base.workflow_id,
      workflow_name: base.workflow_name,
      version_id: base.version_id,
      trigger_node: base.trigger_node,
      mode: base.mode,
      status,
      parent_run_id: base.parent_run_id,
      error: null,
      created_at: base.created_at,
      started_at: base.started_at,
      ended_at:
        status === "success" && base.started_at
          ? new Date(Date.parse(base.started_at) + 1400).toISOString()
          : null,
    });
    server.use(http.get("/api/runs", () => HttpResponse.json({ runs: [summary()], next: null })));
    open("/runs");
    const row = () => screen.getByRole("link", { name: "Open run run_live" }).closest("tr")!;
    await waitFor(() => expect(within(row()).getByText("Running")).toBeInTheDocument());
    status = "success";
    await waitFor(() => expect(within(row()).getByText("Success")).toBeInTheDocument(), {
      timeout: 5000,
    });
    expect(within(row()).getByText("1.4 s")).toBeInTheDocument();
  });
});

describe("run detail", () => {
  it("opens the version the run used even after the draft changed", async () => {
    const stored = storedRun("run_failed");
    data.workflows[0]!.draft.name = "Changed draft";
    data.workflows[0]!.draft.nodes[2]!.name = "Changed step";
    server.use(http.get("/api/runs/run_failed", () => HttpResponse.json(stored)));

    open("/runs/run_failed");
    expect(await screen.findByRole("heading", { level: 1, name: "Support chatbot" })).toBeInTheDocument();
    expect(
      await screen.findByRole("group", { name: /Create ticket, HTTP Request step, Failed/ }),
    ).toBeInTheDocument();
    expect(screen.queryByText("Changed step")).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Changed draft" })).not.toBeInTheDocument();
  });

  it("shows a run-level failure without a failed step", async () => {
    const base = storedRun("run_ok");
    const run: RunDetail = {
      ...base,
      id: "run_timeout",
      status: "failed",
      error: {
        node_id: null,
        error: { code: "run_timeout", message: "The run timed out.", retryable: false },
      },
    };
    server.use(http.get("/api/runs/run_timeout", () => HttpResponse.json(run)));
    open("/runs/run_timeout");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Run failed");
    expect(alert).toHaveTextContent("The run timed out.");
    expect(alert).toHaveTextContent("run_timeout");
    expect(alert).not.toHaveTextContent("Unknown step");
    expect(screen.queryByRole("button", { name: "Show step" })).not.toBeInTheDocument();
    expect(
      await screen.findByRole("group", { name: /Chat message, Chat message step, Success/ }),
    ).toBeInTheDocument();
  });

  it("puts the failed step and its message first, with timeline, logs, and data", async () => {
    const base = storedRun("run_failed");
    const error = {
      code: "http_503",
      message: "Create ticket returned 503. Try again or check the service.",
      retryable: true,
    };
    const step = (index: number, overrides: Partial<RunStep>): RunStep => ({
      ...base.steps[index]!,
      ...overrides,
    });
    const run: RunDetail = {
      ...base,
      id: "run_broken",
      error: { node_id: "ticket", error },
      steps: [
        step(0, {
          seq: 1,
          status: "success",
          attempts: 1,
          duration_ms: 120,
          item_counts: { main: 1 },
          error: null,
          logs: [{ level: "info", message: "Accepted message" }],
        }),
        step(1, {
          seq: 2,
          status: "success",
          attempts: 2,
          duration_ms: 300,
          item_counts: { true: 1 },
          error: null,
          logs: [{ level: "warn", message: "Slow response" }],
        }),
        step(2, {
          seq: 3,
          status: "failed",
          attempts: 3,
          duration_ms: 500,
          item_counts: {},
          error,
          logs: [{ level: "error", message: "Create ticket returned 503" }],
        }),
      ],
    };
    server.use(
      http.get("/api/runs/run_broken", () => HttpResponse.json(run)),
      http.get("/api/runs/run_broken/steps/:node/data", () =>
        HttpResponse.json(data.stepData as StepData),
      ),
    );

    const { user } = open("/runs/run_broken");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Failed at Create ticket");
    expect(alert).toHaveTextContent(error.message);
    const canvas = await screen.findByRole("region", { name: "Workflow canvas" });
    expect(alert.compareDocumentPosition(canvas) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(
      await screen.findByRole("group", { name: /Create ticket, HTTP Request step, Failed/ }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("group", { name: /Chat message, Chat message step, Success/ }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add step" })).not.toBeInTheDocument();

    const timeline = await screen.findByRole("list", { name: "Run timeline" });
    expect(within(timeline).getByText("120 ms")).toBeInTheDocument();
    expect(within(timeline).getByText("300 ms")).toBeInTheDocument();
    expect(within(timeline).getByText("500 ms")).toBeInTheDocument();
    expect(within(timeline).getByText("2 attempts")).toBeInTheDocument();
    expect(within(timeline).getByText("3 attempts")).toBeInTheDocument();
    expect(within(timeline).getByText("Accepted message")).toBeInTheDocument();
    expect(within(timeline).getByText("Slow response")).toBeInTheDocument();
    expect(within(timeline).getByText("Create ticket returned 503")).toBeInTheDocument();

    const panel = screen.getByRole("complementary", { name: "Step details" });
    expect(within(panel).getByRole("heading", { name: "Create ticket" })).toBeInTheDocument();
    expect(within(panel).getByText("3 attempts")).toBeInTheDocument();
    expect(within(panel).getByText("http_503")).toBeInTheDocument();
    expect(await within(panel).findByText("4127")).toBeInTheDocument();
    await user.click(within(panel).getByRole("tab", { name: "Input" }));
    expect(await within(panel).findByText("The site is down")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Show step" }));
    expect(screen.getByRole("group", { name: /Create ticket/ })).toHaveFocus();
  });

  it("shows waits in the timeline", async () => {
    open("/runs/run_wait");
    expect(await screen.findByRole("heading", { level: 1, name: "Daily sales report" })).toBeInTheDocument();
    const timeline = await screen.findByRole("list", { name: "Run timeline" });
    expect(within(timeline).getByText(/Waiting since/)).toBeInTheDocument();
    expect(within(timeline).getAllByText("1 attempt").length).toBeGreaterThan(0);
    const panel = screen.getByRole("complementary", { name: "Step details" });
    expect(within(panel).getByText(/Waiting since/)).toBeInTheDocument();
  });

  it("says when saved data was removed", async () => {
    server.use(
      http.get("/api/runs/run_ok/steps/:node/data", () =>
        HttpResponse.json({ input: null, output: null }),
      ),
    );
    open("/runs/run_ok");
    const panel = await screen.findByRole("complementary", { name: "Step details" });
    expect(
      await within(panel).findByText(
        "Saved data was removed by the workflow's save setting or retention.",
      ),
    ).toBeInTheDocument();
  });

  it("explains a missing run and returns to the list", async () => {
    const { router, user } = open("/runs/run_missing");
    expect(await screen.findByText("That item no longer exists.")).toBeInTheDocument();
    await user.click(screen.getByRole("link", { name: "All runs" }));
    await waitFor(() => expect(pathname(router)).toBe("/runs"));
    await screen.findByRole("table", { name: "Runs" });
  });
});

describe("run actions", () => {
  it("cancels an active run after confirmation", async () => {
    const { user } = open("/runs/run_live");
    await screen.findByRole("heading", { level: 1, name: "Daily sales report" });
    await user.click(await screen.findByRole("button", { name: "Cancel run" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Cancel run run_live?" });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await user.click(within(dialog).getByRole("button", { name: "Cancel run" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(await screen.findByRole("button", { name: "Retry run" })).toBeInTheDocument();
    expect(await screen.findByText("Run cancelled")).toBeInTheDocument();
    expect(screen.getAllByText("Cancelled").length).toBeGreaterThan(0);
    expect(screen.queryByRole("button", { name: "Cancel run" })).not.toBeInTheDocument();
  });

  it("retries a finished run with the chosen version and keeps filters", async () => {
    let body: unknown;
    const retried = storedRun("run_ok");
    retried.id = "run_retry";
    server.use(
      http.post("/api/runs/run_failed/retry", async ({ request }) => {
        body = await request.json();
        return HttpResponse.json({ run_id: "run_retry" }, { status: 202 });
      }),
      http.get("/api/runs/run_retry", () => HttpResponse.json(retried)),
    );
    const { router, user } = open("/runs/run_failed?status=failed&from=workflow");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    await user.click(await screen.findByRole("button", { name: "Retry run" }));
    const dialog = await screen.findByRole("dialog", { name: "Retry run run_failed?" });
    expect(within(dialog).getByRole("button", { name: /Original version/ })).toHaveFocus();
    expect(within(dialog).getByText("The workflow as it ran for this run.")).toBeInTheDocument();
    expect(within(dialog).getByText("The workflow's current published version.")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: /Current version/ }));
    await waitFor(() => expect(body).toEqual({ version: "current" }));
    await waitFor(() => expect(pathname(router)).toBe("/runs/run_retry"));
    expect(search(router)).toContain("status=failed");
    expect(search(router)).toContain("from=workflow");
    expect(await screen.findByText("Retry started")).toBeInTheDocument();
    expect(await screen.findByRole("heading", { level: 1, name: "Support chatbot" })).toBeInTheDocument();
  });

  it("closes the retry dialog with Esc and returns focus to Retry run", async () => {
    const { user } = open("/runs/run_failed");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    const retry = await screen.findByRole("button", { name: "Retry run" });
    await user.click(retry);
    const dialog = await screen.findByRole("dialog", { name: "Retry run run_failed?" });
    expect(within(dialog).getByRole("button", { name: /Original version/ })).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(retry).toHaveFocus();
  });

  it("deletes a finished run after confirmation and returns to the filtered list", async () => {
    const { router, user } = open("/runs/run_ok?from=workflow&status=success");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    await user.click(await screen.findByRole("button", { name: "Delete run" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Delete run run_ok?" });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    await waitFor(() => expect(screen.getByRole("button", { name: "Delete run" })).toHaveFocus());

    await user.click(screen.getByRole("button", { name: "Delete run" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Delete run run_ok?" });
    await user.click(within(confirm).getByRole("button", { name: "Delete run" }));
    await waitFor(() => expect(pathname(router)).toBe("/workflows/wf_chat/runs"));
    expect(search(router)).toContain("status=success");
    expect(await screen.findByText("Run history for Support chatbot.")).toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "No matching runs" })).toBeInTheDocument();
  });

  it("loads a run's data into the draft as mock data after confirmation", async () => {
    let saved: Workflow | null = null;
    let revision: number | null = null;
    server.use(
      http.put("/api/workflows/wf_chat", async ({ request }) => {
        const body = (await request.json()) as { revision: number; draft: Workflow };
        saved = body.draft;
        revision = body.revision;
        return HttpResponse.json({
          ...data.workflows[0]!,
          draft: body.draft,
          revision: body.revision + 1,
        } satisfies WorkflowDetail);
      }),
    );
    const { router, user } = open("/runs/run_ok");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    await user.click(await screen.findByRole("button", { name: "Debug in editor" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Load mock data from run run_ok?" });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    expect(dialog).toHaveTextContent("saves the draft");
    expect(saved).toBeNull();
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(saved).toBeNull();

    await user.click(screen.getByRole("button", { name: "Debug in editor" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Load mock data from run run_ok?" });
    await user.click(within(confirm).getByRole("button", { name: "Load mock data" }));
    await waitFor(() => expect(saved).not.toBeNull());
    expect(revision).toBe(3);
    const nodes = saved!.nodes;
    expect(nodes.find((node) => node.id === "chat")!.mock_output).toEqual([
      { json: { ticket: 4127, status: "open" } },
    ]);
    expect(nodes.find((node) => node.id === "ticket")!.mock_output).toEqual([
      { json: { ticket: 4127, status: "open" } },
    ]);
    expect(nodes.find((node) => node.id === "urgent")!.mock_output ?? null).toBeNull();
    await waitFor(() => expect(pathname(router)).toBe("/workflows/wf_chat"));
    expect(await screen.findByText(/Loaded mock data into 2 steps/)).toBeInTheDocument();
  });

  it("keeps the debug dialog open with an error when there is no data", async () => {
    let saved = false;
    server.use(
      http.get("/api/runs/run_ok/steps/:node/data", () =>
        HttpResponse.json({ input: null, output: null }),
      ),
      http.put("/api/workflows/wf_chat", () => {
        saved = true;
        return HttpResponse.json(data.workflows[0]!);
      }),
    );
    const { user } = open("/runs/run_ok");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    await user.click(await screen.findByRole("button", { name: "Debug in editor" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Load mock data from run run_ok?" });
    await user.click(within(dialog).getByRole("button", { name: "Load mock data" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "This run has no saved step data to load into the draft.",
    );
    expect(saved).toBe(false);
  });

  it("opens the parent run and lists child runs", async () => {
    const child = storedRun("run_ok");
    child.id = "run_child";
    child.parent_run_id = "run_ok";
    child.created_at = "2026-12-24T15:00:02.000Z";
    data.runs.push(child);

    const parent = storedRun("run_ok");
    parent.id = "run_parent";
    parent.definition = {
      ...parent.definition,
      nodes: [
        ...parent.definition.nodes,
        {
          id: "call",
          type: "action.run_workflow",
          type_version: 1,
          name: "Call child",
          position: { x: 0, y: 0 },
          params: {},
        },
      ],
    };
    server.use(http.get("/api/runs/run_parent", () => HttpResponse.json(parent)));
    const childTwo = storedRun("run_ok");
    childTwo.id = "run_child2";
    childTwo.parent_run_id = "run_parent";
    childTwo.created_at = "2026-12-24T15:00:03.000Z";
    data.runs.push(childTwo);

    const { router, user } = open("/runs/run_parent");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    const childLink = await screen.findByRole("link", { name: "Child run run_child2" });
    expect(childLink).toHaveAttribute("href", "/runs/run_child2");
    expect(screen.queryByRole("link", { name: "Child run run_child" })).not.toBeInTheDocument();
    await user.click(childLink);
    await waitFor(() => expect(pathname(router)).toBe("/runs/run_child2"));
    const parentLink = await screen.findByRole("link", { name: "Parent run run_parent" });
    expect(parentLink).toHaveAttribute("href", "/runs/run_parent");
    const relation = parentLink.parentElement!;
    await waitFor(() => expect(within(relation).getByText("Success")).toBeInTheDocument());
    expect(within(relation).getByText("Support chatbot")).toBeInTheDocument();
  });
});

class FakeEventSource extends EventTarget {
  static instances: FakeEventSource[] = [];
  readonly url: string;
  onopen: ((event: Event) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  closed = false;
  private nextId = 0;

  constructor(url: string) {
    super();
    this.url = url;
    FakeEventSource.instances.push(this);
    queueMicrotask(() => {
      if (!this.closed) this.onopen?.(new Event("open"));
    });
  }

  close() {
    this.closed = true;
  }

  emit(kind: RunEventKind) {
    const event: RunEvent = {
      id: ++this.nextId,
      run_id: "run_live",
      at: "2026-12-24T15:00:10.000Z",
      ...kind,
    };
    this.dispatchEvent(new MessageEvent(kind.type, { data: JSON.stringify(event) }));
  }
}

describe("live run detail", () => {
  it("shows logs, streamed text, and the finished step as events arrive", async () => {
    FakeEventSource.instances = [];
    globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;
    open("/runs/run_live");
    await screen.findByRole("heading", { level: 1, name: "Daily sales report" });
    expect(await screen.findByText("Live updates on")).toBeInTheDocument();
    const source = FakeEventSource.instances.at(-1)!;
    expect(source.url).toBe("/api/runs/run_live/events");

    act(() => {
      source.emit({
        type: "snapshot",
        status: "running",
        steps: [
          {
            node_id: "every_day",
            seq: 1,
            status: "success",
            item_counts: { main: 1 },
            duration_ms: 90,
            error: null,
          },
          {
            node_id: "summarize",
            seq: 2,
            status: "running",
            item_counts: {},
            duration_ms: null,
            error: null,
          },
        ],
      });
      source.emit({
        type: "step_log",
        node_id: "summarize",
        entry: { level: "info", message: "Model replied" },
      });
      source.emit({ type: "step_text", node_id: "summarize", text: "Sales rose 4% " });
    });
    expect((await screen.findAllByText("Model replied")).length).toBeGreaterThan(0);
    expect(await screen.findByText("Sales rose 4%")).toBeInTheDocument();

    act(() => {
      source.emit({
        type: "step_finished",
        node_id: "summarize",
        seq: 2,
        status: "success",
        item_counts: { main: 1 },
        duration_ms: 1400,
        error: null,
      });
      source.emit({ type: "run_finished", status: "success", error: null });
    });
    expect(await screen.findByRole("button", { name: "Retry run" })).toBeInTheDocument();
    expect(source.closed).toBe(true);
    expect(screen.queryByText("Live updates on")).not.toBeInTheDocument();
    const timeline = screen.getByRole("list", { name: "Run timeline" });
    await waitFor(() => expect(within(timeline).getByText("1.4 s")).toBeInTheDocument());
    expect(screen.getAllByText("Model replied").length).toBeGreaterThan(0);
  });
});

describe("accessibility", () => {
  it("has no violations on the runs list", async () => {
    open("/runs");
    await screen.findByRole("table", { name: "Runs" });
    await noAxeViolations();
  });

  it("has no violations on a run detail", async () => {
    open("/runs/run_failed");
    await screen.findByRole("heading", { level: 1, name: "Support chatbot" });
    await screen.findByRole("group", { name: /Create ticket/ });
    await noAxeViolations();
  });
});

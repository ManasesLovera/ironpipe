import "@/components/app/test-env";
import "@/features/canvas/test-env";

import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import {
  act,
  cleanup,
  configure,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { toast } from "sonner";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Providers } from "@/components/app/Providers";
import type {
  ManualRunRequest,
  RunDetail,
  RunEvent,
  RunEventKind,
  StepData,
} from "@/lib/api/types";
import { connectionLost, sessionExpired } from "@/lib/status";
import { setTheme } from "@/lib/theme";
import { handlers } from "@/mocks/handlers";
import { data, resetMocks } from "@/mocks/state";
import { createAppRouter } from "@/router";

import { parseRunInput } from "./TestRunDialog";

vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 5000 });

/** React Flow and the resizable inspector both measure through ResizeObserver. */
class TestObserver {
  private callback: ResizeObserverCallback;
  constructor(callback: ResizeObserverCallback) {
    this.callback = callback;
  }
  observe(target: Element) {
    const size = [{ inlineSize: 1000, blockSize: 600 }];
    const entry = {
      target,
      contentRect: { width: 1000, height: 600, top: 0, left: 0, right: 1000, bottom: 600, x: 0, y: 0 },
      borderBoxSize: size,
      contentBoxSize: size,
      devicePixelContentBoxSize: size,
    } as unknown as ResizeObserverEntry;
    this.callback([entry], this as unknown as ResizeObserver);
  }
  unobserve() {}
  disconnect() {}
}
globalThis.ResizeObserver = TestObserver;

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => {
  resetMocks();
  connectionLost.set(false);
  sessionExpired.set(false);
  setTheme("system");
  FakeSource.instances = [];
});
afterEach(() => {
  cleanup();
  toast.dismiss();
  server.resetHandlers();
  vi.unstubAllGlobals();
});

class FakeSource extends EventTarget {
  static instances: FakeSource[] = [];
  onopen: (() => void) | null = null;
  onerror: (() => void) | null = null;
  closed = false;
  constructor(readonly url: string) {
    super();
    FakeSource.instances.push(this);
  }
  close() {
    this.closed = true;
  }
  emit(id: number, kind: RunEventKind, runId = "run_x") {
    const event: RunEvent = { id, run_id: runId, at: new Date().toISOString(), ...kind };
    this.dispatchEvent(new MessageEvent(kind.type, { data: JSON.stringify(event) }));
  }
}

function installSources() {
  vi.stubGlobal("EventSource", FakeSource as unknown as typeof EventSource);
}

function mountEditor(path = "/workflows/wf_chat") {
  const router = createAppRouter(createMemoryHistory({ initialEntries: [path] }));
  const rendered = render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { ...rendered, container: rendered.container as HTMLElement };
}

function openEditor(path = "/workflows/wf_chat") {
  const router = createAppRouter(createMemoryHistory({ initialEntries: [path] }));
  const rendered = render(
    <Providers>
      <RouterProvider router={router} />
    </Providers>,
  );
  const view = { ...rendered, container: rendered.container as HTMLElement };
  return { view, router, user: userEvent.setup() };
}

async function ready(container: HTMLElement) {
  const name = await within(container).findByLabelText("Workflow name");
  await within(container).findAllByRole("group");
  return name;
}

const escape = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const step = (name: string, scope: HTMLElement = document.body) =>
  within(scope).getByRole("group", { name: new RegExp(`^${escape(name)},`) });

const chatbot = () => structuredClone(data.workflows[0]!.draft);

function addWebhookTrigger() {
  const report = data.workflows[1]!;
  data.nodeTypes.push({
    type: "trigger.webhook", version: 1, name: "Webhook", description: "Start from a request.",
    group: "trigger", icon: "webhook", inputs: [],
    params: [{ key: "path", label: "Path", help: null, kind: { type: "text" }, required: true, default: null, expressions: false, once: false, show_when: null }],
    safe_to_repeat: true,
  });
  report.draft.nodes.push({
    id: "hook", type: "trigger.webhook", type_version: 1, name: "Orders hook",
    position: { x: 0, y: 200 }, params: { path: "orders" },
  });
}

function runDetail(overrides: Partial<RunDetail> = {}): RunDetail {
  const definition = chatbot();
  return {
    id: "run_x",
    workflow_id: "wf_chat",
    workflow_name: "Support chatbot",
    version_id: null,
    trigger_node: "chat",
    mode: "manual",
    status: "success",
    parent_run_id: null,
    error: null,
    created_at: "2026-12-25T12:00:00.000Z",
    started_at: "2026-12-25T12:00:00.000Z",
    ended_at: "2026-12-25T12:00:00.150Z",
    definition,
    steps: [
      {
        node_id: "chat", seq: 1, status: "success", item_counts: { main: 1 }, duration_ms: 20,
        error: null, attempts: 1, logs: [], started_at: "2026-12-25T12:00:00.000Z", ended_at: "2026-12-25T12:00:00.020Z",
      },
      {
        node_id: "urgent", seq: 2, status: "success", item_counts: { true: 1 }, duration_ms: 30,
        error: null, attempts: 1, logs: [], started_at: "2026-12-25T12:00:00.020Z", ended_at: "2026-12-25T12:00:00.050Z",
      },
      {
        node_id: "ticket", seq: 3, status: "success", item_counts: { main: 1 }, duration_ms: 90,
        error: null, attempts: 1, logs: [], started_at: "2026-12-25T12:00:00.050Z", ended_at: "2026-12-25T12:00:00.140Z",
      },
    ],
    ...overrides,
  };
}

describe("parseRunInput", () => {
  it.each(["", " \n\t", "[]"])("reads %j as one empty item", (text) => {
    expect(parseRunInput(text)).toEqual({ ok: true, items: [{ json: {} }] });
  });

  it("keeps given items and still rejects invalid input", () => {
    expect(parseRunInput('[{"json": {"a": 1}}, {"json": {}}]')).toEqual({
      ok: true,
      items: [{ json: { a: 1 } }, { json: {} }],
    });
    expect(parseRunInput("{oops").ok).toBe(false);
    expect(parseRunInput("[1]").ok).toBe(false);
  });
});

describe("editor page", () => {
  it("loads the workflow, autosaves changes, and still undoes after a save", async () => {
    const { view, user } = openEditor();
    const name = await ready(view.container);
    expect(name).toHaveValue("Support chatbot");
    expect(step("Is it urgent?", view.container)).toBeInTheDocument();

    await user.clear(name);
    await user.type(name, "Helpdesk");
    await within(view.container).findByText("Saved");
    expect(data.workflows[0]!.draft.name).toBe("Helpdesk");
    expect(data.workflows[0]!.revision).toBe(4);

    // Undo after the automatic save brings the old name back and saves it.
    act(() => step("Chat message", view.container).focus());
    await user.keyboard("{Control>}z{/Control}");
    await waitFor(() => expect(data.workflows[0]!.draft.name).toBe("Support chatbot"));
    await waitFor(() => expect(name).toHaveValue("Support chatbot"));
    expect(within(view.container).getByText("Saved")).toBeInTheDocument();
  });

  it("shows a lost connection while saving and saves again on retry", async () => {
    server.use(http.put("/api/workflows/:id", () => HttpResponse.error(), { once: true }));
    const { view, user } = openEditor();
    const name = await ready(view.container);
    await user.clear(name);
    await user.type(name, "Offline workflow");

    const banner = await within(view.container).findByRole("alert");
    expect(banner).toHaveTextContent("Not saved.");
    expect(banner).toHaveTextContent("The server can't be reached.");
    expect(data.workflows[0]!.draft.name).toBe("Support chatbot");
    expect(data.workflows[0]!.revision).toBe(3);

    await user.click(within(view.container).getByRole("button", { name: "Retry save" }));
    await within(view.container).findByText("Saved");
    expect(data.workflows[0]!.draft.name).toBe("Offline workflow");
    expect(data.workflows[0]!.revision).toBe(4);
    expect(within(view.container).queryByRole("alert")).not.toBeInTheDocument();
  });

  it("warns before leaving only while changes are unsaved", async () => {
    server.use(http.put("/api/workflows/:id", () => HttpResponse.error(), { once: true }));
    const { view, router, user } = openEditor();
    const name = await ready(view.container);

    const savedEvent = new Event("beforeunload", { cancelable: true });
    window.dispatchEvent(savedEvent);
    expect(savedEvent.defaultPrevented).toBe(false);

    await user.clear(name);
    await user.type(name, "Unsaved edit");
    await within(view.container).findByText("Not saved");
    const dirtyEvent = new Event("beforeunload", { cancelable: true });
    window.dispatchEvent(dirtyEvent);
    expect(dirtyEvent.defaultPrevented).toBe(true);

    // Leaving the page in-app asks first.
    await user.click(within(view.container).getByRole("link", { name: "Back to workflows" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Leave this page?" });
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/workflows/wf_chat");

    await user.click(within(view.container).getByRole("link", { name: "Back to workflows" }));
    const again = await screen.findByRole("alertdialog", { name: "Leave this page?" });
    await user.click(within(again).getByRole("button", { name: "Leave page" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
  });

  it("has no accessibility violations", async () => {
    const { view } = openEditor();
    await ready(view.container);
    const result = await axe.run(document.body, {
      rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
    });
    expect(result.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
  });
});

describe("two tabs", () => {
  it("never lets a second tab overwrite silently, and can load the latest", async () => {
    const tabA = mountEditor();
    const tabB = mountEditor();
    const user = userEvent.setup();
    const nameA = await ready(tabA.container);
    const nameB = await ready(tabB.container);

    await user.clear(nameA);
    await user.type(nameA, "Tab A name");
    await within(tabA.container).findByText("Saved");
    expect(data.workflows[0]!.draft.name).toBe("Tab A name");

    await user.clear(nameB);
    await user.type(nameB, "Tab B name");
    const dialog = await screen.findByRole("dialog", { name: "This workflow changed in another tab" });
    expect(data.workflows[0]!.draft.name).toBe("Tab A name");
    expect(data.workflows[0]!.revision).toBe(4);

    await user.click(within(dialog).getByRole("button", { name: "Load latest version" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "This workflow changed in another tab" })).not.toBeInTheDocument());
    expect(nameB).toHaveValue("Tab A name");
    expect(data.workflows[0]!.draft.name).toBe("Tab A name");
    expect(data.workflows[0]!.revision).toBe(4);
  });

  it("overwrites another tab's save only after Keep my changes", async () => {
    const tabA = mountEditor();
    const tabB = mountEditor();
    const user = userEvent.setup();
    const nameA = await ready(tabA.container);
    const nameB = await ready(tabB.container);

    await user.clear(nameA);
    await user.type(nameA, "Tab A name");
    await within(tabA.container).findByText("Saved");

    await user.clear(nameB);
    await user.type(nameB, "Tab B name");
    const dialog = await screen.findByRole("dialog", { name: "This workflow changed in another tab" });
    expect(data.workflows[0]!.draft.name).toBe("Tab A name");

    await user.click(within(dialog).getByRole("button", { name: "Keep my changes" }));
    await waitFor(() => expect(data.workflows[0]!.draft.name).toBe("Tab B name"));
    expect(data.workflows[0]!.revision).toBe(5);
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "This workflow changed in another tab" })).not.toBeInTheDocument());
    expect(within(tabB.container).getByText("Saved")).toBeInTheDocument();
  });
});

describe("test runs", () => {
  let requests: ManualRunRequest[];
  let detail: RunDetail;
  let cancelled: string[];

  beforeEach(() => {
    installSources();
    requests = [];
    cancelled = [];
    detail = runDetail();
    server.use(
      http.post("/api/workflows/:id/run", async ({ request }) => {
        requests.push((await request.json()) as ManualRunRequest);
        return HttpResponse.json({ run_id: "run_x" }, { status: 202 });
      }),
      http.get("/api/runs/run_x", () => HttpResponse.json(detail)),
      http.post("/api/runs/run_x/cancel", ({ request }) => {
        cancelled.push(new URL(request.url).pathname);
        return new HttpResponse(null, { status: 204 });
      }),
      http.get("/api/runs/run_x/steps/:node/data", () =>
        HttpResponse.json({ input: null, output: { main: [{ json: { reply: "We're on it" } }] } } as StepData),
      ),
    );
  });

  it("runs a workflow with the chosen trigger and input, and reconciles the live view with the run detail", async () => {
    const { view, user } = openEditor();
    await ready(view.container);

    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    await user.click(within(dialog).getByRole("combobox", { name: "Trigger" }));
    await user.click(await screen.findByRole("option", { name: "Chat message" }));
    fireEvent.change(within(dialog).getByLabelText("Input"), {
      target: { value: '[{"json": {"message": "down"}}]' },
    });
    await user.click(within(dialog).getByRole("button", { name: "Run workflow" }));

    await waitFor(() => expect(FakeSource.instances).toHaveLength(1));
    expect(requests).toEqual([{ trigger_node: "chat", input: [{ json: { message: "down" } }] }]);
    expect(screen.queryByRole("dialog", { name: "Test run" })).not.toBeInTheDocument();

    // The live stream reports different counts than the stored run; the canvas must end on the detail.
    const source = FakeSource.instances[0]!;
    act(() => source.emit(1, { type: "snapshot", status: "running", steps: [] }));
    act(() => source.emit(2, { type: "step_finished", node_id: "urgent", seq: 2, status: "success", item_counts: { true: 9 }, duration_ms: 5, error: null }));
    act(() => source.emit(3, { type: "run_finished", status: "success", error: null }));

    await waitFor(() =>
      expect(within(view.container).getByRole("group", { name: /^Create ticket, HTTP Request step, Success/ })).toBeInTheDocument(),
    );
    expect(within(view.container).getByRole("group", { name: /^Chat message, Chat message step, Success/ })).toBeInTheDocument();
    expect(within(view.container).getByRole("group", { name: /^Is it urgent\?, If step, Success/ })).toBeInTheDocument();
    expect(within(view.container).getByText("yes · 1 item")).toBeInTheDocument();
    expect(within(view.container).queryByText(/9 items/)).not.toBeInTheDocument();
  });

  it.each(["", "[]"])("sends one empty item when the input is %j", async (text) => {
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    if (text) fireEvent.change(within(dialog).getByLabelText("Input"), { target: { value: text } });
    await user.click(within(dialog).getByRole("button", { name: "Run workflow" }));
    await waitFor(() => expect(requests).toEqual([{ trigger_node: "chat", input: [{ json: {} }] }]));
  });

  it("retries reading the run detail if the connection drops as the run ends", async () => {
    server.use(http.get("/api/runs/run_x", () => HttpResponse.error(), { once: true }));
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    await user.click(within(dialog).getByRole("button", { name: "Run workflow" }));
    await waitFor(() => expect(FakeSource.instances).toHaveLength(1));
    const source = FakeSource.instances[0]!;
    act(() => source.emit(1, { type: "snapshot", status: "running", steps: [] }));
    act(() => source.emit(2, { type: "run_finished", status: "success", error: null }));

    await waitFor(
      () =>
        expect(
          within(view.container).getByRole("group", { name: /^Create ticket, HTTP Request step, Success/ }),
        ).toBeInTheDocument(),
      { timeout: 5000 },
    );
    expect(within(view.container).getByText("yes · 1 item")).toBeInTheDocument();
  });

  it("rejects input that is not valid JSON before running", async () => {
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    fireEvent.change(within(dialog).getByLabelText("Input"), { target: { value: "{oops" } });
    await user.click(within(dialog).getByRole("button", { name: "Run workflow" }));
    expect(await within(dialog).findByText(/Enter valid JSON/)).toBeInTheDocument();
    expect(requests).toEqual([]);
    expect(FakeSource.instances).toHaveLength(0);
  });

  it("runs only the selected step with its input", async () => {
    const { view, user } = openEditor();
    await ready(view.container);
    act(() => step("Is it urgent?", view.container).focus());
    await user.keyboard("{Enter}");
    const inspector = await within(view.container).findByRole("complementary", { name: "Is it urgent? settings" });
    await user.click(within(inspector).getByRole("button", { name: "Test step" }));

    const dialog = await screen.findByRole("dialog", { name: "Test step" });
    fireEvent.change(within(dialog).getByLabelText("Input"), {
      target: { value: '{"message": "down"}' },
    });
    await user.click(within(dialog).getByRole("button", { name: "Run Is it urgent?" }));

    await waitFor(() =>
      expect(requests).toEqual([
        {
          trigger_node: "chat",
          target_node: "urgent",
          input: [{ json: { message: "down" } }],
        },
      ]),
    );
  });

  it("cancels a running run", async () => {
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    await user.click(within(dialog).getByRole("button", { name: "Run workflow" }));
    await waitFor(() => expect(FakeSource.instances).toHaveLength(1));
    const source = FakeSource.instances[0]!;
    act(() => source.emit(1, { type: "snapshot", status: "running", steps: [] }));
    const cancel = await within(view.container).findByRole("button", { name: "Cancel run" });
    await user.click(cancel);
    await waitFor(() => expect(cancelled).toEqual(["/api/runs/run_x/cancel"]));
  });

  it("reconnects after losing the connection during a run and still matches the detail", async () => {
    const failedDetail = runDetail({
      status: "failed",
      error: {
        node_id: "ticket",
        error: { code: "http_503", message: "Create ticket returned 503. Try again or check the service.", retryable: true },
      },
      steps: [
        {
          node_id: "chat", seq: 1, status: "success", item_counts: { main: 1 }, duration_ms: 20,
          error: null, attempts: 1, logs: [], started_at: "2026-12-25T12:00:00.000Z", ended_at: "2026-12-25T12:00:00.020Z",
        },
        {
          node_id: "urgent", seq: 2, status: "success", item_counts: { true: 1 }, duration_ms: 30,
          error: null, attempts: 1, logs: [], started_at: "2026-12-25T12:00:00.020Z", ended_at: "2026-12-25T12:00:00.050Z",
        },
        {
          node_id: "ticket", seq: 3, status: "failed", item_counts: {}, duration_ms: 90,
          error: { code: "http_503", message: "Create ticket returned 503. Try again or check the service.", retryable: true },
          attempts: 1, logs: [], started_at: "2026-12-25T12:00:00.050Z", ended_at: "2026-12-25T12:00:00.140Z",
        },
      ],
    });
    detail = failedDetail;
    server.use(http.get("/api/runs/run_x", () => HttpResponse.error(), { once: true }));

    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    await user.click(within(dialog).getByRole("button", { name: "Run workflow" }));
    await waitFor(() => expect(FakeSource.instances).toHaveLength(1));
    const first = FakeSource.instances[0]!;
    act(() => first.emit(1, { type: "snapshot", status: "running", steps: [] }));

    act(() => first.onerror?.());
    expect(await within(view.container).findByText("Connection lost. Reconnecting to run…")).toBeInTheDocument();

    await waitFor(() => expect(FakeSource.instances).toHaveLength(2), { timeout: 5000 });
    const second = FakeSource.instances[1]!;
    act(() => second.emit(1, { type: "snapshot", status: "running", steps: [] }));
    act(() => second.emit(2, { type: "snapshot", status: "failed", steps: failedDetail.steps }));
    act(() =>
      second.emit(3, {
        type: "run_finished",
        status: "failed",
        error: failedDetail.error,
      }),
    );

    await waitFor(() =>
      expect(within(view.container).getByRole("group", { name: /^Create ticket, HTTP Request step, Failed/ })).toBeInTheDocument(),
    );
    await waitFor(() =>
      expect(within(view.container).getByText(/Create ticket returned 503/)).toBeInTheDocument(),
    );
    expect(within(view.container).getByRole("group", { name: /^Chat message, Chat message step, Success/ })).toBeInTheDocument();
  });

  it("runs a chat workflow from the test chat panel and shows the reply", async () => {
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test chat" }));
    const panel = await screen.findByRole("dialog", { name: "Test chat" });
    const publicLink = within(panel).getByRole("link", { name: "Open public chat page" });
    expect(publicLink).toHaveAttribute("href", "/chat/support");

    await user.type(within(panel).getByLabelText("Message"), "My site is down");
    await user.click(within(panel).getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(FakeSource.instances).toHaveLength(1));
    expect(requests).toHaveLength(1);
    expect(requests[0]!.trigger_node).toBe("chat");
    const firstJson = requests[0]!.input?.[0]?.json as Record<string, unknown>;
    expect(firstJson.message).toBe("My site is down");
    expect(typeof firstJson.session).toBe("string");
    expect(firstJson.session).not.toBe("");
    expect(Object.keys(firstJson).sort()).toEqual(["message", "session"]);
    expect(await within(panel).findByText("My site is down")).toBeInTheDocument();

    const source = FakeSource.instances[0]!;
    act(() => source.emit(1, { type: "snapshot", status: "running", steps: [] }));
    act(() => source.emit(2, { type: "run_finished", status: "success", error: null }));
    expect(await within(panel).findByText("We're on it")).toBeInTheDocument();

    // A new conversation starts a new session.
    await user.click(within(panel).getByRole("button", { name: "New conversation" }));
    await user.type(within(panel).getByLabelText("Message"), "Again");
    await user.click(within(panel).getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(requests).toHaveLength(2));
    const secondJson = requests[1]!.input?.[0]?.json as Record<string, unknown>;
    expect(secondJson.message).toBe("Again");
    expect(typeof secondJson.session).toBe("string");
    expect(secondJson.session).not.toBe(firstJson.session);
    const second = FakeSource.instances[1]!;
    act(() => second.emit(1, { type: "snapshot", status: "running", steps: [] }));
    act(() => second.emit(2, { type: "run_finished", status: "success", error: null }));
    expect(await within(panel).findByText("We're on it")).toBeInTheDocument();
    expect(await within(panel).findByText("Again")).toBeInTheDocument();
  });

  it("releases the test chat and canvas when a finished run is already deleted", async () => {
    server.use(
      http.get("/api/runs/run_x", () =>
        HttpResponse.json(
          { error: { code: "not_found", message: "That item no longer exists.", run_id: null, issues: [] } },
          { status: 404 },
        ),
      ),
    );
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test chat" }));
    const panel = await screen.findByRole("dialog", { name: "Test chat" });
    await user.type(within(panel).getByLabelText("Message"), "Hello");
    await user.click(within(panel).getByRole("button", { name: "Send message" }));
    await waitFor(() => expect(FakeSource.instances).toHaveLength(1));
    const source = FakeSource.instances[0]!;
    act(() => source.emit(1, { type: "snapshot", status: "running", steps: [] }));
    act(() => source.onerror?.());

    expect(
      await within(view.container).findByText(/its result is not available/, undefined, { timeout: 5000 }),
    ).toBeInTheDocument();
    expect(within(view.container).queryByRole("button", { name: "Cancel run" })).not.toBeInTheDocument();
    expect(await within(panel).findByText(/its reply is not available/)).toBeInTheDocument();
    expect(within(panel).queryByText("Waiting for reply…")).not.toBeInTheDocument();
    await user.type(within(panel).getByLabelText("Message"), "Second try");
    expect(within(panel).getByRole("button", { name: "Send message" })).toBeEnabled();
  });

  it("listens for a test event with its address and a countdown", async () => {
    addWebhookTrigger();
    const { view, user } = openEditor("/workflows/wf_report");
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    await user.click(within(dialog).getByRole("combobox", { name: "Trigger" }));
    await user.click(await screen.findByRole("option", { name: "Orders hook" }));
    await user.click(within(dialog).getByRole("button", { name: "Listen for test event" }));
    const address = await within(dialog).findByLabelText("Test event address");
    expect(address).toHaveValue("http://localhost:7878/hook-test/orders");
    expect(within(dialog).getByText(/Ends in [12]:\d\d/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Stop listening" }));
    expect(within(dialog).getByRole("button", { name: "Listen for test event" })).toBeInTheDocument();
  });

  it("saves before listening and shows the save error instead of listening", async () => {
    addWebhookTrigger();
    let listens = 0;
    server.use(
      http.put("/api/workflows/:id", () => HttpResponse.error()),
      http.post("/api/workflows/:id/listen", () => {
        listens++;
        return HttpResponse.json({
          url: "http://localhost:7878/hook-test/orders",
          expires_at: new Date(Date.now() + 120_000).toISOString(),
        });
      }),
    );
    const { view, user } = openEditor("/workflows/wf_report");
    const name = await ready(view.container);
    await user.clear(name);
    await user.type(name, "Unsaved name");
    await within(view.container).findByText("Not saved");

    await user.click(within(view.container).getByRole("button", { name: "Test run" }));
    const dialog = await screen.findByRole("dialog", { name: "Test run" });
    await user.click(within(dialog).getByRole("combobox", { name: "Trigger" }));
    await user.click(await screen.findByRole("option", { name: "Orders hook" }));
    await user.click(within(dialog).getByRole("button", { name: "Listen for test event" }));
    expect(await within(dialog).findByText(/Couldn't save your changes\./)).toBeInTheDocument();
    expect(listens).toBe(0);
    expect(within(dialog).queryByLabelText("Test event address")).not.toBeInTheDocument();
  });
});

describe("editor chrome", () => {
  it("edits workflow settings with validation", async () => {
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Workflow settings" }));
    const sheet = await screen.findByRole("dialog", { name: "Workflow settings" });
    const timezone = within(sheet).getByLabelText("Time zone");
    await user.clear(timezone);
    await user.type(timezone, "Mars/Base");
    await user.tab();
    expect(await within(sheet).findByText(/"Mars\/Base" is not a time zone/)).toBeInTheDocument();
    expect(data.workflows[0]!.draft.settings.timezone).toBe("America/Santo_Domingo");

    await user.clear(timezone);
    await user.type(timezone, "Europe/Madrid");
    await user.tab();
    await waitFor(() => expect(data.workflows[0]!.draft.settings.timezone).toBe("Europe/Madrid"));

    const timeout = within(sheet).getByLabelText("Timeout in seconds");
    await user.clear(timeout);
    await user.type(timeout, "120");
    await user.tab();
    await waitFor(() => expect(data.workflows[0]!.draft.settings.timeout_ms).toBe(120_000));
  });

  it("lists problems and focuses the step they belong to", async () => {
    const workflow = data.workflows[0]!;
    workflow.draft.nodes[2]!.params = { method: "POST" };
    const { view, user } = openEditor();
    await ready(view.container);
    const trigger = within(view.container).getByRole("button", { name: /^Problems:/ });
    expect(trigger).toHaveAccessibleName("Problems: 1 problem");
    await user.click(trigger);
    const popover = await screen.findByRole("dialog");
    await user.click(within(popover).getByRole("button", { name: /Enter a value for URL/ }));
    await waitFor(() => expect(document.activeElement).toHaveAttribute("data-id", "ticket"));
  });

  it("publishes a version and deactivates only after confirmation", async () => {
    const { view, user } = openEditor();
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Publish" }));
    const dialog = await screen.findByRole("dialog", { name: "Publish Support chatbot" });
    await user.type(within(dialog).getByLabelText("Version name"), "Second release");
    await user.click(within(dialog).getByRole("button", { name: "Publish workflow" }));
    await waitFor(() => expect(data.workflows[0]!.published_version_id).toBe("wf_chat_v2"));
    expect(await within(view.container).findByRole("switch", { name: "Active" })).toBeChecked();
    expect(screen.queryByRole("dialog", { name: "Publish Support chatbot" })).not.toBeInTheDocument();

    await user.click(within(view.container).getByRole("switch", { name: "Active" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Deactivate Support chatbot?" });
    await user.click(within(confirm).getByRole("button", { name: "Deactivate workflow" }));
    await waitFor(() => expect(data.workflows[0]!.published_version_id).toBeNull());
    expect(within(view.container).getByRole("switch", { name: "Active" })).not.toBeChecked();
  });

  it("adopts a restored version so later edits save against its revision", async () => {
    const version = data.versions[0]!;
    const restored = structuredClone(version.definition);
    restored.name = "Restored workflow";
    restored.nodes[1]!.name = "Urgent check";
    version.definition = restored;
    const { view, user } = openEditor();
    const name = await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Version history" }));
    const sheet = await screen.findByRole("dialog", { name: "Version history" });
    await user.click(await within(sheet).findByRole("button", { name: "Restore to draft" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Restore First release?" });
    await user.click(within(confirm).getByRole("button", { name: "Restore version" }));
    await waitFor(() => expect(name).toHaveValue("Restored workflow"));
    expect(data.workflows[0]!.revision).toBe(4);
    await user.keyboard("{Escape}");

    await user.clear(name);
    await user.type(name, "After restore");
    await waitFor(() => expect(data.workflows[0]!.draft.name).toBe("After restore"));
    expect(screen.queryByRole("dialog", { name: "This workflow changed in another tab" })).not.toBeInTheDocument();
    expect(data.workflows[0]!.revision).toBe(5);
  });

  it("offers links to public form and chat pages", async () => {
    const report = data.workflows[1]!;
    report.draft.nodes.push({
      id: "signup", type: "trigger.form", type_version: 1, name: "Signup form",
      position: { x: 0, y: 200 }, params: { path: "signup" },
    });
    const { view, user } = openEditor("/workflows/wf_report");
    await ready(view.container);
    await user.click(within(view.container).getByRole("button", { name: "Public pages" }));
    expect(await screen.findByRole("menuitem", { name: /Form page · Signup form/ })).toHaveAttribute("href", "/form/signup");
  });

  it("shows the workflow read-only with test runs and history on small screens", async () => {
    vi.spyOn(window, "matchMedia").mockImplementation(
      (query: string) =>
        Object.assign(new EventTarget(), {
          matches: query.includes("max-width: 899px"),
          media: query,
          onchange: null,
          addListener() {},
          removeListener() {},
          dispatchEvent: () => false,
        }) as unknown as MediaQueryList,
    );
    const { view, user } = openEditor();
    await within(view.container).findByRole("heading", { name: "Support chatbot workflow editor" });
    expect(within(view.container).queryByLabelText("Workflow name")).not.toBeInTheDocument();
    expect(within(view.container).queryByRole("button", { name: "Add step" })).not.toBeInTheDocument();
    expect(within(view.container).queryByRole("button", { name: "Publish" })).not.toBeInTheDocument();
    expect(within(view.container).getByRole("button", { name: "Test run" })).toBeInTheDocument();
    await user.click(within(view.container).getByRole("button", { name: "Workflow settings" }));
    const settings = await screen.findByRole("dialog", { name: "Workflow settings" });
    expect(within(settings).getByLabelText("Time zone")).toBeDisabled();
    await user.keyboard("{Escape}");

    await user.click(within(view.container).getByRole("button", { name: "Run history" }));
    const sheet = await screen.findByRole("dialog", { name: "Run history" });
    const run = await within(sheet).findByRole("button", { name: /Failed/ });
    await user.click(run);
    expect(await within(view.container).findByText(/Viewing run from/)).toBeInTheDocument();
  });
});

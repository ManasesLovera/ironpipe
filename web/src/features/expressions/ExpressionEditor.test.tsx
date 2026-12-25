import "@/components/app/test-env";

import { startCompletion } from "@codemirror/autocomplete";
import { EditorView } from "@codemirror/view";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw";
import { setupServer } from "msw/node";
import { useState } from "react";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { ExpressionEditor } from "@/features/expressions";
import { ExpressionSourcesContext } from "@/features/expressions/sources";
import { PATH_MIME } from "@/features/data-viewer";
import { Inspector } from "@/features/inspector";
import type { NodeDescriptor, WorkflowNode } from "@/lib/api";
import { handlers } from "@/mocks/handlers";

const server = setupServer(...handlers);

// jsdom has no layout. CodeMirror only needs measurement calls to return empty boxes.
function emptyRect(): DOMRect {
  return { x: 0, y: 0, width: 0, height: 0, top: 0, right: 0, bottom: 0, left: 0, toJSON: () => ({}) } as DOMRect;
}
function emptyRects(): DOMRectList {
  const list = [] as unknown as DOMRectList;
  Object.defineProperty(list, "item", { value: () => null });
  return list;
}

const originalRange = {
  getClientRects: Range.prototype.getClientRects,
  getBoundingClientRect: Range.prototype.getBoundingClientRect,
};

beforeAll(async () => {
  server.listen({ onUnhandledFrame: "error" });
  Range.prototype.getClientRects = () => emptyRects();
  Range.prototype.getBoundingClientRect = () => emptyRect();
  // Warm the lazy chunk once so each test only exercises its own timing.
  await import("./CodeEditor");
});

afterEach(() => {
  cleanup();
  server.resetHandlers();
  vi.restoreAllMocks();
});

afterAll(() => {
  server.close();
  Range.prototype.getClientRects = originalRange.getClientRects;
  Range.prototype.getBoundingClientRect = originalRange.getBoundingClientRect;
});

interface PreviewRequest {
  expression: string;
  run_id?: string;
  node_id?: string;
  item_index?: number;
}

let previewRequests: PreviewRequest[] = [];

beforeEach(() => {
  previewRequests = [];
});

function collectPreview(respond: (request: PreviewRequest) => Response | Promise<Response>) {
  server.use(
    http.post("/api/expressions/preview", async ({ request }) => {
      const body = (await request.json()) as PreviewRequest;
      previewRequests.push(body);
      return respond(body);
    }),
  );
}

const okValue = (value: unknown) => HttpResponse.json({ ok: true, value });
const previewError = (message: string) => HttpResponse.json({ ok: false, message });

interface HarnessOptions {
  initial?: string;
  nodeId?: string;
  language?: "expression" | "javascript";
  multiline?: boolean;
  workflowId?: string | null;
  describedBy?: string;
  invalid?: boolean;
  onBlur?: () => void;
}

function Harness({
  initial = "",
  nodeId = "urgent",
  language = "expression",
  multiline = false,
  workflowId = "wf_chat",
  describedBy,
  invalid,
  onBlur,
  onChange,
}: HarnessOptions & { onChange: (value: string) => void }) {
  const [value, setValue] = useState(initial);
  const content = (
    <>
      <label htmlFor="expr">Condition</label>
      <p id="expr-hint">Use data from earlier steps.</p>
      <p id="expr-error">Enter a valid expression.</p>
      <ExpressionEditor
        id="expr"
        aria-label={undefined}
        aria-describedby={describedBy ?? "expr-hint"}
        aria-invalid={invalid ? true : undefined}
        value={value}
        onChange={(next) => {
          setValue(next);
          onChange(next);
        }}
        onBlur={onBlur ?? (() => {})}
        language={language}
        multiline={multiline}
        nodeId={nodeId}
      />
    </>
  );
  return workflowId === null ? content : (
    <ExpressionSourcesContext.Provider value={{ workflowId }}>{content}</ExpressionSourcesContext.Provider>
  );
}

function renderEditor(options: HarnessOptions = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  let latest = options.initial ?? "";
  const onChange = vi.fn((value: string) => {
    latest = value;
  });
  const inner = (
    <QueryClientProvider client={client}>
      <Harness {...options} onChange={onChange} />
    </QueryClientProvider>
  );
  render(inner);
  return { client, onChange, latest: () => latest };
}

const WAIT = { timeout: 5000 };

async function getView(): Promise<EditorView> {
  await waitFor(() => expect(document.querySelector(".cm-editor")).not.toBeNull(), WAIT);
  const content = document.querySelector<HTMLElement>(".cm-content");
  if (!content) throw new Error("CodeMirror content is missing");
  const view = EditorView.findFromDOM(content);
  if (!view) throw new Error("CodeMirror view is missing");
  return view;
}

async function replaceText(view: EditorView, text: string) {
  await act(async () => {
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: text },
      selection: { anchor: text.length },
      userEvent: "input.type",
    });
  });
}

async function typeText(view: EditorView, text: string) {
  await act(async () => {
    const from = view.state.selection.main.head;
    view.dispatch({
      changes: { from, to: from, insert: text },
      selection: { anchor: from + text.length },
      userEvent: "input.type",
    });
  });
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

describe("expression editor", () => {
  it("renders CodeMirror with the label, hint, and accessible attributes", async () => {
    renderEditor({ initial: "Hi {{ $json.message }}", describedBy: "expr-hint expr-error", invalid: true });
    const view = await getView();
    const textbox = await screen.findByRole("textbox", { name: "Condition" });
    expect(textbox).toHaveClass("cm-content");
    expect(textbox).toHaveAttribute("aria-describedby", "expr-hint expr-error");
    expect(textbox).toHaveAttribute("aria-invalid", "true");
    expect(textbox.id).toBe("expr");
    expect(view.state.doc.toString()).toBe("Hi {{ $json.message }}");
    expect(screen.getByText("Press Esc or Tab to leave the editor.")).toBeInTheDocument();
  });

  it("leaves the editor with Escape", async () => {
    const onBlur = vi.fn();
    renderEditor({ initial: "{{ $json.message }}", onBlur });
    const view = await getView();
    await act(async () => {
      view.focus();
    });
    const textbox = screen.getByRole("textbox", { name: "Condition" });
    expect(textbox).toHaveFocus();
    await userEvent.setup().keyboard("{Escape}");
    expect(textbox).not.toHaveFocus();
    expect(onBlur).toHaveBeenCalled();
  });

  it("shows the debounced preview result with the run data", async () => {
    collectPreview(() => okValue("The site is down"));
    const { latest } = renderEditor({ initial: "{{ $json.message }}" });
    expect(await screen.findByText('"The site is down"', {}, WAIT)).toBeInTheDocument();
    expect(previewRequests).toHaveLength(1);
    expect(previewRequests[0]).toMatchObject({
      expression: "{{ $json.message }}",
      run_id: "run_failed",
      node_id: "urgent",
      item_index: 0,
    });
    expect(latest()).toBe("{{ $json.message }}");
  });

  it("debounces fast typing into few preview requests", async () => {
    collectPreview(() => okValue("done"));
    renderEditor({ initial: "" });
    const view = await getView();
    for (const chunk of ["Hello ", "{{ ", "$json.", "message", " }}", " now"]) {
      await typeText(view, chunk);
      await sleep(40);
    }
    expect(previewRequests).toHaveLength(0);
    expect(await screen.findByText('"done"', {}, WAIT)).toBeInTheDocument();
    expect(previewRequests).toHaveLength(1);
    expect(previewRequests[0]?.expression).toBe("Hello {{ $json.message }} now");
    expect(previewRequests[0]?.run_id).toBe("run_failed");
  });

  it("ignores an older reply that arrives after a newer one", async () => {
    collectPreview(({ expression }) => {
      if (expression.includes("first")) {
        return new Promise<Response>((resolve) => {
          setTimeout(() => resolve(okValue("old")), 450);
        });
      }
      return okValue("new");
    });
    renderEditor({ initial: "{{ $json.first }}" });
    await waitFor(() => expect(previewRequests).toHaveLength(1), WAIT);
    const view = await getView();
    await replaceText(view, "{{ $json.second }}");
    expect(await screen.findByText('"new"', {}, WAIT)).toBeInTheDocument();
    await sleep(600);
    expect(screen.getByText('"new"')).toBeInTheDocument();
    expect(screen.queryByText('"old"')).not.toBeInTheDocument();
    expect(previewRequests).toHaveLength(2);
  });

  it("reports an unclosed expression without sending a preview request", async () => {
    collectPreview(() => okValue("should not be called"));
    renderEditor({ initial: "{{ $json.message" });
    expect(await screen.findByText("Unclosed template expression: missing closing '}}'")).toBeInTheDocument();
    await sleep(500);
    expect(previewRequests).toHaveLength(0);
  });

  it("shows a preview error from the server in place", async () => {
    collectPreview(() => previewError("$json.missing is not defined"));
    renderEditor({ initial: "{{ $json.missing }}" });
    expect(await screen.findByText("$json.missing is not defined", {}, WAIT)).toBeInTheDocument();
  });

  it("previews a chosen item", async () => {
    server.use(
      http.get("/api/runs/:id/steps/:node/data", () =>
        HttpResponse.json({
          input: { main: [{ json: { message: "one" } }, { json: { message: "two" } }] },
          output: { main: [{ json: { message: "one" } }] },
        }),
      ),
    );
    collectPreview((body) => okValue(`item ${(body.item_index ?? 0) + 1}`));
    renderEditor({ initial: "{{ $json.message }}" });
    expect(await screen.findByText('"item 1"', {}, WAIT)).toBeInTheDocument();
    const picker = await screen.findByRole("spinbutton", { name: "Preview item" });
    expect(picker).toHaveValue(1);
    fireEvent.change(picker, { target: { value: "2" } });
    expect(await screen.findByText('"item 2"', {}, WAIT)).toBeInTheDocument();
    expect(previewRequests.at(-1)?.item_index).toBe(1);
  });

  it("previews without run data when there is no workflow", async () => {
    collectPreview(() => okValue("now"));
    renderEditor({ workflowId: null, initial: "{{ $now }}" });
    expect(await screen.findByText('"now"', {}, WAIT)).toBeInTheDocument();
    expect(previewRequests).toHaveLength(1);
    expect(previewRequests[0]).toEqual({ expression: "{{ $now }}", item_index: 0 });
  });

  it("opens suggestions when {{ is typed", async () => {
    collectPreview(() => okValue("x"));
    renderEditor({ initial: "" });
    const view = await getView();
    await typeText(view, "{{");
    await waitFor(() => expect(document.querySelector(".cm-tooltip-autocomplete")).not.toBeNull(), WAIT);
    const tooltip = document.querySelector(".cm-tooltip-autocomplete")!;
    expect(within(tooltip as HTMLElement).getByText("$json")).toBeInTheDocument();
    expect(within(tooltip as HTMLElement).getByText("$steps")).toBeInTheDocument();
  });

  it("suggests only steps before the current one and their real fields", async () => {
    collectPreview(() => okValue("ok"));
    renderEditor({ nodeId: "urgent", initial: "{{ $json.message }}" });
    await screen.findByText('"ok"', {}, WAIT);
    const view = await getView();
    await replaceText(view, "{{ $steps.");
    await act(async () => {
      view.focus();
      startCompletion(view);
    });
    await waitFor(() => expect(document.querySelector(".cm-tooltip-autocomplete")).not.toBeNull(), WAIT);
    await waitFor(() => {
      const text = document.querySelector(".cm-tooltip-autocomplete")?.textContent ?? "";
      expect(text).toContain("$steps.chat.json");
      expect(text).toContain("$steps.chat.json.ticket");
      expect(text).not.toContain("$steps.ticket");
    }, WAIT);
  });

  it("listens to run data changes before offering fields", async () => {
    server.use(
      http.get("/api/runs/:id/steps/:node/data", () =>
        HttpResponse.json({
          input: { main: [{ json: { "customer name": "Acme", 'it\'s "quoted"': 1 } }] },
          output: { main: [] },
        }),
      ),
    );
    renderEditor({ initial: "" });
    await getView();
    await userEvent.setup().click(screen.getByRole("button", { name: "Insert data" }));
    const menu = await screen.findByRole("menu", {}, WAIT);
    const field = await within(menu).findByText('$json["customer name"]', {}, WAIT);
    await userEvent.setup().click(field);
    const view = await getView();
    await waitFor(() => expect(view.state.doc.toString()).toBe('{{ $json["customer name"] }}'));
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
  });

  it("offers the keyboard path through the Insert data menu", async () => {
    renderEditor({ initial: "" });
    await getView();
    const trigger = screen.getByRole("button", { name: "Insert data" });
    trigger.focus();
    const user = userEvent.setup();
    await user.keyboard("{Enter}");
    await screen.findByRole("menu", {}, WAIT);
    await user.keyboard("{Enter}");
    const view = await getView();
    await waitFor(() => expect(view.state.doc.toString()).toBe("{{ $json }}"));
  });

  it("replaces a partial path inside an expression from the Insert data menu", async () => {
    server.use(
      http.get("/api/runs/:id/steps/:node/data", () =>
        HttpResponse.json({
          input: { main: [{ json: { "customer name": "Acme" } }] },
          output: { main: [] },
        }),
      ),
    );
    renderEditor({ initial: "{{ $json.cu }}" });
    await getView();
    const view = await getView();
    await act(async () => {
      view.dispatch({ selection: { anchor: 11 } });
      view.focus();
    });
    await userEvent.setup().click(screen.getByRole("button", { name: "Insert data" }));
    const menu = await screen.findByRole("menu", {}, WAIT);
    await userEvent.setup().click(await within(menu).findByText('$json["customer name"]', {}, WAIT));
    await waitFor(() => expect(view.state.doc.toString()).toBe('{{ $json["customer name"] }}'));
  });

  it("inserts a field dragged from the data viewer", async () => {
    renderEditor({ initial: "" });
    const view = await getView();
    const transfer = {
      types: [PATH_MIME],
      getData: (type: string) => (type === PATH_MIME ? JSON.stringify(["items", 0, "customer name"]) : ""),
      dropEffect: "none",
    };
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: transfer });
    Object.defineProperty(drop, "clientX", { value: 0 });
    Object.defineProperty(drop, "clientY", { value: 0 });
    await act(async () => {
      view.contentDOM.dispatchEvent(drop);
    });
    await waitFor(() => expect(view.state.doc.toString()).toBe('{{ $json.items[0]["customer name"] }}'));
    expect(screen.getByRole("status")).toBeInTheDocument();
  });

  it("inserts a dragged path dropped on the gutter wrapper and clears the drop state", async () => {
    renderEditor({ initial: "" });
    const view = await getView();
    const wrapper = view.dom.closest(".ip-code");
    if (!wrapper) throw new Error("The editor wrapper is missing");
    const transfer = {
      types: [PATH_MIME],
      getData: (type: string) => (type === PATH_MIME ? JSON.stringify(["customer name"]) : ""),
      dropEffect: "none",
    };
    const over = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(over, "dataTransfer", { value: transfer });
    await act(async () => {
      wrapper.dispatchEvent(over);
    });
    expect(wrapper).toHaveClass("ip-code-drop");
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: transfer });
    Object.defineProperty(drop, "clientX", { value: 0 });
    Object.defineProperty(drop, "clientY", { value: 0 });
    await act(async () => {
      wrapper.dispatchEvent(drop);
    });
    await waitFor(() => expect(view.state.doc.toString()).toBe('{{ $json["customer name"] }}'));
    expect(wrapper).not.toHaveClass("ip-code-drop");
  });

  it("wires through the task 18 inspector interface", async () => {
    const descriptor: NodeDescriptor = {
      type: "action.http",
      version: 1,
      name: "HTTP Request",
      description: "Call a service.",
      group: "action",
      icon: "globe",
      inputs: ["main"],
      safe_to_repeat: false,
      params: [
        {
          key: "url",
          label: "URL",
          help: "Where to send the request.",
          kind: { type: "text" },
          required: true,
          default: null,
          expressions: true,
          once: false,
          show_when: null,
        },
      ],
    };
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    let latest: WorkflowNode = {
      id: "urgent",
      type: "action.http",
      type_version: 1,
      name: "Send",
      position: { x: 0, y: 0 },
      params: { url: "https://example.com" },
    };
    function Wrapper() {
      const [node, setNode] = useState(latest);
      return (
        <QueryClientProvider client={client}>
          <ExpressionSourcesContext.Provider value={{ workflowId: "wf_chat" }}>
            <Inspector
              node={node}
              descriptor={descriptor}
              onChange={(next) => {
                latest = next;
                setNode(next);
              }}
              onClose={() => {}}
              components={{ ExpressionEditor }}
            />
          </ExpressionSourcesContext.Provider>
        </QueryClientProvider>
      );
    }
    render(<Wrapper />);
    const view = await getView();
    const textbox = await screen.findByRole("textbox", { name: "URL" });
    expect(textbox).toHaveAccessibleDescription("Where to send the request.");
    expect(view.state.doc.toString()).toBe("https://example.com");
    await replaceText(view, "https://{{ $json.message }}.example.com");
    await waitFor(() => expect(latest.params.url).toBe("https://{{ $json.message }}.example.com"));
  });


});

describe("script editor", () => {
  it("shows line numbers and errors by line for invalid JavaScript", async () => {
    renderEditor({ language: "javascript", multiline: true, initial: "const a = 1;\nconst b = {;\nreturn a;" });
    await getView();
    expect(document.querySelector(".cm-lineNumbers")).not.toBeNull();
    const problems = await screen.findByRole("list", { name: "Script problems" }, WAIT);
    expect(within(problems).getByText(/^Line 2: /)).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Condition" })).toHaveAttribute("aria-multiline", "true");
  });

  it("completes $ names and fields inside a script", async () => {
    const { client } = renderEditor({ language: "javascript", multiline: true, initial: "" });
    await getView();
    await waitFor(() => expect(client.getQueryData(["stepData", "run_failed", "urgent"])).toBeTruthy(), WAIT);
    const view = await getView();
    await replaceText(view, "const x = $json.m");
    await act(async () => {
      view.focus();
      startCompletion(view);
    });
    await waitFor(() => {
      const text = document.querySelector(".cm-tooltip-autocomplete")?.textContent ?? "";
      expect(text).toContain("$json.message");
    }, WAIT);
  });

  it("tests the script with the test action", async () => {
    collectPreview(() => okValue({ answer: 42 }));
    const { client } = renderEditor({
      language: "javascript",
      multiline: true,
      initial: "const x = 1;\nreturn { answer: x + 41 };",
    });
    await getView();
    await waitFor(() => expect(client.getQueryData(["expression-run", "wf_chat", "urgent", "latest"])).toBeTruthy(), WAIT);
    await userEvent.setup().click(screen.getByRole("button", { name: "Test script" }));
    expect(await screen.findByText(/"answer": 42/, {}, WAIT)).toBeInTheDocument();
    expect(previewRequests).toHaveLength(1);
    expect(previewRequests[0]).toEqual({
      expression: "{{ (function(){\nconst x = 1;\nreturn { answer: x + 41 };\n})() }}",
      item_index: 0,
      run_id: "run_failed",
      node_id: "urgent",
    });
  });

  it("shows a script test error below the field with the editor's line number", async () => {
    // The engine reports the position inside the IIFE wrapper, one line below the script.
    collectPreview(() => previewError("ReferenceError: nope is not defined (line 2, column 7)"));
    const { client } = renderEditor({ language: "javascript", multiline: true, initial: "const x = nope;\nreturn x;" });
    await getView();
    await waitFor(() => expect(client.getQueryData(["expression-run", "wf_chat", "urgent", "latest"])).toBeTruthy(), WAIT);
    await userEvent.setup().click(screen.getByRole("button", { name: "Test script" }));
    expect(
      await screen.findByText("ReferenceError: nope is not defined (line 1, column 7)", {}, WAIT),
    ).toBeInTheDocument();
  });

  it("reports a script test error on a later line at the same line as the editor", async () => {
    collectPreview(() => previewError("TypeError: missing is not a function (line 4, column 3)"));
    const { client } = renderEditor({
      language: "javascript",
      multiline: true,
      initial: "const a = 1;\nconst b = 2;\nconst c = 3;\nreturn missing();",
    });
    await getView();
    await waitFor(() => expect(client.getQueryData(["expression-run", "wf_chat", "urgent", "latest"])).toBeTruthy(), WAIT);
    await userEvent.setup().click(screen.getByRole("button", { name: "Test script" }));
    expect(
      await screen.findByText("TypeError: missing is not a function (line 3, column 3)", {}, WAIT),
    ).toBeInTheDocument();
  });

  it("inserts a bare path from the Insert data menu without template braces", async () => {
    renderEditor({ language: "javascript", multiline: true, initial: "" });
    const view = await getView();
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Insert data" }));
    const menu = await screen.findByRole("menu", {}, WAIT);
    await user.click(within(menu).getByText("$json"));
    await waitFor(() => expect(view.state.doc.toString()).toBe("$json"));
  });

  it("replaces a partial path in a script from the Insert data menu", async () => {
    server.use(
      http.get("/api/runs/:id/steps/:node/data", () =>
        HttpResponse.json({
          input: { main: [{ json: { "customer name": "Acme" } }] },
          output: { main: [] },
        }),
      ),
    );
    renderEditor({ language: "javascript", multiline: true, initial: "" });
    const view = await getView();
    await replaceText(view, "const x = $json.cu");
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Insert data" }));
    const menu = await screen.findByRole("menu", {}, WAIT);
    await user.click(await within(menu).findByText('$json["customer name"]', {}, WAIT));
    await waitFor(() => expect(view.state.doc.toString()).toBe('const x = $json["customer name"]'));
  });

  it("inserts a bare field path dragged into a script", async () => {
    renderEditor({ language: "javascript", multiline: true, initial: "" });
    const view = await getView();
    const transfer = {
      types: [PATH_MIME],
      getData: (type: string) => (type === PATH_MIME ? JSON.stringify(["items", 0, "customer name"]) : ""),
      dropEffect: "none",
    };
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: transfer });
    Object.defineProperty(drop, "clientX", { value: 0 });
    Object.defineProperty(drop, "clientY", { value: 0 });
    await act(async () => {
      view.contentDOM.dispatchEvent(drop);
    });
    await waitFor(() => expect(view.state.doc.toString()).toBe('$json.items[0]["customer name"]'));
  });

  it("opens a full-size view, syncs edits, and closes with Escape", async () => {
    const { latest } = renderEditor({ language: "javascript", multiline: true, initial: "return { ok: true };" });
    await getView();
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Full size" }));
    const dialog = await screen.findByRole("dialog", { name: "JavaScript editor" }, WAIT);
    expect(document.querySelectorAll(".cm-editor")).toHaveLength(1);
    const fullTextbox = within(dialog).getByRole("textbox", { name: "JavaScript editor" });
    await waitFor(() => expect(fullTextbox).toHaveFocus(), WAIT);
    const fullView = EditorView.findFromDOM(fullTextbox);
    expect(fullView).not.toBeNull();
    await replaceText(fullView!, "return { ok: false };");
    expect(latest()).toBe("return { ok: false };");
    await act(async () => {
      fullView!.focus();
    });
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument(), WAIT);
    await waitFor(() => expect(screen.getByRole("button", { name: "Full size" })).toHaveFocus(), WAIT);
    const inline = await getView();
    expect(inline.state.doc.toString()).toBe("return { ok: false };");
  });

  it("keeps full-size completion tooltips outside aria-hidden", async () => {
    renderEditor({ language: "javascript", multiline: true, initial: "" });
    await getView();
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Full size" }));
    const dialog = await screen.findByRole("dialog", { name: "JavaScript editor" }, WAIT);
    const fullTextbox = within(dialog).getByRole("textbox", { name: "JavaScript editor" });
    const fullView = EditorView.findFromDOM(fullTextbox);
    if (!fullView) throw new Error("The full-size editor is missing");
    await replaceText(fullView, "$");
    await act(async () => {
      fullView.focus();
      startCompletion(fullView);
    });
    await waitFor(() => expect(document.querySelector(".cm-tooltip-autocomplete")).not.toBeNull(), WAIT);
    const tooltip = document.querySelector(".cm-tooltip-autocomplete")!;
    expect(tooltip.closest('[aria-hidden="true"]')).toBeNull();
    expect(dialog.contains(tooltip)).toBe(true);
  });
});

describe("expression editor accessibility and keyboard", () => {
  it("leaves the editor with Tab and moves to the next control", async () => {
    const onBlur = vi.fn();
    renderEditor({ initial: "{{ $json.message }}", onBlur });
    const view = await getView();
    await act(async () => {
      view.focus();
    });
    const textbox = screen.getByRole("textbox", { name: "Condition" });
    expect(textbox).toHaveFocus();
    await userEvent.setup().tab();
    expect(textbox).not.toHaveFocus();
    expect(onBlur).toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Insert data" })).toHaveFocus();
  });

  it("has no accessibility violations", async () => {
    renderEditor({ initial: "{{ $json.message }}" });
    await getView();
    const results = await axe.run(document.body, {
      rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
    });
    expect(results.violations).toEqual([]);
  }, 30_000);

  it("has no accessibility violations with the insert menu open", async () => {
    renderEditor({ initial: "{{ $json.message }}" });
    await getView();
    await userEvent.setup().click(screen.getByRole("button", { name: "Insert data" }));
    await screen.findByRole("menu", {}, WAIT);
    const results = await axe.run(document.body, {
      rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
    });
    expect(results.violations).toEqual([]);
  }, 30_000);

  it("has no accessibility violations for a script with an error", async () => {
    renderEditor({ language: "javascript", multiline: true, initial: "const a = 1;\nconst b = {;\nreturn a;" });
    await getView();
    const results = await axe.run(document.body, {
      rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
    });
    expect(results.violations).toEqual([]);
  }, 30_000);
});

describe("route integration", () => {
  it("reads the workflow from /workflows/$workflowId when no source is given", async () => {
    collectPreview(() => okValue("routed"));
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    function RouteEditor() {
      const [value, setValue] = useState("{{ $json.message }}");
      return (
        <>
          <label htmlFor="route-expr">Route expression</label>
          <ExpressionEditor
            id="route-expr"
            aria-describedby={undefined}
            aria-invalid={undefined}
            value={value}
            onChange={setValue}
            onBlur={() => {}}
            language="expression"
            multiline={false}
            nodeId="urgent"
          />
        </>
      );
    }
    const root = createRootRoute({ component: Outlet });
    const workflowRoute = createRoute({ getParentRoute: () => root, path: "/workflows/$workflowId", component: RouteEditor });
    const router = createRouter({
      routeTree: root.addChildren([workflowRoute]),
      history: createMemoryHistory({ initialEntries: ["/workflows/wf_chat"] }),
    });
    await router.load();
    render(
      <QueryClientProvider client={client}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
    expect(await screen.findByText('"routed"', {}, WAIT)).toBeInTheDocument();
    expect(previewRequests[0]).toMatchObject({
      expression: "{{ $json.message }}",
      run_id: "run_failed",
      node_id: "urgent",
    });
  });
});

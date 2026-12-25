import "@/components/app/test-env";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw";
import { setupServer } from "msw/node";
import { useState } from "react";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import type { Json, NodeDescriptor, ParamField, ParamKind, WorkflowNode } from "@/lib/api";
import { handlers } from "@/mocks/handlers";
import { resetMocks } from "@/mocks/state";

import { Inspector, type InspectorProps } from "./Inspector";
import { formatOperand, parseOperand, validateParams } from "./params";

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterEach(() => {
  server.resetHandlers();
  vi.unstubAllGlobals();
});
afterAll(() => server.close());

const field = (key: string, label: string, kind: ParamKind, extra: Partial<ParamField> = {}): ParamField => ({
  key, label, help: null, kind, required: false, default: null, expressions: false, once: false, show_when: null, ...extra,
});

const TEXT = field("text", "Text", { type: "text" }, { help: "A short text.", required: true });
const CREDENTIAL = field("credential", "Credential", { type: "credential", value: "ai" });
const CRON = field("cron", "Cron", { type: "cron" });

const ALL: ParamField[] = [
  TEXT,
  field("long", "Long", { type: "long_text" }),
  field("number", "Number", { type: "number" }),
  field("boolean", "Boolean", { type: "boolean" }, { default: false }),
  field("select", "Select", { type: "select", value: [{ value: "a", label: "Alpha" }, { value: "b", label: "Beta" }] }, { default: "a" }),
  field("json", "Json", { type: "json" }),
  field("code", "Code", { type: "code" }),
  field("pairs", "Pairs", { type: "key_value" }),
  field("list", "Rules", { type: "list", value: [field("name", "Name", { type: "text" }, { required: true })] }),
  field("conditions", "Conditions", { type: "conditions" }),
  CREDENTIAL,
  field("workflow", "Workflow", { type: "workflow" }),
  CRON,
  field("duration", "Duration", { type: "duration" }),
  field("form", "Form", { type: "form_fields" }),
];

function setup(
  fields: ParamField[],
  params: Record<string, Json> = {},
  extra: Partial<InspectorProps> = {},
  type = "test.all",
) {
  let latest: WorkflowNode = { id: "step", type, type_version: 1, name: "My step", position: { x: 0, y: 0 }, params };
  const descriptor: NodeDescriptor = {
    type, version: 1, name: "Test", description: "A test step.", group: "action", icon: "globe", inputs: ["main"], params: fields, safe_to_repeat: true,
  };
  const onTest = vi.fn();
  const onClose = vi.fn();
  function Harness() {
    const [node, setNode] = useState(latest);
    return (
      <Inspector
        node={node}
        descriptor={descriptor}
        onChange={(next) => { latest = next; setNode(next); }}
        onClose={onClose}
        onTest={onTest}
        timezone="UTC"
        {...extra}
      />
    );
  }
  resetMocks();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}><Harness /></QueryClientProvider>);
  return { user: userEvent.setup(), node: () => latest, onTest, onClose };
}

const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label, { exact: true }), { target: { value } });

async function choose(user: ReturnType<typeof userEvent.setup>, label: string, option: string) {
  await user.click(screen.getByRole("combobox", { name: label }));
  await user.click(await screen.findByRole("option", { name: option }));
}

describe("parameter form", () => {
  it("renders every parameter kind and saves the documented shapes", async () => {
    const { user, node, onTest } = setup(ALL);

    type("Text", "hello");
    type("Long", "two\nlines");
    type("Number", "4.5");
    await user.click(screen.getByRole("checkbox", { name: "Boolean" }));
    await choose(user, "Select", "Beta");
    type("Json", '{"a":[1]}');
    type("Code", "return $input;");

    await user.click(screen.getByRole("button", { name: "Add to pairs" }));
    await user.click(screen.getByRole("button", { name: "Add to pairs" }));
    for (const [i, value] of ["text/plain", "text/html"].entries()) {
      type(`Pairs name ${i + 1}`, "Accept");
      type(`Pairs value ${i + 1}`, value);
    }

    await user.click(screen.getByRole("button", { name: "Add to rules" }));
    type("Name", "vip");

    await user.click(screen.getByRole("button", { name: "Add condition" }));
    type("Value 1", "{{ $json.total }}");
    await choose(user, "Operator 1", "is greater than");
    type("Compare with 1", "10");

    await choose(user, "Credential", "Local Ollama");
    await choose(user, "Workflow", "Daily sales report");
    type("Cron", "0 8 * * 1");
    type("Duration", "90");

    await user.click(screen.getByRole("button", { name: "Add form field" }));
    type("Label", "Size");
    type("Key", "size");
    await choose(user, "Type", "Select");
    type("Options", "S\nM\n");
    await user.click(screen.getByRole("checkbox", { name: "Required" }));

    expect(node().params).toEqual({
      text: "hello",
      long: "two\nlines",
      number: 4.5,
      boolean: true,
      select: "b",
      json: { a: [1] },
      code: "return $input;",
      pairs: [{ name: "Accept", value: "text/plain" }, { name: "Accept", value: "text/html" }],
      list: [{ name: "vip" }],
      conditions: { match: "all", conditions: [{ left: "{{ $json.total }}", operator: "greater", right: 10 }] },
      credential: "cred_ai",
      workflow: "wf_report",
      cron: "0 8 * * 1",
      duration: 90_000,
      form: [{ key: "size", label: "Size", type: "select", required: true, placeholder: "", options: ["S", "M"] }],
    });
    expect(validateParams(ALL, node().params)).toEqual({});
    await user.click(screen.getByRole("button", { name: "Test step" }));
    expect(onTest).toHaveBeenCalledOnce();
  }, 60_000);

  it("does not let hidden fields block saving or testing", async () => {
    const fields = [
      field("mode", "Mode", { type: "boolean" }, { default: true }),
      field("body", "Body", { type: "json" }, { required: true, show_when: { key: "mode", equals: [true] } }),
    ];
    const { user, onTest } = setup(fields);
    type("Body", "{ nope");
    await user.click(screen.getByRole("button", { name: "Test step" }));
    expect(onTest).not.toHaveBeenCalled();

    await user.click(screen.getByRole("checkbox", { name: "Mode" }));
    expect(screen.queryByLabelText("Body")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Test step" }));
    expect(onTest).toHaveBeenCalledOnce();
  });

  it("links labels, hints, and errors, and validates on blur", async () => {
    const { user } = setup([TEXT]);
    const input = screen.getByRole("textbox", { name: "Text" });
    expect(input).toHaveAccessibleDescription("A short text.");
    expect(input).not.toHaveAttribute("aria-invalid");
    await user.click(input);
    await user.tab();
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(input).toHaveAccessibleDescription("A short text. Enter a value for Text.");
  });

  it("has no accessibility violations", async () => {
    setup(ALL);
    const results = await axe.run(document.body, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
    expect(results.violations).toEqual([]);
  }, 30_000);

  it("links draft errors for numbers and JSON to their fields", async () => {
    const { user, node } = setup([
      field("limit", "Limit", { type: "number" }, { required: true }),
      field("count", "Count", { type: "number" }),
      field("data", "Data", { type: "json" }),
    ]);
    const limit = screen.getByLabelText("Limit");
    await user.click(limit);
    await user.type(limit, "x");
    await user.tab();
    // While the draft is invalid, its message replaces any stored error.
    expect(limit).toHaveAccessibleDescription("Enter a number.");
    expect(screen.getAllByText(/Enter a number|Enter a value for Limit/)).toHaveLength(1);

    const count = screen.getByLabelText("Count");
    await user.click(count);
    await user.type(count, "abc");
    expect(count).toHaveAttribute("aria-invalid", "true");
    expect(count).toHaveAccessibleDescription("Enter a number.");
    await user.clear(count);
    await user.type(count, "12");
    expect(count).not.toHaveAttribute("aria-invalid");
    expect(count).not.toHaveAccessibleDescription("Enter a number.");
    expect(node().params.count).toBe(12);

    const data = screen.getByLabelText("Data");
    await user.click(data);
    await user.type(data, "{{");
    expect(data).toHaveAttribute("aria-invalid", "true");
    expect(data).toHaveAccessibleDescription("Enter valid JSON.");
    expect(screen.getAllByText("Enter valid JSON.")).toHaveLength(1);
  });

  it("shows the server's problems for this step only", () => {
    setup([TEXT], { text: "x" }, {
      issues: [
        { path: "nodes[0].params.text", node_id: "step", message: "Too short." },
        { path: "nodes[1].params.text", node_id: "other", message: "Elsewhere." },
      ],
    });
    expect(screen.getByRole("textbox", { name: "Text" })).toHaveAccessibleDescription("A short text. Too short.");
    expect(screen.queryByText("Elsewhere.")).not.toBeInTheDocument();
  });

  it("switches a number to an expression and back", async () => {
    const { user, node } = setup([field("limit", "Limit", { type: "number" }, { expressions: true, default: 4 })]);
    await user.click(screen.getByRole("button", { name: "Use an expression for Limit" }));
    expect(node().params.limit).toBe("{{ 4 }}");
    await user.click(screen.getByRole("button", { name: "Use a fixed value for Limit" }));
    expect(node().params).toEqual({});
  });

  it("keeps the typed number when the duration unit changes", async () => {
    const { user, node } = setup([field("wait", "Wait", { type: "duration" })], { wait: 5000 });
    await choose(user, "Wait unit", "minutes");
    expect(screen.getByLabelText("Wait")).toHaveValue("5");
    expect(node().params.wait).toBe(300_000);
  });

  it("types decimal and negative condition values without rewriting them", async () => {
    const { user, node } = setup([field("conditions", "Conditions", { type: "conditions" }, { required: true, expressions: true })]);
    await user.click(screen.getByRole("button", { name: "Add condition" }));
    const left = screen.getByLabelText("Value 1");
    await user.click(left);
    await user.keyboard("1.05");
    expect(left).toHaveValue("1.05");
    const right = screen.getByLabelText("Compare with 1");
    await user.click(right);
    await user.keyboard("-0.5");
    expect(right).toHaveValue("-0.5");
    await user.tab();
    await user.click(screen.getByRole("button", { name: "Add condition" }));
    await user.click(screen.getByLabelText("Value 2"));
    await user.keyboard("0.05");
    await user.tab();
    expect(node().params.conditions).toEqual({
      match: "all",
      conditions: [
        { left: 1.05, operator: "equals", right: -0.5 },
        { left: 0.05, operator: "equals", right: "" },
      ],
    });
  });

  it("converts the compared value when the operator changes", async () => {
    const { user, node } = setup(
      [field("conditions", "Conditions", { type: "conditions" }, { required: true, expressions: true })],
      { conditions: { match: "all", conditions: [{ left: "{{ $json.status }}", operator: "equals", right: 503 }] } },
    );
    await choose(user, "Operator 1", "contains");
    expect(screen.getByLabelText("Compare with 1")).toHaveValue("503");
    expect(node().params.conditions).toEqual({
      match: "all",
      conditions: [{ left: "{{ $json.status }}", operator: "contains", right: "503" }],
    });
    await choose(user, "Operator 1", "is greater than");
    expect(screen.getByLabelText("Compare with 1")).toHaveValue("503");
    expect(node().params.conditions).toEqual({
      match: "all",
      conditions: [{ left: "{{ $json.status }}", operator: "greater", right: 503 }],
    });
  });

  it("flags a compared value that does not fit the new operator", async () => {
    const { user, node, onTest } = setup(
      [field("conditions", "Conditions", { type: "conditions" }, { required: true, expressions: true })],
      { conditions: { match: "all", conditions: [{ left: "{{ $json.status }}", operator: "contains", right: "abc" }] } },
    );
    await choose(user, "Operator 1", "is greater than");
    const right = screen.getByLabelText("Compare with 1");
    expect(right).toHaveValue("abc");
    expect(right).toHaveAttribute("aria-invalid", "true");
    expect(right).toHaveAccessibleDescription("Enter a number to compare.");
    expect(node().params.conditions).toEqual({
      match: "all",
      conditions: [{ left: "{{ $json.status }}", operator: "greater", right: "abc" }],
    });
    await user.click(screen.getByRole("button", { name: "Test step" }));
    expect(onTest).not.toHaveBeenCalled();
  });

  it("keeps the type of condition values", () => {
    expect(parseOperand("10", "equals", "right")).toBe(10);
    expect(parseOperand('"10"', "equals", "right")).toBe("10");
    expect(formatOperand("10", "equals", "right")).toBe('"10"');
    expect(parseOperand("503", "contains", "right")).toBe("503");
  });

  it("explains a schedule and lists the next runs", async () => {
    setup([CRON], { cron: "0 8 * * *" });
    expect(screen.getByText("At 08:00 AM")).toBeInTheDocument();
    const runs = await screen.findByRole("list", { name: "Next runs" }, { timeout: 3000 });
    expect(within(runs).getAllByRole("listitem")).toHaveLength(3);
  });

  it("creates a credential in place and selects it", async () => {
    const { user, node } = setup([CREDENTIAL]);
    await user.click(screen.getByRole("button", { name: "New credential" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(await within(dialog).findByLabelText("Credential name"), "Hosted");
    await user.type(within(dialog).getByLabelText("Base URL"), "http://ai.test/v1");
    await user.click(within(dialog).getByRole("button", { name: "Create credential" }));
    expect(await screen.findByRole("combobox", { name: "Credential" })).toHaveTextContent("Hosted");
    expect(node().params.credential).toMatch(/^cred_/);
  });

  it("ignores a cURL import that finishes after the dialog closed", async () => {
    let release = () => {};
    server.use(
      http.post(
        "/api/import/curl",
        () =>
          new Promise<Response>((resolve) => {
            release = () => resolve(HttpResponse.json({ params: { method: "POST", url: "https://late.example/api" } }));
          }),
      ),
    );
    const url = field("url", "URL", { type: "text" });
    const { user, node } = setup([url], { url: "https://old.example" }, {}, "action.http");
    await user.click(screen.getByRole("button", { name: "Import cURL" }));
    type("cURL command", "curl https://late.example/api");
    await user.click(screen.getByRole("button", { name: "Import" }));
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    type("URL", "https://edited.example");
    await act(async () => {
      release();
    });
    await act(async () => {});
    expect(node().params).toEqual({ url: "https://edited.example" });
  });

  it("ignores a credential created after the dialog closed", async () => {
    let release = () => {};
    server.use(
      http.post(
        "/api/credentials",
        () =>
          new Promise<Response>((resolve) => {
            release = () =>
              resolve(
                HttpResponse.json(
                  { id: "cred_late", name: "Late", type: "ai", fields_set: ["base_url"], used_by: [], created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z" },
                  { status: 201 },
                ),
              );
          }),
      ),
    );
    const { user, node } = setup([CREDENTIAL]);
    await user.click(screen.getByRole("button", { name: "New credential" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(await within(dialog).findByLabelText("Credential name"), "Late");
    await user.type(within(dialog).getByLabelText("Base URL"), "http://ai.test/v1");
    await user.click(within(dialog).getByRole("button", { name: "Create credential" }));
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await act(async () => {
      release();
    });
    await act(async () => {});
    expect(node().params.credential).toBeUndefined();
    expect(screen.getByRole("combobox", { name: "Credential" })).not.toHaveTextContent("Late");
  });

  it("imports a cURL command into the HTTP step", async () => {
    const url = field("url", "URL", { type: "text" });
    const { user, node } = setup([url], { url: "old", stale: true }, {}, "action.http");
    await user.click(screen.getByRole("button", { name: "Import cURL" }));
    type("cURL command", "curl nothing");
    await user.click(screen.getByRole("button", { name: "Import" }));
    expect(await screen.findByText("Paste a cURL command that has a URL.")).toBeInTheDocument();
    type("cURL command", "curl https://example.com/a");
    await user.click(screen.getByRole("button", { name: "Import" }));
    expect(await screen.findByDisplayValue("https://example.com/a")).toBeInTheDocument();
    expect(node().params).toEqual({ method: "GET", url: "https://example.com/a" });
  });

  it("saves the step settings", async () => {
    const { user, node } = setup([]);
    await user.click(screen.getByText("Step settings"));
    await choose(user, "When this step fails", "Send to the error output");
    type("Attempts", "3");
    await choose(user, "Backoff", "Longer each time");
    type("Step timeout", "30");
    await user.click(screen.getByRole("checkbox", { name: "Always output data" }));
    type("Mock data", '[{"json":{"id":1}}]');
    type("Notes", "Careful");
    expect(node()).toMatchObject({
      on_error: "error_output",
      retry: { max_attempts: 3, delay_ms: 1000, backoff: "exponential" },
      timeout_ms: 30_000,
      always_output: true,
      mock_output: [{ json: { id: 1 } }],
      notes: "Careful",
    });
    type("Mock data", "[1]");
    expect(screen.getByLabelText("Mock data")).toHaveAttribute("aria-invalid", "true");
    expect(node().mock_output).toEqual([{ json: { id: 1 } }]);
  });
});

describe("layout", () => {
  it("shows input, settings, and output side by side in the wide view", async () => {
    const { user } = setup([]);
    expect(screen.getByRole("tab", { name: "Input" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Wide view" }));
    const dialog = await screen.findByRole("dialog");
    for (const name of ["Input", "Settings", "Output"]) {
      expect(within(dialog).getByRole("region", { name })).toBeInTheDocument();
    }
  });

  it("is a sheet on a small screen", async () => {
    vi.stubGlobal("matchMedia", () => Object.assign(new EventTarget(), { matches: true }));
    const { user, onClose } = setup([]);
    expect(screen.getByRole("dialog")).toHaveAttribute("data-slot", "sheet-content");
    expect(screen.queryByRole("button", { name: "Wide view" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Close inspector" }));
    expect(onClose).toHaveBeenCalled();
  });
});

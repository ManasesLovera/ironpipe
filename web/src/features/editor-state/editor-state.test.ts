import { describe, expect, it } from "vitest";

import type { Workflow, WorkflowNode } from "@/lib/api/types";
import { createData } from "@/mocks/data";

import { createEditorStore, freshId, NODE_WIDTH, nodeHeight, readSteps, rewriteReferences, validateWorkflow, type EditorStore } from ".";

const { nodeTypes, workflows } = createData();
const chatbot = () => structuredClone(workflows[0]!.draft);
const open = (workflow: Workflow = chatbot()) => createEditorStore(workflow, nodeTypes);
const names = (editor: EditorStore) => editor.getState().workflow.nodes.map((n) => n.id);
const wires = (editor: EditorStore) =>
  editor.getState().workflow.edges.map((e) => `${e.from}.${e.output ?? "main"}>${e.to}`);
const link = (from: string, to: string, output = "main") => ({ from, output, to, input: "main" });
const node = (id: string, params: WorkflowNode["params"] = {}, type = "action.http"): WorkflowNode => ({
  id,
  type,
  type_version: 1,
  name: id,
  position: { x: 0, y: 0 },
  params,
});

describe("undo and redo", () => {
  const clip = open().copy(["urgent", "ticket"]);
  const operations: [string, (editor: EditorStore) => unknown][] = [
    ["add", (e) => e.addNode("action.http")],
    ["add after a step", (e) => e.addNode("action.http", { from: { node: "ticket" } })],
    ["add before a step", (e) => e.addNode("action.http", { to: { node: "urgent" } })],
    ["insert on a connection", (e) => e.addNode("action.http", { edge: link("chat", "urgent") })],
    ["connect", (e) => e.connect(link("chat", "ticket"))],
    ["remove a connection", (e) => e.removeEdge(link("chat", "urgent"))],
    ["delete", (e) => e.removeNodes(["urgent"])],
    ["move", (e) => e.moveNodes(new Map([["chat", { x: 40, y: 80 }]]))],
    ["nudge", (e) => e.nudge(["chat", "urgent"], 20, 0)],
    ["duplicate", (e) => e.duplicate(["urgent", "ticket"])],
    ["paste", (e) => e.paste(clip)],
    ["disable", (e) => e.toggleDisabled(["urgent"])],
    ["rename", (e) => e.rename("urgent", "Is it on fire?")],
    ["change settings of a step", (e) => e.updateNode("urgent", { notes: "check" })],
    ["change the workflow", (e) => e.updateWorkflow({ name: "Helpdesk" })],
    ["tidy up", (e) => (e.moveNodes(new Map([["ticket", { x: 0, y: 400 }]])), e.tidy())],
  ];

  it.each(operations)("covers %s", (name, run) => {
    const editor = open();
    if (name === "tidy up") editor.load({ ...chatbot(), nodes: chatbot().nodes.map((n) => ({ ...n, position: { x: 0, y: 0 } })) });
    const before = editor.getState().workflow;
    run(editor);
    const after = editor.getState().workflow;
    expect(after).not.toEqual(before);
    expect(editor.getState().dirty).toBe(true);

    while (editor.getState().canUndo) editor.undo();
    expect(editor.getState().workflow).toBe(before);
    expect(editor.getState().dirty).toBe(false);
    while (editor.getState().canRedo) editor.redo();
    expect(editor.getState().workflow).toBe(after);
  });

  it("groups repeated nudges, until something else happens", () => {
    const editor = open();
    editor.nudge(["chat"], 20, 0);
    editor.nudge(["chat"], 20, 0);
    editor.select(["chat"]);
    editor.nudge(["chat"], 20, 0);
    editor.undo();
    expect(editor.getState().workflow.nodes[0]!.position.x).toBe(40);
    editor.undo();
    expect(editor.getState().workflow.nodes[0]!.position.x).toBe(0);
    expect(editor.getState().canUndo).toBe(false);
  });

  it("keeps history and tracks later edits across a save", () => {
    const editor = open();
    editor.rename("urgent", "A");
    const snapshot = editor.getState().workflow;
    editor.rename("urgent", "B");
    editor.markSaved(snapshot);
    expect(editor.getState().dirty).toBe(true);
    editor.undo();
    expect(editor.getState().dirty).toBe(false);
    expect(editor.getState().canUndo).toBe(true);
  });

  it("ignores changes that change nothing", () => {
    const editor = open();
    editor.rename("urgent", "  ");
    editor.rename("urgent", "Is it urgent?");
    editor.removeNodes(["gone"]);
    editor.moveNodes(new Map([["chat", { x: 0, y: 0 }]]));
    expect(editor.getState().canUndo).toBe(false);
  });

  it("drops deleted steps from the selection and restores it on undo", () => {
    const editor = open();
    editor.select(["urgent"]);
    editor.removeNodes(["urgent"]);
    expect(editor.getState().selection.nodes).toEqual([]);
    editor.undo();
    expect(editor.getState().selection.nodes).toEqual(["urgent"]);
  });
});

describe("adding and connecting", () => {
  it("gives new steps unused IDs, names, defaults, and a free spot", () => {
    const editor = open();
    editor.addNode("action.http");
    editor.addNode("action.http");
    const [first, second] = editor.getState().workflow.nodes.slice(-2);
    expect([first!.id, second!.id]).toEqual(["http_request", "http_request_2"]);
    expect(second!.name).toBe("HTTP Request 2");
    expect(first!.params).toEqual({ method: "GET" });
    expect(second!.position).not.toEqual(first!.position);
  });

  it("inserts between two steps and makes room", () => {
    const editor = open();
    editor.addNode("action.http", { edge: link("chat", "urgent") });
    expect(wires(editor)).toEqual(["chat.main>http_request", "http_request.main>urgent", "urgent.true>ticket"]);
    const x = Object.fromEntries(editor.getState().workflow.nodes.map((n) => [n.id, n.position.x]));
    expect(x).toMatchObject({ chat: 0, http_request: 260, urgent: 520, ticket: 780 });
  });

  it("connects from the first free output", () => {
    const editor = open();
    editor.addNode("action.http", { from: { node: "urgent" } });
    expect(wires(editor)).toContain("urgent.false>http_request");
  });

  it.each([
    [link("ticket", "urgent"), /loop: Create ticket → Is it urgent\? → Create ticket\./],
    [link("urgent", "urgent", "true"), /itself/],
    [link("urgent", "chat", "true"), /is a trigger/],
    [link("chat", "urgent"), /already connected/],
    [link("chat", "ticket", "nope"), /no output/],
  ])("refuses %o and says why", (edge, reason) => {
    const editor = open();
    const before = editor.getState().workflow;
    expect(editor.connect(edge)).toEqual({ ok: false, reason: expect.stringMatching(reason) });
    expect(editor.getState().workflow).toBe(before);
  });

  it("refuses to add a trigger after a step", () => {
    const editor = open();
    expect(editor.addNode("trigger.manual", { from: { node: "ticket" } }).ok).toBe(false);
    expect(names(editor)).toHaveLength(3);
  });
});

describe("copy and paste", () => {
  const source: Workflow = {
    ...chatbot(),
    nodes: [
      node("fetch"),
      node("fetch_2", { url: "{{ $steps.fetch.json.url }}" }),
      node("last", {
        url: '{{ $steps["fetch_2"].json.a + $steps?.fetch.items.length + $steps.other.json }}',
        headers: [{ name: "x", value: "{{ $steps['fetch'].json.id }} {{ $steps.fetcher.json }}" }],
      }),
    ],
    edges: [{ from: "fetch", to: "fetch_2" }],
  };

  it("uses new IDs in another workflow and rewrites references", () => {
    const target = open();
    const result = target.paste(open(source).copy(["fetch", "fetch_2", "last"]));
    expect(result).toEqual({ ok: true, ids: ["fetch_3", "fetch_4", "last_2"] });
    const [, second, third] = target.getState().workflow.nodes.slice(-3);
    expect(second!.params.url).toBe("{{ $steps.fetch_3.json.url }}");
    expect(third!.params.url).toBe('{{ $steps["fetch_4"].json.a + $steps?.fetch_3.items.length + $steps.other.json }}');
    expect(third!.params.headers).toEqual([
      { name: "x", value: "{{ $steps['fetch_3'].json.id }} {{ $steps.fetcher.json }}" },
    ]);
    expect(wires(target)).toContain("fetch_3.main>fetch_4");
    expect(target.getState().selection.nodes).toEqual(["fetch_3", "fetch_4", "last_2"]);
  });

  it("never chains renames", () => {
    const renames = new Map([
      ["a", "a_2"],
      ["a_2", "a_3"],
    ]);
    expect(rewriteReferences({ v: "$steps.a $steps.a_2" }, renames)).toEqual({ v: "$steps.a_2 $steps.a_3" });
  });

  it.each([
    ["partly over", 40, 0],
    ["exactly over", 0, 0],
    ["just above", 0, -40],
  ])("never pastes a step %s another", (_, x, y) => {
    const editor = open({ ...chatbot(), nodes: [node("a")], edges: [] });
    const tall = node("b", { rules: [{ name: "x" }, { name: "y" }, { name: "z" }] }, "logic.switch");
    const clip = open({ ...chatbot(), nodes: [{ ...tall, position: { x, y } }], edges: [] }).copy(["b"]);
    editor.paste(clip);
    editor.paste(clip);
    const [first, ...pasted] = editor.getState().workflow.nodes;
    const boxes = [first!, ...pasted].map((n) => ({ ...n.position, bottom: n.position.y + nodeHeight(n) }));
    for (const [i, box] of boxes.entries()) {
      for (const other of boxes.slice(i + 1)) {
        const apart = Math.abs(box.x - other.x) >= NODE_WIDTH || box.bottom <= other.y || other.bottom <= box.y;
        expect(apart, JSON.stringify(boxes)).toBe(true);
      }
    }
  });

  it.each(["hello", '{"a":1}', "[1]", "null"])("ignores other clipboard text: %s", (text) => {
    expect(open().paste(text)).toEqual({ ok: false, reason: null });
  });

  it("rejects damaged steps and drops unknown fields and impossible connections", () => {
    const clip = (nodes: unknown[], edges: unknown[] = []) => JSON.stringify({ kind: "ironpipe/steps", nodes, edges });
    expect(open().paste(clip([{ id: "x" }]))).toEqual({ ok: false, reason: expect.stringMatching(/damaged/) });
    expect(open().paste(clip([node("x"), node("x")])).ok).toBe(false);
    const read = readSteps(clip([{ ...node("x"), secret: "s" }]));
    expect(read.ok && read.clip.nodes[0]).not.toHaveProperty("secret");
    const editor = open();
    editor.paste(clip([node("a"), node("b")], [{ from: "a", to: "b" }, { from: "b", to: "a" }]));
    expect(wires(editor).slice(2)).toEqual(["a_2.main>b_2"]);
  });

  it("keeps IDs valid at the length limit", () => {
    const long = "a".repeat(64);
    expect(freshId(long, new Set([long]))).toMatch(/^[a-z][a-z0-9_]{0,63}$/);
    expect(freshId("123 ¿?", new Set())).toBe("step");
  });
});

describe("problems", () => {
  it("reports what blocks publishing, and merges the server's findings until the next edit", () => {
    const editor = open();
    editor.addNode("action.http");
    expect(editor.getState().problems.errors).toEqual([
      { path: "nodes[3].params.url", node_id: "http_request", message: "Enter a value for URL." },
    ]);
    expect(editor.getState().problems.warnings[0]?.node_id).toBe("http_request");

    const extra = { path: "settings.timezone", node_id: null, message: "Unknown zone." };
    editor.setServerProblems({ errors: [extra], warnings: [] }, editor.getState().workflow);
    expect(editor.getState().problems.errors).toContainEqual(extra);
    editor.rename("urgent", "A");
    expect(editor.getState().problems.errors).not.toContainEqual(extra);
  });

  it("finds loops, missing triggers, and missing outputs in a loaded file", () => {
    const workflow = chatbot();
    workflow.nodes = [node("a"), node("b")];
    workflow.edges = [{ from: "a", to: "b" }, { from: "b", to: "a", output: "x" }];
    const messages = validateWorkflow(workflow, []).errors.map((i) => i.message);
    expect(messages).toEqual([
      'The step has no output "x".',
      "The connections form a loop through: b, a. Remove one of them.",
      "Add a trigger to start the workflow.",
    ]);
  });
});

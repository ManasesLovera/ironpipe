import "@/components/app/test-env";
import "./test-env";

import { act, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { createRef } from "react";
import { toast, Toaster } from "sonner";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createEditorStore } from "@/features/editor-state";
import { createData } from "@/mocks/data";

import { WorkflowCanvas, type CanvasHandle, type WorkflowCanvasProps } from ".";
import { toFlowNodes } from "./flow";

vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 5000 });
afterEach(() => toast.dismiss());

const { nodeTypes, workflows } = createData();

function open(props: Partial<WorkflowCanvasProps> = {}) {
  const editor = createEditorStore(structuredClone(workflows[0]!.draft), nodeTypes);
  const view = render(
    <>
      <WorkflowCanvas editor={editor} {...props} />
      <Toaster />
    </>,
  );
  return { editor, user: userEvent.setup(), view };
}

const step = (name: string) => screen.getByRole("group", { name: new RegExp(`^${name},`) });
const focus = (name: string) => act(() => step(name).focus());
const ids = (editor: ReturnType<typeof open>["editor"]) => editor.getState().workflow.nodes.map((n) => n.id);
const announced = () => document.querySelector("[aria-live=polite]")!.textContent;

describe("steps", () => {
  it("announce name, type, and status, in the order the workflow runs", () => {
    open();
    expect(screen.getAllByRole("group").map((n) => n.getAttribute("aria-label"))).toEqual([
      "Chat message, Chat message step, Not run",
      "Is it urgent?, If step, Not run",
      "Create ticket, HTTP Request step, Not run",
    ]);
    expect(step("Chat message")).toHaveAttribute("aria-roledescription", "step");
  });

  it("show every state", () => {
    const statuses = ["running", "waiting", "success", "failed", "skipped"] as const;
    const words = ["Running", "Waiting", "Success", "Failed", "Skipped"];
    const { view, editor } = open();
    for (const [i, status] of statuses.entries()) {
      view.rerender(<WorkflowCanvas editor={editor} steps={[{ node_id: "chat", status, item_counts: {} }]} />);
      expect(within(step("Chat message")).getByText(words[i]!)).toBeInTheDocument();
    }
    view.rerender(<WorkflowCanvas editor={editor} />);
    expect(within(step("Chat message")).getByText("Not run")).toBeInTheDocument();
    act(() => editor.toggleDisabled(["chat"]));
    expect(within(step("Chat message")).getByText("Skipped")).toBeInTheDocument();
    act(() => void editor.updateNode("ticket", { params: {} }));
    expect(within(step("Create ticket")).getByText("Needs setup")).toBeInTheDocument();
  });

  it("announce run changes together", async () => {
    const { view, editor } = open({ steps: [] });
    view.rerender(
      <>
        <WorkflowCanvas
          editor={editor}
          steps={[
            { node_id: "chat", status: "success", item_counts: { main: 2 } },
            { node_id: "urgent", status: "running", item_counts: {} },
          ]}
        />
        <Toaster />
      </>,
    );
    await waitFor(() => expect(announced()).toBe("Chat message: success. Is it urgent?: running."));
    expect(await screen.findByText("2 items")).toBeInTheDocument();
    expect(screen.getByText("yes")).toBeInTheDocument();
  });
});

describe("keyboard", () => {
  it("selects with focus, moves, disables, duplicates, deletes, and undoes", async () => {
    const { editor, user } = open();
    focus("Chat message");
    await user.keyboard("{Shift>}");
    await user.keyboard("{/Shift}");
    expect(editor.getState().selection.nodes).toEqual(["chat"]);

    await user.keyboard("{ArrowDown}{Shift>}{ArrowRight}{/Shift}");
    expect(editor.getState().workflow.nodes[0]!.position).toEqual({ x: 100, y: 20 });
    expect(announced()).toBe("Moved Chat message to 100, 20.");

    await user.keyboard("d");
    expect(editor.getState().workflow.nodes[0]!.disabled).toBe(true);
    await user.keyboard("{Control>}d{/Control}");
    expect(ids(editor)).toEqual(["chat", "urgent", "ticket", "chat_2"]);
    await waitFor(() => expect(document.activeElement).toHaveAttribute("data-id", "chat_2"));

    await user.keyboard("{Delete}");
    expect(ids(editor)).toHaveLength(3);
    expect(announced()).toMatch(/^Deleted .*Ctrl\+Z/);
    await user.keyboard("{Control>}z{/Control}");
    expect(ids(editor)).toHaveLength(4);
    await user.keyboard("{Control>}{Shift>}z{/Shift}{/Control}");
    expect(ids(editor)).toHaveLength(3);
  });

  it("moves through steps with Tab, opens the inspector, and runs", async () => {
    const onOpenInspector = vi.fn();
    const onTestRun = vi.fn();
    const { editor, user } = open({ onOpenInspector, onTestRun });
    await user.tab();
    expect(document.activeElement).toBe(step("Chat message"));
    await user.keyboard("{Enter}");
    expect(onOpenInspector).toHaveBeenCalledWith("chat");
    await user.tab();
    expect(document.activeElement).toBe(step("Is it urgent\\?"));
    expect(editor.getState().selection.nodes).toEqual(["urgent"]);
    await user.keyboard("{Control>}{Enter}{/Control}");
    expect(onTestRun).toHaveBeenCalledOnce();
  });

  it("selects several steps with Space and everything with Ctrl+A", async () => {
    const { editor, user } = open();
    focus("Chat message");
    await user.keyboard(" ");
    expect(editor.getState().selection.nodes).toEqual(["chat"]);
    focus("Create ticket");
    await user.keyboard(" ");
    expect(editor.getState().selection.nodes).toEqual(["chat", "ticket"]);
    await user.keyboard("{Escape}");
    expect(editor.getState().selection.nodes).toEqual([]);
    await user.keyboard("{Control>}a{/Control}");
    expect(editor.getState().selection.nodes).toHaveLength(3);
  });

  it("adds a step with Ctrl+K, where searching http offers HTTP Request first", async () => {
    const { editor, user } = open();
    focus("Create ticket");
    await user.keyboard("{Control>}k{/Control}");
    const dialog = await screen.findByRole("dialog", { name: "Search steps" });
    expect(within(dialog).getByRole("combobox")).toHaveFocus();
    // A step that follows another cannot be a trigger.
    expect(within(dialog).queryByText("Triggers")).not.toBeInTheDocument();
    await user.keyboard("http");
    const first = within(dialog).getAllByRole("option")[0]!;
    expect(first).toHaveTextContent("HTTP Request");
    // Screen readers follow the highlighted result.
    await waitFor(() => expect(within(dialog).getByRole("combobox")).toHaveAttribute("aria-activedescendant", first.id));
    await user.keyboard("{Enter}");

    expect(editor.getState().workflow.edges.at(-1)).toMatchObject({ from: "ticket", to: "http_request" });
    await waitFor(() => expect(document.activeElement).toHaveAttribute("data-id", "http_request"));

    // Undoing removes the focused step; focus goes back to the one before it.
    await user.keyboard("{Control>}z{/Control}");
    await waitFor(() => expect(document.activeElement).toHaveAttribute("data-id", "ticket"));
  });

  it("focuses the first menu item on Shift+F10 and the menu container on right-click", async () => {
    const { user } = open();
    focus("Is it urgent\\?");
    await user.keyboard("{Shift>}{F10}{/Shift}");
    await waitFor(() =>
      expect(screen.getByRole("menuitem", { name: "Connect to…" })).toHaveFocus(),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("menu")).not.toBeInTheDocument());

    await user.pointer({ keys: "[MouseRight]", target: step("Is it urgent\\?") });
    const menu = await screen.findByRole("menu");
    await waitFor(() => expect(menu).toHaveFocus());
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("menuitem", { name: "Connect to…" })).toHaveFocus();
  });

  it("connects through the step menu, offering only valid targets", async () => {
    const { editor, user } = open();
    act(() => editor.removeEdge({ from: "urgent", output: "true", to: "ticket", input: "main" }));
    focus("Is it urgent\\?");
    await user.keyboard("{Shift>}{F10}{/Shift}");
    await user.click(await screen.findByRole("menuitem", { name: "Connect to…" }));
    const dialog = await screen.findByRole("dialog", { name: "Connect Is it urgent? to" });
    // Not itself, and not the trigger.
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Create ticketfrom yes",
      "Create ticketfrom no",
    ]);
    await user.keyboard("{ArrowDown}{Enter}");
    expect(editor.getState().workflow.edges.at(-1)).toMatchObject({ output: "false", to: "ticket" });
    expect(announced()).toBe("Connected Is it urgent? to Create ticket.");
    await waitFor(() => expect(document.activeElement).toBe(step("Is it urgent\\?")));
  });

  it("inserts, disconnects, and renames through the menu using only keys", async () => {
    const { editor, user } = open();
    const choose = async (name: RegExp | string) => {
      const item = await screen.findByRole("menuitem", { name });
      act(() => item.focus());
      await user.keyboard("{Enter}");
    };
    focus("Chat message");
    await user.keyboard("{ContextMenu}");
    await choose("Insert step before Is it urgent?");
    await user.keyboard("http{Enter}");
    expect(editor.getState().workflow.edges.map((e) => `${e.from}>${e.to}`)).toContain("http_request>urgent");

    focus("Chat message");
    await user.keyboard("{ContextMenu}");
    await choose("Disconnect from HTTP Request");
    expect(editor.getState().workflow.edges).toHaveLength(2);

    focus("Chat message");
    await user.keyboard("{F2}");
    const input = screen.getByRole("textbox", { name: "Step name" });
    expect(input).toHaveFocus();
    // Single-key shortcuts are off while typing.
    await user.keyboard("d{Delete}{Enter}");
    expect(editor.getState().workflow.nodes[0]).toMatchObject({ id: "chat", name: "d" });
    expect(editor.getState().workflow.nodes[0]!.disabled).toBeUndefined();
    await waitFor(() => expect(document.activeElement).toHaveAttribute("data-id", "chat"));
  });

  it("keeps focus on the copy made from the menu", async () => {
    const { editor, user } = open();
    focus("Create ticket");
    await user.keyboard("{ContextMenu}");
    const item = await screen.findByRole("menuitem", { name: "Duplicate" });
    act(() => item.focus());
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("menu")).not.toBeInTheDocument());
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(document.activeElement).toHaveAttribute("data-id", "ticket_2");
    expect(editor.getState().selection.nodes).toEqual(["ticket_2"]);
  });

  it("copies and pastes steps as JSON", () => {
    const { editor } = open();
    const clipboard = new Map<string, string>();
    const clipboardData = {
      setData: (type: string, value: string) => clipboard.set(type, value),
      getData: (type: string) => clipboard.get(type) ?? "",
    };
    act(() => editor.select(["ticket"]));
    fireEvent.copy(document.body, { clipboardData });
    expect(JSON.parse(clipboard.get("text/plain")!).nodes[0].id).toBe("ticket");
    fireEvent.paste(document.body, { clipboardData });
    expect(ids(editor)).toContain("ticket_2");
  });

  it("says how to copy when the page has no clipboard, as over plain HTTP", async () => {
    const { user } = open();
    vi.spyOn(navigator, "clipboard", "get").mockReturnValue(undefined as unknown as Clipboard);
    focus("Create ticket");
    await user.keyboard("{ContextMenu}");
    const item = await screen.findByRole("menuitem", { name: "Copy" });
    act(() => item.focus());
    await user.keyboard("{Enter}");
    await waitFor(() => expect(announced()).toBe("Copying was blocked. Press Ctrl+C instead."));
    vi.restoreAllMocks();
  });

  it("leaves other fields alone", async () => {
    const { editor, user, view } = open();
    act(() => editor.select(["ticket"]));
    view.rerender(
      <>
        <input aria-label="Elsewhere" />
        <WorkflowCanvas editor={editor} />
      </>,
    );
    await user.type(screen.getByRole("textbox", { name: "Elsewhere" }), "d{Delete}");
    expect(ids(editor)).toHaveLength(3);
  });
});

describe("canvas", () => {
  it("allows no changes when read-only", async () => {
    const { editor, user } = open({ readOnly: true });
    const before = editor.getState().workflow;
    focus("Chat message");
    await user.keyboard("d{Delete}{ArrowDown}{Control>}k{/Control}{Control>}d{/Control}");
    expect(editor.getState().workflow).toBe(before);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add step" })).not.toBeInTheDocument();
  });

  it("focuses a step for a problem list", async () => {
    const ref = createRef<CanvasHandle>();
    const { editor } = open({ ref });
    act(() => ref.current!.focusStep("ticket"));
    expect(editor.getState().selection.nodes).toEqual(["ticket"]);
    expect(document.activeElement).toBe(step("Create ticket"));
  });

  // Frame times are measured in a browser; see WorkflowCanvas. This guards what
  // they rest on: moving one of 200 steps renders only that one again.
  it("keeps the 199 other steps as they are when one of 200 moves", () => {
    const [first] = workflows[0]!.draft.nodes;
    const editor = createEditorStore(
      {
        ...workflows[0]!.draft,
        nodes: Array.from({ length: 200 }, (_, i) => ({ ...first!, id: `s${i}`, position: { x: i * 260, y: 0 } })),
        edges: [],
      },
      nodeTypes,
    );
    const before = toFlowNodes(editor.getState(), [], null, []);
    editor.moveNodes(new Map([["s7", { x: 0, y: 200 }]]));
    const after = new Set(toFlowNodes(editor.getState(), [], null, before));
    expect(before.filter((n) => !after.has(n)).map((n) => n.id)).toEqual(["s7"]);
  });

  it("has no accessibility violations, with and without its dialogs", async () => {
    const { editor, user } = open();
    const check = async () => {
      const result = await axe.run(document.body, { rules: { "color-contrast": { enabled: false }, region: { enabled: false } } });
      expect(result.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
    };
    act(() => editor.select(["urgent"]));
    await check();
    focus("Chat message");
    await user.keyboard("{ContextMenu}");
    await screen.findByRole("menu");
    await check();
    await user.keyboard("{Escape}{Control>}k{/Control}");
    await screen.findByRole("dialog");
    await check();
  });
});

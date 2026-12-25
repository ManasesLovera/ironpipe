import "@/components/app/test-env";

import { fireEvent, render, screen, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Item, PortMap } from "@/lib/api";

import { jsonRows, schemaRows } from "./data";
import { DataViewer } from "./DataViewer";

// jsdom has no layout; give the scroll area a size so rows are drawn.
beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(560);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(800);
});
afterEach(() => vi.restoreAllMocks());

const many: PortMap = { main: Array.from({ length: 10_000 }, (_, i) => ({ json: { id: i, name: `item-${i}` } })) };
const view = (name: string) => screen.getByRole("button", { name });

describe("data viewer", () => {
  it("draws only the rows on screen for 10,000 items, in every view", async () => {
    const user = userEvent.setup();
    const { container } = render(<DataViewer label="Output" data={many} />);
    const elements = () => container.querySelectorAll("*").length;
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
    expect(elements()).toBeLessThan(500);

    await user.click(view("Table"));
    const table = screen.getByRole("table", { name: "Output table" });
    expect(table).toHaveAttribute("aria-rowcount", "10001");
    expect(within(table).getAllByRole("row").length).toBeGreaterThan(1);
    expect(within(table).getAllByRole("row").length).toBeLessThan(50);

    await user.click(view("JSON"));
    expect(screen.getByText("[")).toBeInTheDocument();
    expect(elements()).toBeLessThan(500);

    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "item-9999" } });
    expect(await screen.findByText("1 of 10000 items")).toBeInTheDocument();
    expect(screen.getByText('"name": "item-9999"')).toBeInTheDocument();
  });

  it("switches ports and copies what is shown", async () => {
    const user = userEvent.setup();
    render(<DataViewer label="Output" data={{ true: [{ json: { a: 1 } }], false: [{ json: { b: 2 } }, { json: { b: 3 } }] }} />);
    await user.click(screen.getByRole("tab", { name: "false (2)" }));
    await user.click(view("Copy output"));
    expect(await navigator.clipboard.readText()).toBe(JSON.stringify([{ b: 2 }, { b: 3 }], null, 2));
    expect(screen.getByRole("status")).toHaveTextContent("Copied 2 items.");
  });

  it("says when there is no data", () => {
    render(<DataViewer label="Input" data={null} />);
    expect(screen.getByText(/No input data yet/)).toBeInTheDocument();
  });

  it("merges the fields of all items into a schema and searches it", () => {
    const items: Item[] = [{ json: { user: { name: "Ada" }, tags: ["x"] } }, { json: { user: { age: 3 }, tags: 1 } }];
    expect(schemaRows(items, "").map((r) => [r.path.join("."), r.types])).toEqual([
      ["user", "object"], ["user.name", "text"], ["user.age", "number"], ["tags", "list or number"], ["tags.0", "text"],
    ]);
    expect(schemaRows(items, "age").map((r) => r.name)).toEqual(["user", "age"]);
  });

  it("starts large lists closed and opens them on request", () => {
    const items = [{ big: Array.from({ length: 50 }, (_, i) => i) }];
    const closed = jsonRows(items, new Set(), false);
    expect(closed.map((r) => r.text)).toContain('"big": [ 50 items ]');
    const id = closed.find((r) => r.open === false)!.id;
    expect(jsonRows(items, new Set([id]), false)).toHaveLength(closed.length + 51);
  });
});

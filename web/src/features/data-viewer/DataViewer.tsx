import { ChevronDownIcon, ChevronRightIcon, CopyIcon, PlusIcon } from "lucide-react";
import { useDeferredValue, useMemo, useState } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import type { Item, PortMap } from "@/lib/api";

import { columnsOf, filterItems, jsonRows, preview, schemaRows, type Path } from "./data";
import { ROW_HEIGHT, VirtualList } from "./VirtualList";

/** Drag type of a schema field: its JSON path, such as `["user","name"]`. */
export const PATH_MIME = "application/x-ironpipe-path";

type View = "schema" | "table" | "json";
const VIEWS: { value: View; label: string }[] = [
  { value: "schema", label: "Schema" },
  { value: "table", label: "Table" },
  { value: "json", label: "JSON" },
];

function Schema({ label, items, query, onPick }: { label: string; items: Item[]; query: string; onPick?: (path: Path) => void }) {
  const rows = useMemo(() => schemaRows(items, query), [items, query]);
  if (!rows.length) return <p className="p-4 text-muted-foreground">No fields match.</p>;
  return (
    <VirtualList
      aria-label={`${label} schema`}
      role="list"
      count={rows.length}
      row={(i) => {
        const row = rows[i]!;
        return (
          <div
            role="listitem"
            aria-level={row.depth + 1}
            aria-posinset={i + 1}
            aria-setsize={rows.length}
            draggable
            onDragStart={(e) => e.dataTransfer?.setData(PATH_MIME, JSON.stringify(row.path))}
            className="flex h-full items-center gap-2 pr-2 whitespace-nowrap"
            style={{ paddingLeft: 8 + row.depth * 16 }}
          >
            <span className="font-mono text-sm font-medium">{row.name}</span>
            <span className="rounded-sm bg-hover px-1 text-xs text-muted-foreground">{row.types}</span>
            {onPick && (
              <Button variant="ghost" size="icon-xs" aria-label={`Insert ${row.path.join(".")}`} onClick={() => onPick(row.path)}>
                <PlusIcon aria-hidden />
              </Button>
            )}
            <span className="text-sm text-muted-foreground">{row.sample}</span>
          </div>
        );
      }}
    />
  );
}

const COLUMN = 180;
const NUMBER_COLUMN = 64;

function TableView({ label, items }: { label: string; items: Item[] }) {
  const columns = useMemo(() => columnsOf(items), [items]);
  const cell = "shrink-0 truncate px-2";
  return (
    <VirtualList
      aria-label={`${label} table`}
      role="table"
      aria-rowcount={items.length + 1}
      width={NUMBER_COLUMN + columns.length * COLUMN}
      count={items.length}
      header={
        <div role="row" aria-rowindex={1} className="sticky top-0 z-10 flex items-center border-b bg-panel text-xs font-medium" style={{ height: ROW_HEIGHT }}>
          <span role="columnheader" className={cell} style={{ width: NUMBER_COLUMN }}>#</span>
          {columns.map((column) => (
            <span key={column} role="columnheader" title={column} className={cell} style={{ width: COLUMN }}>{column}</span>
          ))}
        </div>
      }
      row={(i) => (
        <div role="row" aria-rowindex={i + 2} className="flex h-full items-center border-b text-sm">
          <span role="cell" className={`${cell} text-muted-foreground tabular-nums`} style={{ width: NUMBER_COLUMN }}>{i + 1}</span>
          {columns.map((column) => {
            const value = Object.hasOwn(items[i]!.json, column) ? preview(items[i]!.json[column]) : "";
            return (
              <span key={column} role="cell" title={value} className={cell} style={{ width: COLUMN }}>{value}</span>
            );
          })}
        </div>
      )}
    />
  );
}

function JsonView({ label, items, searching }: { label: string; items: Item[]; searching: boolean }) {
  const [toggled, setToggled] = useState<ReadonlySet<string>>(new Set());
  const rows = useMemo(() => jsonRows(items.map((item) => item.json), toggled, searching), [items, toggled, searching]);
  const toggle = (id: string) =>
    setToggled((old) => {
      const next = new Set(old);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  return (
    <VirtualList
      aria-label={`${label} JSON`}
      role="group"
      count={rows.length}
      row={(i) => {
        const row = rows[i]!;
        const Chevron = row.open ? ChevronDownIcon : ChevronRightIcon;
        return (
          <div className="flex h-full items-center pr-2 font-mono text-sm whitespace-pre" style={{ paddingLeft: 8 + row.depth * 16 }}>
            {row.open === undefined ? (
              <span className="w-6 shrink-0" />
            ) : (
              <button
                type="button"
                className="flex size-6 shrink-0 items-center justify-center rounded-sm hover:bg-hover"
                aria-expanded={row.open}
                aria-label={`${row.open ? "Collapse" : "Expand"} ${row.text}`}
                onClick={() => toggle(row.id)}
              >
                <Chevron aria-hidden className="size-3.5" />
              </button>
            )}
            <span>{row.text}</span>
          </div>
        );
      }}
    />
  );
}

/** A step's input or output as a schema, a table, or JSON. */
export function DataViewer({ label, data, onPick }: {
  /** "Input" or "Output". */
  label: string;
  data: PortMap | null | undefined;
  /** Adds a keyboard way to insert a field, next to dragging it. */
  onPick?: (path: Path) => void;
}) {
  const [view, setView] = useState<View>("schema");
  const [chosenPort, setPort] = useState<string>();
  const [search, setSearch] = useState("");
  const [copied, setCopied] = useState("");
  const query = useDeferredValue(search.trim());

  const ports = Object.keys(data ?? {});
  const port = chosenPort && ports.includes(chosenPort) ? chosenPort : ports[0];
  const items = useMemo(() => (data && port ? data[port]! : []), [data, port]);
  // The schema view searches field names and samples itself.
  const found = useMemo(() => (view === "schema" ? items : filterItems(items, query)), [items, query, view]);

  if (!data || !port) {
    return <p className="p-4 text-muted-foreground">No {label.toLowerCase()} data yet. Test the step to see it.</p>;
  }

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(JSON.stringify(found.map((item) => item.json), null, 2));
      setCopied(`Copied ${found.length} items.`);
    } catch {
      setCopied("The browser did not allow copying.");
    }
  };

  const body = !items.length ? (
    <p className="p-4 text-muted-foreground">This output has no items.</p>
  ) : view === "schema" ? (
    <Schema label={label} items={items} query={query} onPick={onPick} />
  ) : !found.length ? (
    <p className="p-4 text-muted-foreground">No items match.</p>
  ) : view === "table" ? (
    <TableView label={label} items={found} />
  ) : (
    <JsonView key={port} label={label} items={found} searching={query !== ""} />
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {ports.length > 1 && (
        <Tabs value={port} onValueChange={setPort} className="gap-0 px-2 pt-2">
          <TabsList aria-label={`${label} ports`} className="max-w-full justify-start overflow-x-auto">
            {ports.map((name) => (
              <TabsTrigger key={name} value={name}>
                {name} ({data[name]!.length})
              </TabsTrigger>
            ))}
          </TabsList>
          {/* Gives each tab's aria-controls a target; the content is drawn below. */}
          {ports.map((name) => (
            <TabsContent key={name} value={name} forceMount className="sr-only" />
          ))}
        </Tabs>
      )}
      <div className="flex flex-wrap items-center gap-2 p-2">
        <div role="group" aria-label={`${label} view`} className="flex gap-1">
          {VIEWS.map((option) => (
            <Button
              key={option.value}
              size="sm"
              variant={view === option.value ? "outline" : "ghost"}
              aria-pressed={view === option.value}
              onClick={() => setView(option.value)}
            >
              {option.label}
            </Button>
          ))}
        </div>
        <Input type="search" aria-label={`Search ${label.toLowerCase()}`} placeholder="Search" className="min-w-24 flex-1" value={search} onChange={(e) => setSearch(e.currentTarget.value)} />
        <Button variant="ghost" size="icon" aria-label={`Copy ${label.toLowerCase()}`} title="Copy as JSON" onClick={() => void copy()}>
          <CopyIcon aria-hidden />
        </Button>
      </div>
      <p className="flex justify-between gap-2 border-b px-2 pb-1 text-xs text-muted-foreground tabular-nums">
        <span>{found.length === items.length ? `${items.length} items` : `${found.length} of ${items.length} items`}</span>
        <span role="status">{copied}</span>
      </p>
      {body}
    </div>
  );
}

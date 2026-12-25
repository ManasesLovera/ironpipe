import { Handle, Position, useViewportStore, type Node, type NodeProps } from "@xyflow/react";
import { EllipsisIcon } from "lucide-react";
import { createElement, memo, useContext, useEffect, useRef } from "react";

import { StatusLabel, type Status } from "@/components/ui/status-label";
import { NODE_WIDTH, portLabel } from "@/features/editor-state";
import { cn } from "@/lib/utils";

import { CanvasContext } from "./context";
import { stepIcon } from "./icons";

export type StepData = {
  name: string;
  icon: string | undefined;
  trigger: boolean;
  status: Status;
  disabled: boolean;
  problems: string;
  height: number;
  inputs: readonly string[];
  outputs: readonly string[];
  /** Outputs with a connection, which labels their branch. */
  wired: readonly string[];
  editing: boolean;
};
export type StepFlowNode = Node<StepData, "step">;

/** Below this zoom, a step shows only its icon and status. */
export const COMPACT_ZOOM = 0.5;

const BORDERS: Partial<Record<Status, string>> = {
  running: "border-running",
  failed: "border-failed",
  waiting: "border-waiting",
};

const portTop = (index: number, count: number) => `${((index + 1) / (count + 1)) * 100}%`;

function NameInput({ name, onEnd }: { name: string; onEnd: (name: string | null) => void }) {
  const inputRef = useRef<HTMLInputElement>(null);
  const done = useRef(false);
  useEffect(() => {
    inputRef.current?.focus();
  }, []);
  const end = (value: string | null) => {
    if (done.current) return;
    done.current = true;
    onEnd(value);
  };
  return (
    <input
      ref={inputRef}
      aria-label="Step name"
      autoFocus
      defaultValue={name}
      className="nodrag nopan h-6 w-full rounded-sm border border-input bg-card px-1 text-base font-semibold"
      onFocus={(event) => event.currentTarget.select()}
      onBlur={(event) => end(event.currentTarget.value)}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.key === "Enter") end(event.currentTarget.value);
        if (event.key === "Escape") end(null);
      }}
    />
  );
}

export const StepNode = memo(function StepNode({ id, data, selected }: NodeProps<StepFlowNode>) {
  const { readOnly, actions } = useContext(CanvasContext)!;
  const compact = useViewportStore((state) => state.transform[2] < COMPACT_ZOOM);

  return (
    <div
      data-card
      data-status={data.status}
      title={data.problems || undefined}
      style={{ width: NODE_WIDTH, minHeight: data.height }}
      className={cn(
        "group flex items-center gap-2.5 rounded-lg border bg-card px-3 py-2.5 text-card-foreground shadow-(--shadow-node)",
        data.trigger && "rounded-l-full pl-4",
        BORDERS[data.status],
        data.disabled && "border-dashed border-edge text-muted-foreground",
        selected && "outline-2 outline-offset-2 outline-ring",
      )}
    >
      {data.inputs.map((input, i) => (
        <Handle
          key={input}
          id={input}
          type="target"
          position={Position.Left}
          isConnectable={!readOnly}
          style={{ top: portTop(i, data.inputs.length) }}
        >
          {data.inputs.length > 1 && !compact && (
            <span className="pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 text-xs text-muted-foreground">
              {portLabel(input)}
            </span>
          )}
        </Handle>
      ))}
      <span className="grid size-8 shrink-0 place-items-center rounded-sm bg-muted">
        {createElement(stepIcon(data.icon), { "aria-hidden": true, className: "size-4.5" })}
      </span>
      {compact ? (
        <StatusLabel status={data.status} className="gap-2 text-xl [&_svg]:size-6" />
      ) : (
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          {data.editing ? (
            <NameInput name={data.name} onEnd={(name) => actions.endRename(id, name)} />
          ) : (
            <span
              className="line-clamp-2 font-semibold leading-tight break-words"
              onDblClick={readOnly ? undefined : () => actions.rename(id)}
            >
              {data.name}
            </span>
          )}
          <StatusLabel status={data.status} />
        </span>
      )}
      {!compact && (
        <button
          type="button"
          aria-label={`Actions for ${data.name}`}
          // Tab goes from step to step; keys open the menu with Shift+F10.
          tabIndex={-1}
          className={cn(
            "nodrag nopan absolute top-0.5 right-0.5 grid size-6 place-items-center rounded-sm opacity-0 group-hover:opacity-100 hover:bg-muted focus-visible:opacity-100",
            selected && "opacity-100",
          )}
          onClick={(event) => {
            event.stopPropagation();
            actions.openMenu(id);
          }}
        >
          <EllipsisIcon aria-hidden className="size-4" />
        </button>
      )}
      {data.outputs.map((output, i) => (
        <Handle
          key={output}
          id={output}
          type="source"
          position={Position.Right}
          isConnectable={!readOnly}
          className={output === "error" ? "border-failed!" : undefined}
          style={{ top: portTop(i, data.outputs.length) }}
        >
          {portLabel(output) && !data.wired.includes(output) && !compact && (
            <span className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-xs whitespace-nowrap text-muted-foreground">
              {portLabel(output)}
            </span>
          )}
        </Handle>
      ))}
    </div>
  );
});

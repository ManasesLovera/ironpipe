import { BaseEdge, EdgeLabelRenderer, getBezierPath, type Edge, type EdgeProps } from "@xyflow/react";
import { PlusIcon, XIcon } from "lucide-react";
import { memo, useContext, useEffect, useRef, useState } from "react";

import type { EdgeRef } from "@/features/editor-state";
import { cn } from "@/lib/utils";

import { CanvasContext } from "./context";

export type StepEdgeData = {
  edge: EdgeRef;
  label: string | undefined;
  /** Items that took this path in the run shown, if any. */
  count: number | undefined;
  names: string;
};
export type StepFlowEdge = Edge<StepEdgeData, "step">;

export const StepEdge = memo(function StepEdge(props: EdgeProps<StepFlowEdge>) {
  const { readOnly, actions } = useContext(CanvasContext)!;
  const [hovered, setHovered] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current ?? undefined), []);
  const [path, x, y] = getBezierPath(props);
  const { edge, label, count, names } = props.data!;
  const taken = !!count;
  const failed = edge.output === "error";
  const text = [label, taken ? `${count} ${count === 1 ? "item" : "items"}` : null].filter(Boolean).join(" · ");
  const tools = !readOnly && (hovered || props.selected);
  // The buttons sit off the path, so leaving it waits for the pointer to arrive.
  const hover = {
    onMouseEnter: () => {
      clearTimeout(timer.current ?? undefined);
      setHovered(true);
    },
    onMouseLeave: () => {
      timer.current = setTimeout(() => setHovered(false), 200);
    },
  };

  return (
    <g {...hover}>
      <BaseEdge
        id={props.id}
        path={path}
        interactionWidth={24}
        data-taken={taken || undefined}
        style={{
          stroke: failed ? "var(--status-failed)" : taken || props.selected ? "var(--foreground)" : "var(--edge)",
          strokeWidth: taken ? 2.5 : props.selected ? 2 : 1.5,
          strokeDasharray: failed ? "6 4" : undefined,
        }}
      />
      <EdgeLabelRenderer>
        <div
          className="nodrag nopan absolute flex flex-col items-center gap-1"
          style={{ transform: `translate(-50%, -50%) translate(${x}px, ${y}px)`, pointerEvents: "all" }}
          {...hover}
        >
          {text && (
            <span
              className={cn(
                "rounded-sm border bg-background px-1 text-xs whitespace-nowrap tabular-nums",
                failed ? "text-failed" : taken ? "text-foreground" : "text-muted-foreground",
              )}
            >
              {text}
            </span>
          )}
          {tools && (
            <span className="flex gap-1">
              {[
                { Icon: PlusIcon, name: `Insert a step between ${names}`, run: actions.insertOnEdge },
                { Icon: XIcon, name: `Delete the connection between ${names}`, run: actions.removeEdge },
              ].map(({ Icon, name, run }) => (
                <button
                  key={name}
                  type="button"
                  aria-label={name}
                  title={name}
                  className="grid size-6 place-items-center rounded-sm border border-input bg-card hover:bg-muted"
                  onClick={() => run(edge)}
                >
                  <Icon aria-hidden className="size-3.5" />
                </button>
              ))}
            </span>
          )}
        </div>
      </EdgeLabelRenderer>
    </g>
  );
});

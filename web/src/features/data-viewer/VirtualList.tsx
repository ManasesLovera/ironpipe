import { useVirtualizer } from "@tanstack/react-virtual";
import { useRef, type HTMLAttributes, type ReactNode } from "react";

export const ROW_HEIGHT = 28;

/**
 * A scroll area that only draws the rows on screen. Rows have one fixed height, so
 * nothing is measured. `header` stays on top and scrolls sideways with the rows.
 */
export function VirtualList({ count, row, header, width, ...props }: {
  count: number;
  row: (index: number) => ReactNode;
  header?: ReactNode;
  /** Width of the content; without it, the widest drawn row decides. */
  width?: number;
  role: HTMLAttributes<HTMLDivElement>["role"];
  "aria-label": string;
  "aria-rowcount"?: number;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  // The library returns functions React Compiler can't memoize; no compiler is used here.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count,
    getScrollElement: () => scroller.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 10,
    useFlushSync: false,
  });
  return (
    // The height limit keeps the list virtual when the parent has no height of its own.
    <div ref={scroller} tabIndex={0} className="max-h-[75dvh] min-h-48 flex-1 basis-0 overflow-auto" role={props.role} aria-label={props["aria-label"]} aria-rowcount={props["aria-rowcount"]}>
      <div role="presentation" style={{ minWidth: width }} className={width ? undefined : "w-max min-w-full"}>
        {header}
        <div role="presentation" className="relative" style={{ height: virtualizer.getTotalSize() }}>
          {virtualizer.getVirtualItems().map((item) => (
            <div role="presentation" key={item.key} className="absolute top-0 left-0 w-full" style={{ height: ROW_HEIGHT, transform: `translateY(${item.start}px)` }}>
              {row(item.index)}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

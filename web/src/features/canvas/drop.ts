/**
 * What a dragged connection was released over. React Flow draws steps and
 * connections inside its pane, so only the pane itself counts as empty canvas.
 */
export function dropTarget(under: Element | null | undefined): { node: string } | "canvas" | null {
  const node = under?.closest(".react-flow__node")?.getAttribute("data-id");
  if (node) return { node };
  if (under?.closest(".react-flow__edge, .react-flow__edgelabel-renderer, .react-flow__panel")) return null;
  return under?.closest(".react-flow__pane") ? "canvas" : null;
}

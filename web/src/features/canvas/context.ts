import { createContext } from "react";

import type { EdgeRef } from "@/features/editor-state";

/** What steps and connections can ask of the canvas. Stable, so they stay memoized. */
export interface CanvasActions {
  openMenu: (nodeId: string) => void;
  rename: (nodeId: string) => void;
  endRename: (nodeId: string, name: string | null) => void;
  insertOnEdge: (edge: EdgeRef) => void;
  removeEdge: (edge: EdgeRef) => void;
}

export const CanvasContext = createContext<{ readOnly: boolean; actions: CanvasActions } | null>(null);

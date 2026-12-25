import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";

export interface KeyActions {
  onKeyDown: (event: KeyboardEvent, nodeId: string | null) => void;
  /** Returns the steps to put on the clipboard, or null to leave it alone. */
  onCopy: () => string | null;
  /** Returns whether the text was used. */
  onPaste: (text: string) => boolean;
}

const TYPING = "input, textarea, select, [contenteditable]:not([contenteditable=false])";
const OVERLAY = "[role=dialog], [role=alertdialog], [role=menu]";

/**
 * Shortcuts work while focus is in the canvas or nowhere, so they stay out of
 * the way of the rest of the editor. Ctrl+K works from anywhere but an overlay.
 */
export function useCanvasKeys(root: RefObject<HTMLElement | null>, actions: KeyActions) {
  const actionsRef = useRef(actions);
  useLayoutEffect(() => {
    actionsRef.current = actions;
  });

  useEffect(() => {
    const target = (event: Event) => (event.target instanceof Element ? event.target : document.body);
    const inCanvas = (element: Element) => element === document.body || !!root.current?.contains(element);
    const free = (element: Element) => inCanvas(element) && !element.closest(`${TYPING}, ${OVERLAY}`);

    const keyDown = (event: KeyboardEvent) => {
      const element = target(event);
      if (event.defaultPrevented || element.closest(OVERLAY)) return;
      const addStep = (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k";
      if (!addStep && !free(element)) return;
      actionsRef.current.onKeyDown(event, element.closest(".react-flow__node")?.getAttribute("data-id") ?? null);
    };

    const clipboard = (event: ClipboardEvent) => {
      // Selected page text is copied as usual.
      if (!free(target(event)) || !event.clipboardData) return;
      if (event.type === "paste") {
        if (actionsRef.current.onPaste(event.clipboardData.getData("text/plain"))) event.preventDefault();
      } else if (document.getSelection()?.isCollapsed !== false) {
        const text = actionsRef.current.onCopy();
        if (text === null) return;
        event.clipboardData.setData("text/plain", text);
        event.preventDefault();
      }
    };

    // Capture runs before the app's Ctrl+K menu, which skips handled events.
    document.addEventListener("keydown", keyDown, true);
    document.addEventListener("copy", clipboard);
    document.addEventListener("paste", clipboard);
    return () => {
      document.removeEventListener("keydown", keyDown, true);
      document.removeEventListener("copy", clipboard);
      document.removeEventListener("paste", clipboard);
    };
  }, [root]);
}

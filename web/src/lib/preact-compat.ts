import * as preactCompat from "preact/compat";

let nextId = 0;

/**
 * Preact 10 can produce colliding `useId()` values across portals (`createPortal`)
 * and the main tree, which breaks `aria-labelledby` on portaled Radix items such
 * as Select options. Use a monotonic per-instance ID so every DOM ID is unique.
 */
export function useId(): string {
  const ref = preactCompat.useRef<string | null>(null);
  if (ref.current === null) ref.current = `ip-${++nextId}`;
  return ref.current;
}

// @ts-expect-error -- preact/compat types use `export =`, while the runtime module is ESM.
export * from "preact/compat";

const compat = { ...preactCompat, useId };
export default compat;

import type { LucideIcon } from "lucide-react";
import { useEffect } from "react";

import { createStore } from "@/lib/store";

export interface Command {
  /** Unique across the app. */
  id: string;
  label: string;
  /** Heading the command is listed under. */
  group: string;
  icon?: LucideIcon;
  /** Extra words that find this command. */
  keywords?: string[];
  run: () => void;
}

const registry = createStore<readonly (readonly Command[])[]>([]);

/** Adds commands to the command menu; returns a function that removes them. */
export function registerCommands(commands: readonly Command[]) {
  registry.set([...registry.get(), commands]);
  return () => registry.set(registry.get().filter((entry) => entry !== commands));
}

/**
 * Offers commands while the calling screen is mounted. Memoize the array, or it
 * is registered again on every render.
 *
 * The menu opens with Ctrl+K. A screen that needs that shortcut for itself (the
 * editor's add-step menu) handles it on `document` or below and calls
 * `preventDefault()`.
 */
export function useCommands(commands: readonly Command[]) {
  useEffect(() => registerCommands(commands), [commands]);
}

export const useRegisteredCommands = () => registry.use().flat();

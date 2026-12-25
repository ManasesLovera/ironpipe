import type { StepStatus } from "@/lib/api/types";

/** One sentence for a batch of status changes, or null without any. */
export function describeChanges(changes: ReadonlyMap<string, StepStatus>, nameOf: (id: string) => string) {
  if (changes.size === 0) return null;
  if (changes.size <= 3) return [...changes].map(([id, status]) => `${nameOf(id)}: ${status}.`).join(" ");
  const counts = new Map<StepStatus, number>();
  for (const status of changes.values()) counts.set(status, (counts.get(status) ?? 0) + 1);
  return `${changes.size} steps changed: ${[...counts].map(([status, n]) => `${n} ${status}`).join(", ")}.`;
}

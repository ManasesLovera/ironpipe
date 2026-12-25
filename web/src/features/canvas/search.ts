import type { NodeDescriptor, NodeGroup } from "@/lib/api/types";

export const GROUPS: Record<NodeGroup, string> = { trigger: "Triggers", logic: "Logic", action: "Actions", ai: "AI" };

/** Lower is better; null does not match. */
function score(step: NodeDescriptor, query: string): number | null {
  const name = step.name.toLowerCase();
  if (name === query) return 0;
  if (name.startsWith(query)) return 1;
  if (name.split(/\s+/).some((word) => word.startsWith(query))) return 2;
  if (name.includes(query)) return 3;
  if (step.type.includes(query)) return 4;
  return step.description.toLowerCase().includes(query) ? 5 : null;
}

/** Matching steps by group, with the group holding the best match first. */
export function searchSteps(catalog: readonly NodeDescriptor[], search: string) {
  const query = search.trim().toLowerCase();
  const matches = catalog.flatMap((step) => {
    const rank = query ? score(step, query) : 0;
    return rank === null ? [] : [{ step, rank }];
  });
  return (Object.keys(GROUPS) as NodeGroup[])
    .map((group) => ({ group, found: matches.filter((m) => m.step.group === group).sort((a, b) => a.rank - b.rank) }))
    .filter(({ found }) => found.length > 0)
    .sort((a, b) => a.found[0]!.rank - b.found[0]!.rank)
    .map(({ group, found }) => ({ group, heading: GROUPS[group], steps: found.map((m) => m.step) }));
}

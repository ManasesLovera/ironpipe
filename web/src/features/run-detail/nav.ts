/** Router helpers that keep run filters in the URL. */
import type { useNavigate } from "@tanstack/react-router";

import { cleanSearch, listOnly, type RunFilters, type RunSearch } from "./lib";

export type Navigate = ReturnType<typeof useNavigate>;

/** Opens the global or per-workflow run list with the given filters. */
export function goToList(
  navigate: Navigate,
  search: RunSearch | RunFilters,
  workflowId?: string,
  replace = false,
) {
  const query = cleanSearch(search);
  if (workflowId) {
    void navigate({
      to: "/workflows/$workflowId/runs",
      params: { workflowId },
      search: query,
      replace,
    });
  } else {
    void navigate({ to: "/runs", search: query, replace });
  }
}

/** Opens a run, carrying the list's filters and origin so they survive back and refresh. */
export function goToRun(navigate: Navigate, runId: string, search: RunSearch, replace = false) {
  void navigate({
    to: "/runs/$runId",
    params: { runId },
    search: cleanSearch(search),
    replace,
  });
}

/** Returns from a run to the list it came from, with its filters. */
export function goBackFromRun(
  navigate: Navigate,
  search: RunSearch,
  workflowId: string | undefined,
  replace = false,
) {
  const filters = listOnly(search);
  if (search.from === "workflow" && workflowId) goToList(navigate, filters, workflowId, replace);
  else goToList(navigate, filters, undefined, replace);
}

/**
 * Search carried from a list row to its run: list filters plus where the list was.
 * Without `workflowId`, only filters remain.
 */
export function detailSearch(search: RunSearch | RunFilters, workflowId?: string): RunSearch {
  return { ...search, ...(workflowId ? { from: "workflow" as const } : {}) };
}

/** Link props for a run row from a global or per-workflow list. */
export function runLinkSearch(search: RunSearch, workflowId?: string): Record<string, string> {
  return cleanSearch(detailSearch(listOnly(search), workflowId));
}

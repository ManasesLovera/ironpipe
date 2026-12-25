import { useLocation } from "@tanstack/react-router";

import { RunDetailPage, RunListPage } from "@/features/run-detail";

function decodeSegment(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

/** Global runs, per-workflow runs, and one run, depending on the path. */
export function RunsPage() {
  const path = useLocation({ select: (location) => location.pathname });
  const pathname = path.length > 1 ? path.replace(/\/+$/, "") : path;
  const run = /^\/runs\/([^/]+)$/.exec(pathname);
  if (run) {
    const runId = decodeSegment(run[1]!);
    return <RunDetailPage key={runId} runId={runId} />;
  }
  const workflow = /^\/workflows\/([^/]+)\/runs$/.exec(pathname);
  if (workflow) {
    const workflowId = decodeSegment(workflow[1]!);
    return <RunListPage key={workflowId} workflowId={workflowId} />;
  }
  return <RunListPage />;
}

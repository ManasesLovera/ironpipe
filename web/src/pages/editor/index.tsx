import { useQuery } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";

import { QueryError } from "@/components/app/QueryError";
import { Loading } from "@/components/ui/spinner";
import { api } from "@/lib/api";

import { EditorWorkspace } from "./EditorWorkspace";

export function EditorPage() {
  const params = useParams({ strict: false }) as { workflowId?: string };
  if (!params.workflowId) return null;
  return <EditorRoute workflowId={params.workflowId} />;
}

function EditorRoute({ workflowId }: { workflowId: string }) {
  const detail = useQuery({
    queryKey: ["workflow", workflowId],
    queryFn: ({ signal }) => api.workflow(workflowId, signal),
    staleTime: Infinity,
    refetchOnWindowFocus: false,
  });
  const nodeTypes = useQuery({
    queryKey: ["node-types"],
    queryFn: ({ signal }) => api.nodeTypes(signal),
    staleTime: Infinity,
  });

  if (detail.error) {
    return (
      <div className="mx-auto max-w-lg py-12">
        <QueryError error={detail.error} onRetry={() => void detail.refetch()} />
      </div>
    );
  }
  if (nodeTypes.error) {
    return (
      <div className="mx-auto max-w-lg py-12">
        <QueryError error={nodeTypes.error} onRetry={() => void nodeTypes.refetch()} />
      </div>
    );
  }
  if (!detail.data || !nodeTypes.data) return <Loading label="Loading workflow" />;
  return <EditorWorkspace key={detail.data.id} detail={detail.data} catalog={nodeTypes.data} />;
}

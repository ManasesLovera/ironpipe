import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  CircleCheckIcon,
  CircleXIcon,
  KeyRoundIcon,
  PlusIcon,
} from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import { QueryError } from "@/components/app/QueryError";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { EmptyState } from "@/components/ui/empty-state";
import { PageHeader } from "@/components/ui/page-header";
import { Loading } from "@/components/ui/spinner";
import {
  EditCredentialForm,
  NewCredentialForm,
} from "@/features/credential-form";
import {
  api,
  ApiError,
  type Credential,
  type CredentialTest,
  type CredentialType,
} from "@/lib/api";
import { cn } from "@/lib/utils";

interface TestResult extends CredentialTest {
  credentialId: string;
  credentialName: string;
}

function typeLabel(types: CredentialType[] | undefined, type: string) {
  return types?.find((candidate) => candidate.type === type)?.name ?? type;
}

function storedFieldLabels(credential: Credential, types: CredentialType[] | undefined) {
  const definition = types?.find((candidate) => candidate.type === credential.type);
  if (credential.fields_set.length === 0) return "None";
  return credential.fields_set
    .map((key) => definition?.fields.find((field) => field.key === key)?.label ?? key)
    .join(", ");
}

export function CredentialsPage() {
  const queryClient = useQueryClient();
  const credentials = useQuery({
    queryKey: ["credentials"],
    queryFn: ({ signal }) => api.credentials(signal),
  });
  const types = useQuery({
    queryKey: ["credential-types"],
    queryFn: ({ signal }) => api.credentialTypes(signal),
  });
  const [createOpen, setCreateOpen] = useState(false);
  const [editTarget, setEditTarget] = useState<Credential | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<Credential | null>(null);
  const deleteId = deleteTarget?.id ?? "";
  // Usage can change after the list loaded, so read the credential again when the dialog opens.
  const deleteCredential = useQuery({
    queryKey: ["credential", deleteId],
    queryFn: ({ signal }) => api.credential(deleteId, signal),
    enabled: deleteTarget !== null,
    staleTime: 0,
    gcTime: 0,
  });
  const deleteView =
    deleteTarget && deleteCredential.data?.id === deleteTarget.id
      ? deleteCredential.data
      : deleteTarget;
  const [testingId, setTestingId] = useState<string | null>(null);
  const [testResult, setTestResult] = useState<TestResult | null>(null);

  async function testConnection(credential: Credential) {
    setTestingId(credential.id);
    setTestResult(null);
    try {
      const result = await api.testCredential(credential.id);
      setTestResult({
        ...result,
        credentialId: credential.id,
        credentialName: credential.name,
      });
    } catch (cause) {
      setTestResult({
        ok: false,
        message:
          cause instanceof Error
            ? cause.message
            : "The connection test did not finish. Try again.",
        credentialId: credential.id,
        credentialName: credential.name,
      });
    } finally {
      setTestingId(null);
    }
  }

  const rows = credentials.data ?? [];

  return (
    <div className="mx-auto max-w-6xl px-4 py-8">
      <PageHeader
        title="Credentials"
        description="Secrets that workflows use to sign in to other services. Stored values are never shown again."
        actions={
          <Button onClick={() => setCreateOpen(true)}>
            <PlusIcon aria-hidden />
            New credential
          </Button>
        }
      />

      {testResult && (
        <div
          role="status"
          className={cn(
            "mb-4 flex items-start gap-2 rounded-md border bg-panel px-3 py-2 text-sm",
            testResult.ok ? "border-success/40" : "border-failed/40",
          )}
        >
          {testResult.ok ? (
            <CircleCheckIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-success" />
          ) : (
            <CircleXIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-failed" />
          )}
          <p>
            <span className="font-medium">
              Connection test {testResult.ok ? "passed" : "failed"} for{" "}
              {testResult.credentialName}.
            </span>{" "}
            <span className="text-muted-foreground">{testResult.message}</span>
          </p>
        </div>
      )}

      {credentials.error ? (
        <div className="rounded-lg border bg-panel">
          <QueryError
            error={credentials.error}
            onRetry={() => void credentials.refetch()}
          />
        </div>
      ) : credentials.isLoading ? (
        <div className="rounded-lg border bg-panel">
          <Loading />
        </div>
      ) : rows.length === 0 ? (
        <div className="rounded-lg border bg-panel">
          <EmptyState
            icon={KeyRoundIcon}
            title="No credentials yet"
            description="Add a credential so workflows can sign in to other services."
            action={
              <Button variant="outline" onClick={() => setCreateOpen(true)}>
                New credential
              </Button>
            }
          />
        </div>
      ) : (
        <ul aria-label="Credentials" className="divide-y rounded-lg border bg-panel">
          {rows.map((row) => {
            const testable =
              types.data?.find((candidate) => candidate.type === row.type)?.testable ??
              false;
            return (
              <li
                key={row.id}
                className="flex flex-col gap-3 p-3 sm:p-4 lg:flex-row lg:items-center lg:justify-between lg:gap-6"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-medium break-words">{row.name}</span>
                    <Badge variant="outline">{typeLabel(types.data, row.type)}</Badge>
                  </div>
                  <div className="mt-2 flex flex-col gap-1 text-xs text-muted-foreground sm:flex-row sm:flex-wrap sm:gap-x-5">
                    <span>
                      <span>Stored: </span>
                      <span>{storedFieldLabels(row, types.data)}</span>
                    </span>
                    <span className="break-words">
                      <span>Used by: </span>
                      {row.used_by.length === 0 ? (
                        <span>Not used</span>
                      ) : (
                        row.used_by.map((workflow, index) => (
                          <span key={workflow.id}>
                            {index > 0 && ", "}
                            <Link
                              to="/workflows/$workflowId"
                              params={{ workflowId: workflow.id }}
                              className="underline-offset-2 hover:underline"
                            >
                              {workflow.name}
                            </Link>
                          </span>
                        ))
                      )}
                    </span>
                  </div>
                </div>
                <div className="flex shrink-0 flex-wrap items-center gap-1 self-start lg:self-auto">
                  {testable && (
                    <Button
                      variant="ghost"
                      size="sm"
                      loading={testingId === row.id}
                      disabled={testingId !== null && testingId !== row.id}
                      onClick={() => void testConnection(row)}
                      aria-label={`Test connection for ${row.name}`}
                    >
                      Test
                    </Button>
                  )}
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setEditTarget(row)}
                    aria-label={`Edit ${row.name}`}
                  >
                    Edit
                  </Button>
                  <Button
                    variant="destructive"
                    size="sm"
                    onClick={() => setDeleteTarget(row)}
                    aria-label={`Delete ${row.name}`}
                  >
                    Delete
                  </Button>
                </div>
              </li>
            );
          })}
        </ul>
      )}

      <Dialog open={createOpen} onOpenChange={setCreateOpen}>
        <DialogContent>
          <DialogTitle>New credential</DialogTitle>
          <DialogDescription>
            Secrets are stored encrypted and never shown again.
          </DialogDescription>
          {createOpen && (
            <NewCredentialForm
              onCancel={() => setCreateOpen(false)}
              onCreated={(credential) => {
                setCreateOpen(false);
                toast.success(`Created ${credential.name}`);
              }}
            />
          )}
        </DialogContent>
      </Dialog>

      <Dialog
        open={editTarget !== null}
        onOpenChange={(open) => {
          if (!open) setEditTarget(null);
        }}
      >
        <DialogContent>
          <DialogTitle>Edit {editTarget?.name}</DialogTitle>
          <DialogDescription>
            Stored values stay private. Enter only the fields you want to replace.
          </DialogDescription>
          {editTarget && (
            <EditCredentialForm
              credential={editTarget}
              onCancel={() => setEditTarget(null)}
              onSaved={(credential) => {
                setEditTarget(null);
                toast.success(`Saved ${credential.name}`);
              }}
            />
          )}
        </DialogContent>
      </Dialog>

      <ConfirmDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) setDeleteTarget(null);
        }}
        title={`Delete ${deleteView?.name ?? "credential"}?`}
        description={
          deleteView && deleteView.used_by.length > 0
            ? `Used by ${deleteView.used_by.map((workflow) => workflow.name).join(", ")}. Those workflows will fail when they run until you choose another credential.`
            : "Its stored secret is erased. This cannot be undone."
        }
        confirmLabel="Delete credential"
        destructive
        onConfirm={async () => {
          if (!deleteTarget || !deleteView) return;
          const target = deleteView;
          try {
            await api.deleteCredential(target.id, target.used_by.length > 0);
          } catch (cause) {
            if (cause instanceof ApiError && cause.code === "credential_in_use") {
              // The server knows about usage this dialog missed; refresh the named
              // workflows so the next click sends confirm=true.
              await deleteCredential.refetch();
              void queryClient.invalidateQueries({ queryKey: ["credentials"] });
            }
            throw cause;
          }
          queryClient.setQueryData<Credential[]>(["credentials"], (old = []) =>
            old.filter((credential) => credential.id !== target.id),
          );
          void queryClient.invalidateQueries({ queryKey: ["credentials"] });
          setTestResult((current) =>
            current?.credentialId === target.id ? null : current,
          );
          toast.success(`Deleted ${target.name}`);
        }}
      />
    </div>
  );
}

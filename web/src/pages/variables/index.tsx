import { useQuery, useQueryClient } from "@tanstack/react-query";
import { PlusIcon, VariableIcon } from "lucide-react";
import { useState, type KeyboardEvent } from "react";
import { toast } from "sonner";

import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { EmptyState } from "@/components/ui/empty-state";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { PageHeader } from "@/components/ui/page-header";
import { Loading } from "@/components/ui/spinner";
import { api, ApiError, type Issue, type Variables } from "@/lib/api";

const MAX_KEY_CHARS = 128;

interface EditState {
  /** `null` while adding a new variable. */
  originalKey: string | null;
  key: string;
  value: string;
  keyTouched: boolean;
}

function hasControlCharacter(text: string): boolean {
  for (const character of text) {
    const code = character.codePointAt(0) ?? 0;
    if (code < 0x20 || code === 0x7f) return true;
  }
  return false;
}

function checkKey(state: EditState, variables: Variables): string | undefined {
  const key = state.key;
  if (!key) return "Enter a variable name.";
  if ([...key].length > MAX_KEY_CHARS) {
    return "Use at most 128 characters for a variable name.";
  }
  if (key.trim() !== key || /\s/.test(key)) {
    return "Remove spaces from the variable name.";
  }
  if (hasControlCharacter(key)) {
    return "Use printable characters for the variable name.";
  }
  const duplicate = Object.keys(variables).some(
    (existing) => existing === key && existing !== state.originalKey,
  );
  if (duplicate) return `A variable named ${key} already exists.`;
  return undefined;
}

function VariableEditorRow({
  editing,
  keyError,
  busy,
  note,
  onChange,
  onKeyBlur,
  onKeyDown,
  onCancel,
  onSave,
}: {
  editing: EditState;
  keyError: string | undefined;
  busy: boolean;
  note?: string;
  onChange: (patch: Partial<EditState>) => void;
  onKeyBlur: () => void;
  onKeyDown: (event: KeyboardEvent<HTMLInputElement>) => void;
  onCancel: () => void;
  onSave: () => void;
}) {
  return (
    <li className="flex flex-col gap-3 p-3">
      {note && <p className="text-xs text-muted-foreground">{note}</p>}
      <div className="grid gap-3 sm:grid-cols-2">
        <Field label="Name" error={keyError}>
          {(control) => (
            <Input
              {...control}
              autoFocus
              disabled={busy}
              value={editing.key}
              onChange={(event) => onChange({ key: event.currentTarget.value })}
              onBlur={onKeyBlur}
              onKeyDown={onKeyDown}
            />
          )}
        </Field>
        <Field label="Value">
          {(control) => (
            <Input
              {...control}
              disabled={busy}
              value={editing.value}
              onChange={(event) => onChange({ value: event.currentTarget.value })}
              onKeyDown={onKeyDown}
            />
          )}
        </Field>
      </div>
      <div className="flex justify-end gap-2">
        <Button variant="outline" size="sm" disabled={busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button size="sm" loading={busy} disabled={busy} onClick={onSave}>
          Save
        </Button>
      </div>
    </li>
  );
}

export function VariablesPage() {
  const queryClient = useQueryClient();
  const variablesQuery = useQuery({
    queryKey: ["variables"],
    queryFn: ({ signal }) => api.variables(signal),
  });
  const [editing, setEditing] = useState<EditState | null>(null);
  const [submitted, setSubmitted] = useState(false);
  const [serverIssues, setServerIssues] = useState<Issue[]>([]);
  const [saveError, setSaveError] = useState<string>();
  const [deleteTarget, setDeleteTarget] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  if (variablesQuery.error) {
    return (
      <div className="mx-auto max-w-4xl px-4 py-8">
        <PageHeader
          title="Variables"
          description="Reusable values available to every workflow as $vars."
        />
        <div className="rounded-lg border bg-panel">
          <QueryError
            error={variablesQuery.error}
            onRetry={() => void variablesQuery.refetch()}
          />
        </div>
      </div>
    );
  }

  const variables = variablesQuery.data ?? {};
  const busy = saving;

  function clearErrors() {
    setServerIssues([]);
    setSaveError(undefined);
  }

  function startNew() {
    if (editing) return;
    setEditing({ originalKey: null, key: "", value: "", keyTouched: false });
    setSubmitted(false);
    clearErrors();
  }

  function startEdit(key: string, value: string) {
    if (editing) return;
    setEditing({ originalKey: key, key, value, keyTouched: false });
    setSubmitted(false);
    clearErrors();
  }

  function cancelEdit() {
    if (busy) return;
    setEditing(null);
    setSubmitted(false);
    clearErrors();
  }

  function updateEditing(patch: Partial<EditState>) {
    setEditing((current) => (current ? { ...current, ...patch } : current));
    clearErrors();
  }

  async function saveEditing() {
    if (!editing || busy) return;
    setSubmitted(true);
    clearErrors();
    if (checkKey(editing, variables)) return;

    const state = editing;
    const wasNew = state.originalKey === null;
    const savedKey = state.key;
    setSaving(true);
    try {
      // Start from the server's current map so changes made elsewhere survive.
      const fresh = await api.variables();
      queryClient.setQueryData<Variables>(["variables"], fresh);
      const duplicate = Object.keys(fresh).some(
        (existing) => existing === state.key && existing !== state.originalKey,
      );
      if (duplicate) {
        setServerIssues([
          { path: "key", message: `A variable named ${state.key} already exists.`, node_id: null },
        ]);
        return;
      }
      const next: Variables = { ...fresh };
      if (state.originalKey !== null) delete next[state.originalKey];
      next[state.key] = state.value;
      const saved = await api.saveVariables(next);
      queryClient.setQueryData<Variables>(["variables"], saved);
      void queryClient.invalidateQueries({ queryKey: ["variables"] });
      setEditing(null);
      setSubmitted(false);
      clearErrors();
      toast.success(wasNew ? `Added ${savedKey}` : `Updated ${savedKey}`);
    } catch (cause) {
      if (cause instanceof ApiError) {
        setSaveError(cause.message);
        setServerIssues(cause.issues);
      } else {
        setSaveError(
          cause instanceof Error ? cause.message : "Could not save the variable. Try again.",
        );
      }
    } finally {
      setSaving(false);
    }
  }

  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "Enter") {
      event.preventDefault();
      saveEditing();
    } else if (event.key === "Escape") {
      event.preventDefault();
      cancelEdit();
    }
  }

  const keyError = editing
    ? (serverIssues.find(
        (issue) => issue.path === "key" || issue.path === editing.key,
      )?.message ??
      (submitted || editing.keyTouched ? checkKey(editing, variables) : undefined))
    : undefined;
  const generalError =
    serverIssues.find(
      (issue) =>
        editing === null ||
        (issue.path !== "key" && issue.path !== editing.key),
    )?.message ??
    (saveError && serverIssues.length === 0 ? saveError : undefined);

  const entries = Object.entries(variables);
  const showNewRow = editing?.originalKey === null;
  // If a refetch drops the variable being edited, keep its editor visible so the
  // page cannot stay locked with disabled actions.
  const editorMissing =
    editing !== null &&
    editing.originalKey !== null &&
    !(editing.originalKey in variables);

  return (
    <div className="mx-auto max-w-4xl px-4 py-8">
      <PageHeader
        title="Variables"
        description="Reusable values available to every workflow as $vars. Names must be unique."
        actions={
          <Button disabled={editing !== null} onClick={startNew}>
            <PlusIcon aria-hidden />
            New variable
          </Button>
        }
      />

      {generalError && (
        <p
          role="alert"
          className="mb-4 rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-failed"
        >
          {generalError}
        </p>
      )}

      {variablesQuery.isLoading ? (
        <div className="rounded-lg border bg-panel">
          <Loading />
        </div>
      ) : entries.length === 0 && !showNewRow && !editorMissing ? (
        <div className="rounded-lg border bg-panel">
          <EmptyState
            icon={VariableIcon}
            title="No variables yet"
            description="Store shared values such as support emails or API base paths."
            action={
              <Button variant="outline" disabled={editing !== null} onClick={startNew}>
                New variable
              </Button>
            }
          />
        </div>
      ) : (
        <ul aria-label="Variables" className="divide-y rounded-lg border bg-panel">
          {showNewRow && editing && (
            <VariableEditorRow
              editing={editing}
              keyError={keyError}
              busy={busy}
              onChange={updateEditing}
              onKeyBlur={() =>
                setEditing((current) =>
                  current ? { ...current, keyTouched: true } : current,
                )
              }
              onKeyDown={handleKeyDown}
              onCancel={cancelEdit}
              onSave={saveEditing}
            />
          )}

          {editorMissing && editing && (
            <VariableEditorRow
              key={editing.originalKey ?? "missing"}
              editing={editing}
              keyError={keyError}
              busy={busy}
              note="This variable is no longer on the server. Saving adds it back."
              onChange={updateEditing}
              onKeyBlur={() =>
                setEditing((current) =>
                  current ? { ...current, keyTouched: true } : current,
                )
              }
              onKeyDown={handleKeyDown}
              onCancel={cancelEdit}
              onSave={saveEditing}
            />
          )}

          {entries.map(([key, value]) => {
            const isEditing = editing?.originalKey === key;
            if (isEditing && editing) {
              return (
                <VariableEditorRow
                  key={key}
                  editing={editing}
                  keyError={keyError}
                  busy={busy}
                  onChange={updateEditing}
                  onKeyBlur={() =>
                    setEditing((current) =>
                      current ? { ...current, keyTouched: true } : current,
                    )
                  }
                  onKeyDown={handleKeyDown}
                  onCancel={cancelEdit}
                  onSave={saveEditing}
                />
              );
            }
            return (
              <li
                key={key}
                className="flex flex-col gap-3 p-3 sm:flex-row sm:items-center sm:justify-between sm:gap-4"
              >
                <dl className="grid min-w-0 gap-2 sm:grid-cols-[minmax(8rem,14rem)_minmax(0,1fr)] sm:gap-4">
                  <div className="min-w-0">
                    <dt className="text-xs text-muted-foreground sm:sr-only">Name</dt>
                    <dd className="font-mono text-sm break-all">{key}</dd>
                  </div>
                  <div className="min-w-0">
                    <dt className="text-xs text-muted-foreground sm:sr-only">Value</dt>
                    <dd>
                      {value === "" ? (
                        <span className="text-xs text-muted-foreground">Empty</span>
                      ) : (
                        <span className="font-mono text-sm break-all whitespace-pre-wrap">
                          {value}
                        </span>
                      )}
                    </dd>
                  </div>
                </dl>
                <div className="flex shrink-0 items-center gap-1 self-start sm:self-auto">
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={editing !== null}
                    onClick={() => startEdit(key, value)}
                    aria-label={`Edit ${key}`}
                  >
                    Edit
                  </Button>
                  <Button
                    variant="destructive"
                    size="sm"
                    disabled={editing !== null}
                    onClick={() => setDeleteTarget(key)}
                    aria-label={`Delete ${key}`}
                  >
                    Delete
                  </Button>
                </div>
              </li>
            );
          })}
        </ul>
      )}

      <ConfirmDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) setDeleteTarget(null);
        }}
        title={`Delete ${deleteTarget ?? "variable"}?`}
        description="It is removed from $vars for every workflow."
        confirmLabel="Delete variable"
        destructive
        onConfirm={async () => {
          if (deleteTarget === null) return;
          const target = deleteTarget;
          // Re-read first so other variables added since the page loaded survive.
          const fresh = await api.variables();
          const next: Variables = { ...fresh };
          delete next[target];
          const saved = await api.saveVariables(next);
          queryClient.setQueryData<Variables>(["variables"], saved);
          void queryClient.invalidateQueries({ queryKey: ["variables"] });
          toast.success(`Deleted ${target}`);
        }}
      />
    </div>
  );
}

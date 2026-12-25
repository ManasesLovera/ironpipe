import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckIcon, CopyIcon, TriangleAlertIcon } from "lucide-react";
import { useRef, useState, type FormEvent, type RefObject } from "react";
import { toast } from "sonner";

import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { api, ApiError, type ApiToken } from "@/lib/api";

import { formatTimestamp } from "./format";
import { SettingsSection } from "./Sections";

function validateTokenName(value: string): string | undefined {
  const trimmed = value.trim();
  if (!trimmed) return "Enter a name for the token.";
  if ([...trimmed].length > 100) return "Use at most 100 characters.";
  return undefined;
}

function TokenDialog({
  token,
  onClose,
  returnFocusTo,
}: {
  token: string | null;
  onClose: () => void;
  returnFocusTo: RefObject<HTMLElement | null>;
}) {
  return (
    <Dialog
      open={token !== null}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          returnFocusTo.current?.focus();
        }}
      >
        <DialogHeader>
          <DialogTitle>API token created</DialogTitle>
          <DialogDescription className="flex items-start gap-2 text-foreground">
            <TriangleAlertIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-waiting" />
            <span>Copy this token now. You won&apos;t be able to see it again.</span>
          </DialogDescription>
        </DialogHeader>
        {token !== null && <TokenBody token={token} onClose={onClose} />}
      </DialogContent>
    </Dialog>
  );
}

function TokenBody({ token, onClose }: { token: string; onClose: () => void }) {
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState<string>();

  async function copy() {
    setCopyError(undefined);
    setCopied(false);
    try {
      if (!navigator.clipboard?.writeText) throw new Error("Clipboard is unavailable.");
      await navigator.clipboard.writeText(token);
      setCopied(true);
    } catch {
      setCopyError("Could not copy automatically. Select the token and copy it.");
    }
  }

  return (
    <>
      <div>
        <p className="text-sm font-medium">Your new API token</p>
        <code className="mt-1 block rounded-md border bg-muted p-3 font-mono text-sm break-all select-all">
          {token}
        </code>
      </div>
      {copyError && (
        <p role="alert" className="text-sm text-destructive">
          {copyError}
        </p>
      )}
      <p role="status" aria-live="polite" className="min-h-5 text-sm text-success">
        {copied ? "Copied to clipboard." : ""}
      </p>
      <DialogFooter>
        <Button type="button" variant="outline" onClick={() => void copy()}>
          {copied ? <CheckIcon aria-hidden /> : <CopyIcon aria-hidden />}
          Copy token
        </Button>
        <Button type="button" onClick={onClose}>
          Done
        </Button>
      </DialogFooter>
    </>
  );
}

export function TokensSettings() {
  const queryClient = useQueryClient();
  const tokens = useQuery({
    queryKey: ["tokens"],
    queryFn: ({ signal }) => api.tokens(signal),
  });
  const [name, setName] = useState("");
  const [touched, setTouched] = useState(false);
  const [submitted, setSubmitted] = useState(false);
  const [pending, setPending] = useState(false);
  const [nameIssue, setNameIssue] = useState<string>();
  const [serverError, setServerError] = useState<string>();
  const [newToken, setNewToken] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<ApiToken | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);

  const localError = validateTokenName(name);
  const nameError = nameIssue ?? (submitted || touched ? localError : undefined);

  function clearErrors() {
    setNameIssue(undefined);
    setServerError(undefined);
  }

  async function create(event: FormEvent) {
    event.preventDefault();
    if (pending) return;
    setSubmitted(true);
    clearErrors();
    if (validateTokenName(name)) return;

    setPending(true);
    try {
      const created = await api.createToken(name.trim());
      queryClient.setQueryData<ApiToken[]>(["tokens"], (old = []) => [
        ...old,
        {
          id: created.id,
          name: created.name,
          created_at: created.created_at,
          last_used_at: created.last_used_at,
        },
      ]);
      void queryClient.invalidateQueries({ queryKey: ["tokens"] });
      setName("");
      setTouched(false);
      setSubmitted(false);
      openerRef.current =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setNewToken(created.value);
    } catch (cause) {
      if (cause instanceof ApiError) {
        const issue = cause.issues.find((candidate) => candidate.path === "name");
        if (issue) {
          setNameIssue(issue.message);
        } else {
          setServerError(cause.message);
        }
      } else {
        setServerError(
          cause instanceof Error ? cause.message : "Could not create the token. Try again.",
        );
      }
    } finally {
      setPending(false);
    }
  }

  const rows = tokens.data ?? [];

  return (
    <SettingsSection
      title="API tokens"
      description="Let scripts and other tools call the API. A token is shown only once, when you create it."
    >
      <form noValidate className="mb-4 flex flex-col gap-3" onSubmit={(event) => void create(event)}>
        <Field
          label="Token name"
          hint="A label to recognize where the token is used."
          error={nameError}
        >
          {(control) => (
            <Input
              {...control}
              value={name}
              autoComplete="off"
              onChange={(event) => {
                setName(event.currentTarget.value);
                clearErrors();
              }}
              onBlur={() => setTouched(true)}
            />
          )}
        </Field>
        {serverError && (
          <p role="alert" className="text-sm text-destructive">
            {serverError}
          </p>
        )}
        <div className="flex justify-end">
          <Button type="submit" variant="outline" loading={pending}>
            Create token
          </Button>
        </div>
      </form>

      {tokens.error ? (
        <QueryError error={tokens.error} onRetry={() => void tokens.refetch()} />
      ) : tokens.isLoading ? (
        <Loading />
      ) : rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">No API tokens yet.</p>
      ) : (
        <ul className="flex flex-col divide-y rounded-md border">
          {rows.map((token) => (
            <li
              key={token.id}
              className="flex flex-col gap-3 p-3 sm:flex-row sm:items-center sm:justify-between"
            >
              <div className="min-w-0">
                <p className="font-medium break-words">{token.name}</p>
                <p className="mt-1 text-xs text-muted-foreground">
                  Created {formatTimestamp(token.created_at)} ·{" "}
                  {token.last_used_at
                    ? `Last used ${formatTimestamp(token.last_used_at)}`
                    : "Never used"}
                </p>
              </div>
              <Button
                variant="destructive"
                size="sm"
                className="self-start sm:self-auto"
                onClick={() => setDeleteTarget(token)}
                aria-label={`Delete token ${token.name}`}
              >
                Delete
              </Button>
            </li>
          ))}
        </ul>
      )}

      <ConfirmDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) setDeleteTarget(null);
        }}
        title={`Delete token ${deleteTarget?.name ?? ""}?`}
        description="Scripts using this token stop working immediately."
        confirmLabel="Delete token"
        destructive
        onConfirm={async () => {
          if (!deleteTarget) return;
          const target = deleteTarget;
          await api.deleteToken(target.id);
          queryClient.setQueryData<ApiToken[]>(["tokens"], (old = []) =>
            old.filter((token) => token.id !== target.id),
          );
          void queryClient.invalidateQueries({ queryKey: ["tokens"] });
          toast.success(`Deleted ${target.name}`);
        }}
      />

      <TokenDialog
        token={newToken}
        onClose={() => setNewToken(null)}
        returnFocusTo={openerRef}
      />
    </SettingsSection>
  );
}

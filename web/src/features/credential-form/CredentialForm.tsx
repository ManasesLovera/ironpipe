import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Loading } from "@/components/ui/spinner";
import type { CredentialFormProps } from "@/features/inspector";
import {
  api,
  ApiError,
  type Credential,
  type CredentialInput,
  type CredentialType,
  type CredentialTypeName,
  type Issue,
} from "@/lib/api";

/** Native selects match the setup screen and stay searchable on phones. */
const SELECT_CLASS =
  "h-[34px] w-full rounded-md border border-input bg-card px-2 text-base aria-invalid:border-destructive";

function lowercaseFirst(text: string) {
  return text.charAt(0).toLowerCase() + text.slice(1);
}

function issueFor(issues: Issue[], path: string) {
  return issues.find((issue) => issue.path === path)?.message;
}

interface CredentialFieldsProps {
  mode: "create" | "edit";
  /** Fixed when the credential type cannot change, as in the inspector. */
  fixedType?: CredentialTypeName;
  /** The existing credential, in edit mode. */
  credential?: Credential;
  onSaved: (credential: Credential) => void;
  onCancel: () => void;
  submitLabel: string;
}

function CredentialFields({
  mode,
  fixedType,
  credential,
  onSaved,
  onCancel,
  submitLabel,
}: CredentialFieldsProps) {
  const queryClient = useQueryClient();
  const types = useQuery({
    queryKey: ["credential-types"],
    queryFn: ({ signal }) => api.credentialTypes(signal),
  });
  const [chosenType, setChosenType] = useState<CredentialTypeName | "">("");
  const [name, setName] = useState(credential?.name ?? "");
  const [data, setData] = useState<Record<string, string>>({});
  const [removed, setRemoved] = useState<ReadonlySet<string>>(new Set());
  const [touched, setTouched] = useState<ReadonlySet<string>>(new Set());
  const [submitted, setSubmitted] = useState(false);
  const [serverError, setServerError] = useState<string>();
  const [serverIssues, setServerIssues] = useState<Issue[]>([]);
  const [busy, setBusy] = useState(false);
  // A dialog can close while its save is still running; only then ignore the callback.
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const options = types.data ?? [];
  const type = fixedType ?? (chosenType || options[0]?.type);
  const definition: CredentialType | undefined = options.find((option) => option.type === type);

  if (types.error) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {types.error.message}
      </p>
    );
  }
  if (!definition) {
    return options.length === 0 && types.isSuccess ? (
      <p role="alert" className="text-sm text-destructive">
        This server has no credential types.
      </p>
    ) : (
      <Loading />
    );
  }

  const showErrorsFor = (key: string) => submitted || touched.has(key);
  const clearServerErrors = () => {
    setServerError(undefined);
    setServerIssues([]);
  };

  function checkName() {
    const trimmed = name.trim();
    if (!trimmed) return "Enter a name for the credential.";
    if ([...trimmed].length > 100) return "Use at most 100 characters.";
    return undefined;
  }

  function checkField(key: string) {
    const field = definition?.fields.find((candidate) => candidate.key === key);
    if (!field) return undefined;
    const value = data[key] ?? "";
    const stored = credential?.fields_set.includes(key) ?? false;
    if (field.required && value === "" && !stored) {
      return `Enter the ${lowercaseFirst(field.label)}.`;
    }
    return undefined;
  }

  const nameError =
    issueFor(serverIssues, "name") ?? (showErrorsFor("name") ? checkName() : undefined);
  const typeError = issueFor(serverIssues, "type");

  function touch(key: string) {
    setTouched((current) => (current.has(key) ? current : new Set(current).add(key)));
  }

  function changeType(next: CredentialTypeName) {
    setChosenType(next);
    setData({});
    setRemoved(new Set());
    setTouched(new Set());
    setSubmitted(false);
    clearServerErrors();
  }

  function toggleRemove(key: string, remove: boolean) {
    setRemoved((current) => {
      const next = new Set(current);
      if (remove) next.add(key);
      else next.delete(key);
      return next;
    });
    if (remove) {
      setData((current) => {
        const next = { ...current };
        delete next[key];
        return next;
      });
    }
    clearServerErrors();
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    setSubmitted(true);
    clearServerErrors();
    if (!type || !definition) return;

    const hasProblem =
      checkName() !== undefined ||
      definition.fields.some((field) => checkField(field.key) !== undefined);
    if (hasProblem) return;

    // Empty fields are left out on purpose: on update a missing field keeps its
    // stored value, while an empty string would erase it on the server.
    const values: Record<string, string> = {};
    for (const field of definition.fields) {
      if (mode === "edit" && removed.has(field.key)) {
        // The server treats an empty string as removing the stored value.
        values[field.key] = "";
        continue;
      }
      const value = data[field.key] ?? "";
      if (value !== "") values[field.key] = value;
    }
    const input: CredentialInput = { name: name.trim(), type: definition.type, data: values };

    setBusy(true);
    try {
      const saved =
        mode === "edit" && credential
          ? await api.updateCredential(credential.id, input)
          : await api.createCredential(input);
      queryClient.setQueryData<Credential[]>(["credentials"], (old = []) => [
        ...old.filter((entry) => entry.id !== saved.id),
        saved,
      ]);
      void queryClient.invalidateQueries({ queryKey: ["credentials"] });
      if (mode === "edit" && credential) {
        void queryClient.invalidateQueries({ queryKey: ["credential", credential.id] });
      }
      if (!mounted.current) return;
      // Forget typed secrets before the form closes.
      setData({});
      setRemoved(new Set());
      onSaved(saved);
    } catch (cause) {
      if (!mounted.current) return;
      if (cause instanceof ApiError) {
        setServerError(cause.message);
        setServerIssues(cause.issues);
      } else {
        setServerError(
          cause instanceof Error ? cause.message : "Could not save the credential. Try again.",
        );
      }
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  const knownPaths = new Set([
    "name",
    "type",
    ...definition.fields.map((field) => `data.${field.key}`),
  ]);
  const unmatchedIssues = serverIssues.filter((issue) => !knownPaths.has(issue.path));
  const generalError =
    unmatchedIssues[0]?.message ??
    (serverError && serverIssues.length === 0 ? serverError : undefined);

  return (
    <form noValidate className="flex flex-col gap-4" onSubmit={submit}>
      {!fixedType && (
        <Field
          label="Type"
          hint="What the credential is used for."
          error={typeError ?? (submitted && !type ? "Choose a credential type." : undefined)}
        >
          {(control) => (
            <select
              {...control}
              className={SELECT_CLASS}
              value={type ?? ""}
              onChange={(event) => changeType(event.currentTarget.value as CredentialTypeName)}
            >
              {options.map((option) => (
                <option key={option.type} value={option.type}>
                  {option.name}
                </option>
              ))}
            </select>
          )}
        </Field>
      )}

      <Field
        label="Name"
        hint={mode === "edit" ? "Renaming keeps the stored values." : "A name you will recognize in workflows."}
        error={nameError}
      >
        {(control) => (
          <Input
            {...control}
            value={name}
            autoComplete="off"
            onChange={(event) => {
              setName(event.currentTarget.value);
              clearServerErrors();
            }}
            onBlur={() => touch("name")}
          />
        )}
      </Field>

      {definition.fields.map((field) => {
        const stored = credential?.fields_set.includes(field.key) ?? false;
        const isRemoved = mode === "edit" && removed.has(field.key);
        const canRemove = mode === "edit" && stored && !field.required;
        const storedHint = isRemoved
          ? "The stored value will be removed when you save."
          : mode === "edit" && stored
            ? "A stored value is kept unless you enter a new one."
            : undefined;
        const hint = [field.help, storedHint].filter(Boolean).join(" ") || undefined;
        const error =
          issueFor(serverIssues, `data.${field.key}`) ??
          (showErrorsFor(field.key) ? checkField(field.key) : undefined);
        return (
          <Field key={field.key} label={field.label} hint={hint} error={error}>
            {(control) => (
              <>
                <Input
                  {...control}
                  type={field.secret ? "password" : "text"}
                  autoComplete={field.secret ? "new-password" : "off"}
                  value={data[field.key] ?? ""}
                  disabled={isRemoved}
                  placeholder={
                    isRemoved
                      ? "Stored value will be removed"
                      : mode === "edit" && stored
                        ? "Enter a new value to replace it"
                        : undefined
                  }
                  onChange={(event) => {
                    setData({ ...data, [field.key]: event.currentTarget.value });
                    clearServerErrors();
                  }}
                  onBlur={() => touch(field.key)}
                />
                {canRemove && (
                  <div className="flex w-fit items-center gap-2">
                    <Checkbox
                      id={`credential-remove-${field.key}`}
                      checked={isRemoved}
                      onCheckedChange={(checked) => toggleRemove(field.key, checked === true)}
                      aria-label={`Remove stored value for ${field.label}`}
                    />
                    <Label
                      htmlFor={`credential-remove-${field.key}`}
                      className="text-xs font-normal text-muted-foreground"
                    >
                      Remove stored value
                    </Label>
                  </div>
                )}
              </>
            )}
          </Field>
        );
      })}

      {generalError && (
        <p role="alert" className="text-sm text-destructive">
          {generalError}
        </p>
      )}

      <div className="flex flex-wrap justify-end gap-2">
        <Button type="button" variant="outline" disabled={busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" loading={busy}>
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}

/**
 * Creates a credential of a fixed type. Satisfies the inspector's
 * `CredentialFormProps`, so the inspector can use it through `components`.
 */
export function CredentialForm({ type, onCreated, onCancel }: CredentialFormProps) {
  return (
    <CredentialFields
      mode="create"
      fixedType={type}
      onSaved={onCreated}
      onCancel={onCancel}
      submitLabel="Create credential"
    />
  );
}

/** Creates a credential and lets the user choose its type. */
export function NewCredentialForm({
  onCreated,
  onCancel,
}: {
  onCreated: (credential: Credential) => void;
  onCancel: () => void;
}) {
  return (
    <CredentialFields
      mode="create"
      onSaved={onCreated}
      onCancel={onCancel}
      submitLabel="Create credential"
    />
  );
}

/** Renames or replaces stored values without ever showing them. */
export function EditCredentialForm({
  credential,
  onSaved,
  onCancel,
}: {
  credential: Credential;
  onSaved: (credential: Credential) => void;
  onCancel: () => void;
}) {
  return (
    <CredentialFields
      key={credential.id}
      mode="edit"
      fixedType={credential.type}
      credential={credential}
      onSaved={onSaved}
      onCancel={onCancel}
      submitLabel="Save changes"
    />
  );
}

export type { CredentialFormProps };

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Field, type FieldControlProps } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { api, ApiError, type Credential, type CredentialTypeName } from "@/lib/api";

import { useForm } from "./context";
import { AddButton, Choice } from "./controls";
import type { CredentialFormProps } from "./types";

/** Used until task 29: one input for each field of the credential type. */
export function DefaultCredentialForm({ type, onCreated, onCancel }: CredentialFormProps) {
  const types = useQuery({ queryKey: ["credential-types"], queryFn: ({ signal }) => api.credentialTypes(signal) });
  const [name, setName] = useState("");
  const [data, setData] = useState<Record<string, string>>({});
  // `gcTime: 0` drops the typed secrets from the cache once the form closes.
  const create = useMutation({ mutationFn: api.createCredential, onSuccess: onCreated, gcTime: 0 });
  const definition = types.data?.find((t) => t.type === type);

  if (types.error) return <p role="alert" className="text-destructive">{types.error.message}</p>;
  if (!definition) return <Loading />;

  const issues = create.error instanceof ApiError ? create.error.issues : [];
  const submit = (event: FormEvent) => {
    event.preventDefault();
    // Empty optional fields are left out.
    create.mutate({ name, type, data: Object.fromEntries(Object.entries(data).filter(([, v]) => v)) });
  };
  return (
    <form className="flex flex-col gap-4" onSubmit={submit}>
      <Field label="Credential name">
        {(control) => <Input {...control} required value={name} onChange={(e) => setName(e.target.value)} />}
      </Field>
      {definition.fields.map((field) => (
        <Field
          key={field.key}
          label={field.label}
          hint={field.help ?? undefined}
          error={issues.find((i) => i.path === `data.${field.key}`)?.message}
        >
          {(control) => (
            <Input
              {...control}
              type={field.secret ? "password" : "text"}
              autoComplete={field.secret ? "new-password" : "off"}
              required={field.required}
              value={data[field.key] ?? ""}
              onChange={(e) => setData({ ...data, [field.key]: e.target.value })}
            />
          )}
        </Field>
      ))}
      {create.error && <p role="alert" className="text-destructive">{create.error.message}</p>}
      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" onClick={onCancel}>Cancel</Button>
        <Button type="submit" loading={create.isPending}>Create credential</Button>
      </div>
    </form>
  );
}

export function CredentialPicker({ control, type, value, onChange, onBlur }: {
  control: FieldControlProps;
  type: CredentialTypeName;
  value: string;
  onChange: (value: string) => void;
  onBlur: () => void;
}) {
  const { CredentialForm } = useForm();
  const client = useQueryClient();
  const [creating, setCreating] = useState(false);
  const credentials = useQuery({ queryKey: ["credentials"], queryFn: ({ signal }) => api.credentials(signal) });
  const options = (credentials.data ?? []).filter((c) => c.type === type).map((c) => ({ value: c.id, label: c.name }));
  // A deleted or imported ID must not look like nothing is selected.
  if (value && !options.some((o) => o.value === value)) {
    options.push({ value, label: credentials.data ? "Missing credential" : "Loading…" });
  }

  const created = (credential: Credential) => {
    client.setQueryData<Credential[]>(["credentials"], (old = []) => [...old.filter((c) => c.id !== credential.id), credential]);
    void client.invalidateQueries({ queryKey: ["credentials"] });
    onChange(credential.id);
    setCreating(false);
  };

  return (
    <>
      <Choice control={control} value={value} options={options} placeholder="Choose a credential" onChange={onChange} onBlur={onBlur} />
      {credentials.error && <p role="alert" className="text-xs text-destructive">{credentials.error.message}</p>}
      <AddButton onClick={() => setCreating(true)}>New credential</AddButton>
      <Dialog open={creating} onOpenChange={setCreating}>
        <DialogContent>
          <DialogTitle>New credential</DialogTitle>
          <DialogDescription>Secrets are stored encrypted and never shown again.</DialogDescription>
          <CredentialForm type={type} onCancel={() => setCreating(false)} onCreated={created} />
        </DialogContent>
      </Dialog>
    </>
  );
}

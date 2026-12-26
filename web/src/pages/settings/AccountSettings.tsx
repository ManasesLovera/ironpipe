import { useMutation, useQueryClient } from "@tanstack/react-query";
import { CircleCheckIcon } from "lucide-react";
import { useState, type FormEvent } from "react";

import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { api, ApiError, type Issue, type Me, type ProfileRequest } from "@/lib/api";
import { profileErrors } from "@/lib/profile";
import { meQuery, useMe } from "@/lib/session";

import { SettingsSection } from "./Sections";

/** The owner's full name and email. */
export function AccountSettings() {
  const me = useMe();
  return (
    <SettingsSection title="Account" description="Who owns this server.">
      {me.data ? (
        <AccountForm me={me.data} />
      ) : me.error ? (
        <QueryError error={me.error} onRetry={() => void me.refetch()} />
      ) : (
        <Loading />
      )}
    </SettingsSection>
  );
}

function AccountForm({ me }: { me: Me }) {
  const queryClient = useQueryClient();
  // Null until edited, so a refetch never overwrites what was typed.
  const [draft, setDraft] = useState<ProfileRequest | null>(null);
  const [touched, setTouched] = useState<Partial<Record<keyof ProfileRequest, boolean>>>({});
  const [serverIssues, setServerIssues] = useState<Issue[]>([]);
  const values = draft ?? { full_name: me.full_name, email: me.email };
  const errors = profileErrors(values);
  // Once the server has what is shown, follow it again.
  if (draft && draft.full_name === me.full_name && draft.email === me.email) setDraft(null);

  const save = useMutation({
    mutationFn: api.updateMe,
    onSuccess: async (updated) => {
      // A request already in flight may still hold the old values.
      await queryClient.cancelQueries({ queryKey: meQuery.queryKey });
      queryClient.setQueryData(meQuery.queryKey, updated);
      // Shown until the query delivers the same values, so the old ones never flash back.
      setDraft({ full_name: updated.full_name, email: updated.email });
      setTouched({});
    },
    onError: (cause) => setServerIssues(cause instanceof ApiError ? cause.issues : []),
  });

  const bind = (key: keyof ProfileRequest) => ({
    value: values[key],
    required: true,
    disabled: save.isPending,
    onChange: (event: { currentTarget: { value: string } }) => {
      setDraft({ ...values, [key]: event.currentTarget.value });
      setServerIssues([]);
      save.reset();
    },
    onBlur: () => setTouched((current) => ({ ...current, [key]: true })),
  });

  const fieldError = (key: keyof ProfileRequest) =>
    serverIssues.find((issue) => issue.path === key)?.message ?? (touched[key] ? errors[key] : undefined);
  const issuesShown = serverIssues.length > 0 && serverIssues.every((issue) => issue.path in values);

  function submit(event: FormEvent) {
    event.preventDefault();
    if (save.isPending) return;
    setTouched({ full_name: true, email: true });
    setServerIssues([]);
    save.reset();
    if (errors.full_name || errors.email) return;
    save.mutate({ full_name: values.full_name.trim(), email: values.email.trim() });
  }

  return (
    <form noValidate className="flex flex-col gap-4" onSubmit={submit}>
      <Field label="Full name" error={fieldError("full_name")}>
        {(control) => <Input {...control} {...bind("full_name")} autoComplete="name" />}
      </Field>
      <Field label="Email" error={fieldError("email")}>
        {(control) => <Input {...control} {...bind("email")} type="email" autoComplete="email" />}
      </Field>

      {save.isSuccess && (
        <p role="status" className="flex items-start gap-2 text-sm text-success">
          <CircleCheckIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
          <span>Profile saved.</span>
        </p>
      )}
      {save.error && !issuesShown && (
        <p role="alert" className="text-sm text-destructive">
          {save.error.message}
        </p>
      )}

      <div className="flex justify-end">
        <Button type="submit" variant="outline" loading={save.isPending}>
          Save profile
        </Button>
      </div>
    </form>
  );
}

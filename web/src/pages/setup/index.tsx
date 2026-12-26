import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Navigate, useNavigate } from "@tanstack/react-router";
import { useState, type FormEvent } from "react";

import { AuthLayout } from "@/components/app/AuthLayout";
import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { api, ApiError, type Issue } from "@/lib/api";
import { browserTimezone } from "@/lib/format";
import { profileErrors } from "@/lib/profile";
import { useSetupState } from "@/lib/session";
import { sessionExpired } from "@/lib/status";

const MIN_PASSWORD = 8;

function timezones(detected: string) {
  const all = Intl.supportedValuesOf("timeZone");
  // Browsers may report "UTC" or an alias that is not in the list.
  return all.includes(detected) ? all : [detected, ...all];
}

export function SetupPage() {
  const setup = useSetupState();
  return (
    <AuthLayout title="Set up ironpipe" description="Create the owner account for this server.">
      {setup.data ? (
        <SetupForm codeRequired={setup.data.code_required} required={setup.data.required} />
      ) : setup.error ? (
        <QueryError error={setup.error} onRetry={() => void setup.refetch()} />
      ) : (
        <Loading />
      )}
    </AuthLayout>
  );
}

function SetupForm({ codeRequired, required }: { codeRequired: boolean; required: boolean }) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [detected] = useState(browserTimezone);
  const [zones] = useState(() => timezones(detected));
  const [values, setValues] = useState({
    code: "",
    full_name: "",
    email: "",
    password: "",
    confirm: "",
    timezone: detected,
  });
  const [touched, setTouched] = useState<Partial<Record<keyof typeof values, boolean>>>({});
  const [serverIssues, setServerIssues] = useState<Issue[]>([]);

  const errors = {
    ...profileErrors(values),
    code: codeRequired && !values.code.trim() ? "Enter the setup code from the terminal." : undefined,
    password: values.password.length < MIN_PASSWORD ? `Use at least ${MIN_PASSWORD} characters.` : undefined,
    confirm: values.confirm !== values.password ? "The passwords do not match." : undefined,
  };

  const create = useMutation({
    mutationFn: api.setup,
    onError: (cause) => setServerIssues(cause instanceof ApiError ? cause.issues : []),
    onSuccess: async () => {
      sessionExpired.set(false);
      queryClient.removeQueries();
      await navigate({ to: "/", replace: true });
    },
  });

  // Stay while the request runs: the setup state changes before it resolves.
  if (!required && create.isIdle) return <Navigate to="/signin" replace />;

  const bind = (key: keyof typeof values) => ({
    value: values[key],
    onChange: (event: { currentTarget: { value: string } }) => {
      setValues({ ...values, [key]: event.currentTarget.value });
      setServerIssues((issues) => issues.filter((issue) => issue.path !== key));
    },
    onBlur: () => setTouched((current) => ({ ...current, [key]: true })),
  });

  const serverError = (key: string) => serverIssues.find((issue) => issue.path === key)?.message;
  const fieldError = (key: keyof typeof errors) => serverError(key) ?? (touched[key] ? errors[key] : undefined);
  // Anything a field cannot show goes above the button.
  const issuesShown =
    create.error instanceof ApiError &&
    create.error.issues.length > 0 &&
    create.error.issues.every((issue) => ["full_name", "email", "password", "timezone"].includes(issue.path));

  function submit(event: FormEvent) {
    event.preventDefault();
    setTouched({ code: true, full_name: true, email: true, password: true, confirm: true });
    if (Object.values(errors).some(Boolean) || create.isPending) return;
    setServerIssues([]);
    create.mutate({
      full_name: values.full_name.trim(),
      email: values.email.trim(),
      password: values.password,
      timezone: values.timezone,
      ...(codeRequired && { setup_code: values.code.trim() }),
    });
  }

  return (
    <form noValidate onSubmit={submit} className="flex flex-col gap-4">
      {codeRequired && (
        <Field label="Setup code" hint="Printed in the terminal where ironpipe is running." error={fieldError("code")}>
          {(control) => <Input {...control} {...bind("code")} autoComplete="off" />}
        </Field>
      )}
      <Field label="Full name" error={fieldError("full_name")}>
        {(control) => <Input {...control} {...bind("full_name")} required autoComplete="name" />}
      </Field>
      <Field label="Email" error={fieldError("email")}>
        {(control) => <Input {...control} {...bind("email")} required type="email" autoComplete="email" />}
      </Field>
      <Field label="Password" hint={`At least ${MIN_PASSWORD} characters.`} error={fieldError("password")}>
        {(control) => <Input {...control} {...bind("password")} type="password" autoComplete="new-password" />}
      </Field>
      <Field label="Confirm password" error={fieldError("confirm")}>
        {(control) => <Input {...control} {...bind("confirm")} type="password" autoComplete="new-password" />}
      </Field>
      <Field label="Timezone" hint="Detected from your browser. Schedules use it." error={serverError("timezone")}>
        {(control) => (
          // The native list is searchable and works well on phones.
          <select {...control} {...bind("timezone")} className="h-[34px] w-full rounded-md border border-input bg-card px-2">
            {zones.map((zone) => (
              <option key={zone} value={zone}>
                {zone}
              </option>
            ))}
          </select>
        )}
      </Field>
      {create.error && !issuesShown && (
        <p role="alert" className="text-destructive">
          {create.error.message}
        </p>
      )}
      <Button type="submit" loading={create.isPending}>
        Create account
      </Button>
    </form>
  );
}

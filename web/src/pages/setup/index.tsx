import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Navigate, useNavigate } from "@tanstack/react-router";
import { useState, type FormEvent } from "react";

import { AuthLayout } from "@/components/app/AuthLayout";
import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { api } from "@/lib/api";
import { browserTimezone } from "@/lib/format";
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
    <AuthLayout title="Set up ironpipe" description="Create the password for this server.">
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
  const [values, setValues] = useState({ code: "", password: "", confirm: "", timezone: detected });
  const [touched, setTouched] = useState<Partial<Record<keyof typeof values, boolean>>>({});

  const errors = {
    code: codeRequired && !values.code.trim() ? "Enter the setup code from the terminal." : undefined,
    password: values.password.length < MIN_PASSWORD ? `Use at least ${MIN_PASSWORD} characters.` : undefined,
    confirm: values.confirm !== values.password ? "The passwords do not match." : undefined,
  };

  const create = useMutation({
    mutationFn: api.setup,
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
    onChange: (event: { currentTarget: { value: string } }) => setValues({ ...values, [key]: event.currentTarget.value }),
    onBlur: () => setTouched((current) => ({ ...current, [key]: true })),
  });

  function submit(event: FormEvent) {
    event.preventDefault();
    setTouched({ code: true, password: true, confirm: true });
    if (errors.code || errors.password || errors.confirm || create.isPending) return;
    create.mutate({
      password: values.password,
      timezone: values.timezone,
      ...(codeRequired && { setup_code: values.code.trim() }),
    });
  }

  return (
    <form noValidate onSubmit={submit} className="flex flex-col gap-4">
      {codeRequired && (
        <Field label="Setup code" hint="Printed in the terminal where ironpipe is running." error={touched.code ? errors.code : undefined}>
          {(control) => <Input {...control} {...bind("code")} autoComplete="off" />}
        </Field>
      )}
      <Field label="Password" hint={`At least ${MIN_PASSWORD} characters.`} error={touched.password ? errors.password : undefined}>
        {(control) => <Input {...control} {...bind("password")} type="password" autoComplete="new-password" />}
      </Field>
      <Field label="Confirm password" error={touched.confirm ? errors.confirm : undefined}>
        {(control) => <Input {...control} {...bind("confirm")} type="password" autoComplete="new-password" />}
      </Field>
      <Field label="Timezone" hint="Detected from your browser. Schedules use it.">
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
      {create.error && (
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

import { useQueryClient } from "@tanstack/react-query";
import { CircleCheckIcon } from "lucide-react";
import { useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { api, ApiError, type Issue } from "@/lib/api";

import { SettingsSection } from "./Sections";

const MIN_PASSWORD_CHARS = 8;
const MAX_PASSWORD_BYTES = 1024;

type FieldKey = "current_password" | "new_password" | "confirm_password";

interface PasswordValues {
  current_password: string;
  new_password: string;
  confirm_password: string;
}

const EMPTY: PasswordValues = { current_password: "", new_password: "", confirm_password: "" };

function byteLength(text: string) {
  return new TextEncoder().encode(text).length;
}

function validateField(key: FieldKey, values: PasswordValues): string | undefined {
  switch (key) {
    case "current_password":
      return values.current_password === "" ? "Enter your current password." : undefined;
    case "new_password":
      if ([...values.new_password].length < MIN_PASSWORD_CHARS) {
        return `Use at least ${MIN_PASSWORD_CHARS} characters.`;
      }
      if (byteLength(values.new_password) > MAX_PASSWORD_BYTES) {
        return "The password is too long.";
      }
      return undefined;
    case "confirm_password":
      return values.confirm_password !== values.new_password
        ? "The passwords do not match."
        : undefined;
  }
}

export function PasswordSettings() {
  const queryClient = useQueryClient();
  const [values, setValues] = useState<PasswordValues>(EMPTY);
  const [touched, setTouched] = useState<Partial<Record<FieldKey, boolean>>>({});
  const [submitted, setSubmitted] = useState(false);
  const [pending, setPending] = useState(false);
  const [serverIssues, setServerIssues] = useState<Issue[]>([]);
  const [error, setError] = useState<string>();
  const [changed, setChanged] = useState(false);

  function clearFeedback() {
    setServerIssues([]);
    setError(undefined);
  }

  function updateField(key: FieldKey, value: string) {
    setValues((current) => ({ ...current, [key]: value }));
    setChanged(false);
    clearFeedback();
  }

  function touch(key: FieldKey) {
    setTouched((current) => (current[key] ? current : { ...current, [key]: true }));
  }

  function fieldError(key: FieldKey) {
    const fromServer = serverIssues.find((issue) => issue.path === key)?.message;
    if (fromServer) return fromServer;
    if (!submitted && !touched[key]) return undefined;
    return validateField(key, values);
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (pending) return;
    setSubmitted(true);
    setChanged(false);
    clearFeedback();
    const keys: FieldKey[] = ["current_password", "new_password", "confirm_password"];
    if (keys.some((key) => validateField(key, values) !== undefined)) return;

    setPending(true);
    try {
      await api.changePassword(values.current_password, values.new_password);
      setValues(EMPTY);
      setTouched({});
      setSubmitted(false);
      clearFeedback();
      setChanged(true);
      // The server signs out every other session.
      void queryClient.invalidateQueries({ queryKey: ["sessions"] });
    } catch (cause) {
      if (cause instanceof ApiError) {
        setServerIssues(cause.issues);
        setError(cause.issues.length === 0 ? cause.message : undefined);
      } else {
        setError(cause instanceof Error ? cause.message : "Could not change the password. Try again.");
      }
    } finally {
      setPending(false);
    }
  }

  const knownPaths = new Set<FieldKey>(["current_password", "new_password", "confirm_password"]);
  const unmatchedIssue = serverIssues.find((issue) => !knownPaths.has(issue.path as FieldKey));
  const generalError = unmatchedIssue?.message ?? error;

  return (
    <SettingsSection
      title="Password"
      description="Changing the password signs out every other session."
    >
      <form noValidate className="flex flex-col gap-4" onSubmit={(event) => void submit(event)}>
        <Field label="Current password" error={fieldError("current_password")}>
          {(control) => (
            <Input
              {...control}
              type="password"
              autoComplete="current-password"
              value={values.current_password}
              onChange={(event) => updateField("current_password", event.currentTarget.value)}
              onBlur={() => touch("current_password")}
            />
          )}
        </Field>
        <Field
          label="New password"
          hint={`At least ${MIN_PASSWORD_CHARS} characters.`}
          error={fieldError("new_password")}
        >
          {(control) => (
            <Input
              {...control}
              type="password"
              autoComplete="new-password"
              value={values.new_password}
              onChange={(event) => updateField("new_password", event.currentTarget.value)}
              onBlur={() => touch("new_password")}
            />
          )}
        </Field>
        <Field label="Confirm new password" error={fieldError("confirm_password")}>
          {(control) => (
            <Input
              {...control}
              type="password"
              autoComplete="new-password"
              value={values.confirm_password}
              onChange={(event) => updateField("confirm_password", event.currentTarget.value)}
              onBlur={() => touch("confirm_password")}
            />
          )}
        </Field>

        {changed && (
          <p role="status" className="flex items-start gap-2 text-sm text-success">
            <CircleCheckIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
            <span>Password changed. Other sessions were signed out.</span>
          </p>
        )}
        {generalError && (
          <p role="alert" className="text-sm text-destructive">
            {generalError}
          </p>
        )}

        <div className="flex justify-end">
          <Button type="submit" variant="outline" loading={pending}>
            Change password
          </Button>
        </div>
      </form>
    </SettingsSection>
  );
}

import { useMutation } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { api } from "@/lib/api";
import { sessionExpired } from "@/lib/status";

/** Used by the sign-in screen and when a session ends. */
export function SignInForm({ onSignedIn }: { onSignedIn: () => void }) {
  const [password, setPassword] = useState("");
  const [missing, setMissing] = useState(false);
  const login = useMutation({
    mutationFn: api.login,
    onSuccess: () => {
      sessionExpired.set(false);
      onSignedIn();
    },
  });

  function submit(event: FormEvent) {
    event.preventDefault();
    setMissing(!password);
    if (password && !login.isPending) login.mutate(password);
  }

  return (
    <form noValidate onSubmit={submit} className="flex flex-col gap-4">
      <Field label="Password" error={missing ? "Enter your password." : login.error?.message}>
        {(control) => (
          <Input
            {...control}
            type="password"
            autoComplete="current-password"
            autoFocus
            value={password}
            onChange={(event) => setPassword(event.currentTarget.value)}
          />
        )}
      </Field>
      <Button type="submit" loading={login.isPending}>
        Sign in
      </Button>
    </form>
  );
}

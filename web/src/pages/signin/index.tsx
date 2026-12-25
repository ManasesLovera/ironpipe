import { useQueryClient } from "@tanstack/react-query";
import { Navigate, useRouter } from "@tanstack/react-router";

import { AuthLayout } from "@/components/app/AuthLayout";
import { QueryError } from "@/components/app/QueryError";
import { SignInForm } from "@/components/app/SignInForm";
import { Loading } from "@/components/ui/spinner";
import { returnTo, useSetupState } from "@/lib/session";

export function SignInPage() {
  const setup = useSetupState();
  const router = useRouter();
  const queryClient = useQueryClient();

  if (setup.data?.required) return <Navigate to="/setup" replace />;

  function enter() {
    // Drop answers cached from before signing in, including "not signed in".
    queryClient.removeQueries();
    router.history.replace(returnTo());
  }

  return (
    <AuthLayout title="Sign in">
      {setup.data ? (
        <SignInForm onSignedIn={enter} />
      ) : setup.error ? (
        <QueryError error={setup.error} onRetry={() => void setup.refetch()} />
      ) : (
        <Loading />
      )}
    </AuthLayout>
  );
}

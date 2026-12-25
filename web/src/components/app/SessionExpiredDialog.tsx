import { useQueryClient } from "@tanstack/react-query";

import { SignInForm } from "@/components/app/SignInForm";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { sessionExpired } from "@/lib/status";

/** Signs in again on top of the current screen, so unsaved work is kept. */
export function SessionExpiredDialog() {
  const expired = sessionExpired.use();
  const queryClient = useQueryClient();
  return (
    <Dialog open={expired}>
      <DialogContent
        showCloseButton={false}
        onEscapeKeyDown={(event) => event.preventDefault()}
        onInteractOutside={(event) => event.preventDefault()}
      >
        <DialogHeader>
          <DialogTitle>Your session ended</DialogTitle>
          <DialogDescription>Sign in again to continue where you were.</DialogDescription>
        </DialogHeader>
        <SignInForm onSignedIn={() => void queryClient.invalidateQueries()} />
      </DialogContent>
    </Dialog>
  );
}

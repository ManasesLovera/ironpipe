import { useMutation } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Textarea } from "@/components/ui/textarea";
import { api, type JsonObject } from "@/lib/api";

export function CurlImport({ onImport }: { onImport: (params: JsonObject) => void }) {
  const [open, setOpen] = useState(false);
  const [command, setCommand] = useState("");
  // A command can carry a token, so it is not kept after the import.
  const run = useMutation({
    mutationFn: api.importCurl,
    gcTime: 0,
    onSuccess: ({ params }) => {
      onImport(params);
      setOpen(false);
      setCommand("");
    },
  });
  const submit = (event: FormEvent) => {
    event.preventDefault();
    run.mutate(command);
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        setCommand("");
        run.reset();
      }}
    >
      <DialogTrigger asChild>
        <Button type="button" variant="outline" className="self-start">Import cURL</Button>
      </DialogTrigger>
      <DialogContent>
        <DialogTitle>Import cURL</DialogTitle>
        <DialogDescription>Replaces this step's request settings with the ones from the command.</DialogDescription>
        <form className="flex min-w-0 flex-col gap-4" onSubmit={submit}>
          <Field label="cURL command" error={run.error?.message}>
            {(control) => (
              <Textarea {...control} required rows={6} className="max-h-60 font-mono text-sm break-all" spellCheck={false} value={command} onChange={(e) => setCommand(e.target.value)} />
            )}
          </Field>
          <div className="flex justify-end">
            <Button type="submit" loading={run.isPending}>Import</Button>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}

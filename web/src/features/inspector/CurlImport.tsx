import { useMutation } from "@tanstack/react-query";
import { useRef, useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Textarea } from "@/components/ui/textarea";
import { api, type JsonObject } from "@/lib/api";

export function CurlImport({ onImport }: { onImport: (params: JsonObject) => void }) {
  const [open, setOpen] = useState(false);
  const [command, setCommand] = useState("");
  // Counts opened and closed dialogs, so a late reply for one that closed is dropped.
  const attempt = useRef(0);
  const run = useMutation({ mutationFn: api.importCurl, gcTime: 0 });
  const close = () => {
    attempt.current += 1;
    setOpen(false);
    setCommand("");
    run.reset();
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const id = ++attempt.current;
    run.mutate(command, {
      onSuccess: ({ params }) => {
        // Applied only while this dialog is still open.
        if (attempt.current !== id) return;
        attempt.current += 1;
        onImport(params);
        setOpen(false);
        setCommand("");
      },
    });
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (next) {
          attempt.current += 1;
          setOpen(true);
        } else {
          close();
        }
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
              <Textarea {...control} required rows={6} className="max-h-60 font-mono text-sm break-all" spellcheck={false} value={command} onChange={(e) => setCommand(e.currentTarget.value)} />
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

import { useEffect, useRef } from "react";

import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { useRegisteredCommands } from "@/lib/commands";

/** Every registered command, opened with Ctrl+K or Cmd+K. */
export function CommandMenu({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const commands = useRegisteredCommands();
  const opener = useRef<HTMLElement | null>(null);
  const groups = new Map<string, typeof commands>();
  for (const command of commands) groups.set(command.group, [...(groups.get(command.group) ?? []), command]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.key.toLowerCase() !== "k" || !(event.ctrlKey || event.metaKey)) return;
      event.preventDefault();
      onOpenChange(!open);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onOpenChange]);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="top-4 translate-y-0 p-0 sm:top-[15vh]"
        onOpenAutoFocus={() => (opener.current = document.activeElement as HTMLElement)}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          opener.current?.focus();
        }}
      >
        <DialogTitle className="sr-only">Commands</DialogTitle>
        <DialogDescription className="sr-only">Search for a page or an action.</DialogDescription>
        <Command>
          <CommandInput placeholder="Search commands" aria-label="Search commands" />
          <CommandList>
            <CommandEmpty>No matching command.</CommandEmpty>
            {[...groups].map(([heading, items]) => (
              <CommandGroup key={heading} heading={heading}>
                {items.map((command) => (
                  <CommandItem
                    key={command.id}
                    value={command.id}
                    keywords={[command.label, ...(command.keywords ?? [])]}
                    onSelect={() => {
                      onOpenChange(false);
                      command.run();
                    }}
                  >
                    {command.icon && <command.icon aria-hidden />}
                    {command.label}
                  </CommandItem>
                ))}
              </CommandGroup>
            ))}
          </CommandList>
        </Command>
      </DialogContent>
    </Dialog>
  );
}

import type { LucideIcon } from "lucide-react";
import { useState } from "react";

import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from "@/components/ui/command";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";

export interface PickGroup {
  heading: string;
  items: { id: string; label: string; hint?: string; icon?: LucideIcon }[];
}

/**
 * cmdk 1.1.1 leaves `aria-activedescendant` empty or on a removed option when the
 * caller ranks the results, so keep it on the highlighted one.
 */
function syncActiveOption(root: HTMLElement | null) {
  if (!root) return;
  const sync = () => {
    const id = root.querySelector("[cmdk-item][aria-selected=true]")?.id ?? null;
    for (const element of root.querySelectorAll("[cmdk-input], [cmdk-list]")) {
      if (element.getAttribute("aria-activedescendant") === id) continue;
      if (id) element.setAttribute("aria-activedescendant", id);
      else element.removeAttribute("aria-activedescendant");
    }
  };
  const observer = new MutationObserver(sync);
  observer.observe(root, {
    subtree: true,
    childList: true,
    attributeFilter: ["aria-selected", "aria-activedescendant"],
  });
  sync();
  return () => observer.disconnect();
}

/** A searchable list in a dialog. Focus starts on the search and returns on close. */
function Picker({
  title,
  groups,
  empty,
  onPick,
}: {
  title: string;
  groups: (search: string) => PickGroup[];
  empty: string;
  onPick: (id: string) => void;
}) {
  const [search, setSearch] = useState("");
  return (
    // The caller ranks the results, so cmdk must not filter or reorder them.
    <Command ref={syncActiveOption} label={title} shouldFilter={false}>
      <CommandInput placeholder={title} value={search} onValueChange={setSearch} />
      <CommandList>
        <CommandEmpty>{empty}</CommandEmpty>
        {groups(search).map((group) => (
          <CommandGroup key={group.heading} heading={group.heading}>
            {group.items.map((item) => (
              <CommandItem key={item.id} value={item.id} onSelect={() => onPick(item.id)}>
                {item.icon && <item.icon aria-hidden />}
                <span>{item.label}</span>
                {item.hint && <span className="truncate text-xs text-muted-foreground">{item.hint}</span>}
              </CommandItem>
            ))}
          </CommandGroup>
        ))}
      </CommandList>
    </Command>
  );
}

export function PickDialog({
  open,
  onClose,
  title,
  ...picker
}: React.ComponentProps<typeof Picker> & { open: boolean; onClose: () => void }) {
  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent
        showCloseButton={false}
        className="top-4 translate-y-0 p-0 sm:top-[15vh]"
        // The canvas moves focus itself: to the new step, or back where it was.
        onCloseAutoFocus={(event) => event.preventDefault()}
      >
        <DialogTitle className="sr-only">{title}</DialogTitle>
        <DialogDescription className="sr-only">Type to search, then press Enter.</DialogDescription>
        <Picker title={title} {...picker} />
      </DialogContent>
    </Dialog>
  );
}

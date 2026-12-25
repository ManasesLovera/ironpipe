import { ArrowDownIcon, ArrowUpIcon, PlusIcon, TrashIcon } from "lucide-react";
import { useId, type ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import type { FieldControlProps } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";

import type { ExpressionEditorProps } from "./types";

/** Used until task 26: a monospace input or text area. */
export function PlainExpressionEditor(editor: ExpressionEditorProps) {
  const { id, value, onChange, onBlur, language } = editor;
  const props = {
    id, value, onBlur,
    "aria-label": editor["aria-label"],
    "aria-describedby": editor["aria-describedby"],
    "aria-invalid": editor["aria-invalid"],
  };
  return editor.multiline ? (
    <Textarea
      {...props}
      className="max-h-80 font-mono text-sm"
      rows={language === "javascript" ? 10 : 3}
      spellcheck={false}
      onChange={(event) => onChange(event.currentTarget.value)}
    />
  ) : (
    <Input {...props} className="font-mono text-sm" spellcheck={false} onChange={(event) => onChange(event.currentTarget.value)} />
  );
}

export function Choice({
  control,
  value,
  options,
  placeholder = "Choose…",
  onChange,
  onBlur,
  className = "w-full",
}: {
  control?: Partial<FieldControlProps> & { "aria-label"?: string };
  value: string;
  options: readonly { value: string; label: string }[];
  placeholder?: string;
  onChange: (value: string) => void;
  onBlur?: () => void;
  className?: string;
}) {
  return (
    <Select value={value} onValueChange={onChange}>
      <SelectTrigger {...control} className={className} onBlur={onBlur}>
        <SelectValue placeholder={placeholder} />
      </SelectTrigger>
      <SelectContent>
        {options.map((option) => (
          <SelectItem key={option.value} value={option.value}>
            {option.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

function useDescription(hint?: string, error?: string) {
  const id = useId();
  return {
    id,
    describedBy: [hint && `${id}-hint`, error && `${id}-error`].filter(Boolean).join(" ") || undefined,
    notes: (
      <>
        {hint && <p id={`${id}-hint`} className="text-xs text-muted-foreground">{hint}</p>}
        {error && <p id={`${id}-error`} className="text-xs text-destructive">{error}</p>}
      </>
    ),
  };
}

/** A checkbox with its label, hint, and error linked. */
export function CheckField({ label, hint, error, checked, onChange }: {
  label: string;
  hint?: string;
  error?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  const { id, describedBy, notes } = useDescription(hint, error);
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <Checkbox
          id={id}
          checked={checked}
          aria-describedby={describedBy}
          aria-invalid={error ? true : undefined}
          onCheckedChange={(next) => onChange(next === true)}
        />
        <Label htmlFor={id}>{label}</Label>
      </div>
      {notes}
    </div>
  );
}

/** A named group for fields made of several controls. */
export function Group({ label, hint, error, children }: { label: string; hint?: string; error?: string; children: ReactNode }) {
  const { describedBy, notes } = useDescription(hint, error);
  return (
    <fieldset className="flex min-w-0 flex-col gap-2" aria-describedby={describedBy}>
      <legend className="mb-2 text-sm font-medium">{label}</legend>
      {children}
      {notes}
    </fieldset>
  );
}

export function AddButton({ children, onClick }: { children: ReactNode; onClick: () => void }) {
  return (
    <Button type="button" variant="outline" size="sm" className="self-start" onClick={onClick}>
      <PlusIcon aria-hidden />
      {children}
    </Button>
  );
}

export function RemoveButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <Button type="button" variant="ghost" size="icon" aria-label={label} title={label} onClick={onClick}>
      <TrashIcon aria-hidden />
    </Button>
  );
}

/** Move and remove buttons of one row in an ordered list. */
export function RowActions({ name, index, count, onMove, onRemove }: {
  name: string;
  index: number;
  count: number;
  onMove: (to: number) => void;
  onRemove: () => void;
}) {
  return (
    <div className="flex justify-end">
      <Button type="button" variant="ghost" size="icon" aria-label={`Move ${name} up`} disabled={index === 0} onClick={() => onMove(index - 1)}>
        <ArrowUpIcon aria-hidden />
      </Button>
      <Button type="button" variant="ghost" size="icon" aria-label={`Move ${name} down`} disabled={index === count - 1} onClick={() => onMove(index + 1)}>
        <ArrowDownIcon aria-hidden />
      </Button>
      <RemoveButton label={`Remove ${name}`} onClick={onRemove} />
    </div>
  );
}

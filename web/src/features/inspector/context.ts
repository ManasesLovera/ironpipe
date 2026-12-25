import { createContext, useContext, useEffect, useId, useState, type ComponentType } from "react";

import type { CredentialFormProps, ExpressionEditorProps } from "./types";

export interface FormContextValue {
  nodeId: string;
  timezone: string;
  ExpressionEditor: ComponentType<ExpressionEditorProps>;
  CredentialForm: ComponentType<CredentialFormProps>;
  /** The message to show for a parameter path. */
  errorFor: (path: string) => string | undefined;
  touch: (path: string) => void;
  /** Text that can't be stored yet, such as half-typed JSON; `null` clears it. */
  setInvalid: (id: string, message: string | null) => void;
}

export const FormContext = createContext<FormContextValue | null>(null);

export function useForm() {
  const value = useContext(FormContext);
  if (!value) throw new Error("Inspector fields need a FormContext.");
  return value;
}

/**
 * Text typed into a field whose stored value is not text. The draft stays while it
 * can't be stored, and blocks testing only while the field is on screen.
 */
export function useDraft(
  stored: string,
  parse: (text: string) => { error: string } | { commit: () => void },
  /** Told the current parse error, so the field that owns it can show and link it. */
  onError?: (message: string | null) => void,
) {
  const { setInvalid } = useForm();
  const id = useId();
  const [draft, setDraft] = useState<{ text: string; error?: string } | null>(null);
  useEffect(() => () => setInvalid(id, null), [id, setInvalid]);
  return {
    text: draft?.text ?? stored,
    error: draft?.error,
    onChange: (text: string) => {
      const result = parse(text);
      const error = "error" in result ? result.error : undefined;
      setDraft({ text, error });
      setInvalid(id, error ?? null);
      onError?.(error ?? null);
      if ("commit" in result) result.commit();
    },
    onBlur: () => setDraft((current) => (current?.error ? current : null)),
  };
}

/** Stable React keys for rows that are only identified by their position. */
export function useRowKeys(length: number) {
  const [state, setState] = useState(() => ({ keys: Array.from({ length }, (_, i) => i), next: length }));
  // Rows added or dropped from outside, such as by adding a row or by undo.
  if (state.keys.length !== length) {
    const missing = Math.max(0, length - state.keys.length);
    setState({
      keys: [...state.keys.slice(0, length), ...Array.from({ length: missing }, (_, i) => state.next + i)],
      next: state.next + missing,
    });
  }
  return {
    keys: state.keys,
    remove: (index: number) => setState((s) => ({ ...s, keys: s.keys.filter((_, i) => i !== index) })),
    swap: (a: number, b: number) =>
      setState((s) => {
        const keys = [...s.keys];
        [keys[a], keys[b]] = [keys[b]!, keys[a]!];
        return { ...s, keys };
      }),
  };
}

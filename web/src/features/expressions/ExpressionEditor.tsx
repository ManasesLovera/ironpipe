import { lazy, Suspense, type ReactNode } from "react";

import type { ExpressionEditorProps } from "@/features/inspector";

/**
 * Loads CodeMirror and the editor only when a field needs them, so the first
 * page does not carry the editor bundle.
 */
const CodeEditor = lazy(() => import("./CodeEditor"));

function EditorFallback({
  id, value, onChange, onBlur, language, multiline, ...rest
}: ExpressionEditorProps) {
  const describedBy = rest["aria-describedby"];
  const invalid = rest["aria-invalid"];
  const ariaLabel = rest["aria-label"];
  const className =
    "w-full rounded-md border border-input bg-card px-2 py-1.5 font-mono text-sm leading-[1.55] text-foreground outline-none focus-visible:border-ring focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring aria-invalid:border-failed";
  const shared = {
    id,
    value,
    onBlur,
    "aria-describedby": describedBy,
    "aria-invalid": invalid,
    "aria-label": ariaLabel,
    spellcheck: false,
    autoCapitalize: "off" as const,
    autoComplete: "off",
    className,
  };
  const control: ReactNode = multiline ? (
    <textarea {...shared} rows={language === "javascript" ? 8 : 3} onChange={(event) => onChange(event.currentTarget.value)} />
  ) : (
    <input {...shared} onChange={(event) => onChange(event.currentTarget.value)} />
  );
  return (
    <div className="flex flex-col gap-1" aria-busy="true">
      {control}
    </div>
  );
}

/** The expression and JavaScript fields passed to the inspector as `components.ExpressionEditor`. */
export function ExpressionEditor(props: ExpressionEditorProps) {
  return (
    <Suspense fallback={<EditorFallback {...props} />}>
      <CodeEditor {...props} />
    </Suspense>
  );
}

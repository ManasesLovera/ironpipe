import { autocompletion, type Completion, type CompletionContext, type CompletionResult, type CompletionSource } from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { javascript, javascriptLanguage } from "@codemirror/lang-javascript";
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { lintGutter, linter, type Diagnostic } from "@codemirror/lint";
import { Compartment, EditorState, Transaction, type Extension } from "@codemirror/state";
import { EditorView, drawSelection, keymap, lineNumbers, placeholder, tooltips } from "@codemirror/view";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useRouter } from "@tanstack/react-router";
import { tags } from "@lezer/highlight";
import { BracesIcon, CircleAlertIcon, Maximize2Icon } from "lucide-react";
import { useCallback, useContext, useEffect, useMemo, useRef, useState, type DragEvent, type MutableRefObject, type ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { PATH_MIME } from "@/features/data-viewer";
import type { ExpressionEditorProps } from "@/features/inspector";
import { api, type ExpressionPreviewRequest, type Json, type JsonObject, type PortMap, type WorkflowNode } from "@/lib/api";
import { cn } from "@/lib/utils";

import { DATA_VARIABLES, filterSuggestions, suggestionsFor, wantsSuggestions, type Suggestion, type SuggestionSources } from "./completions";
import { fieldExpression, fieldsOf, parseDraggedPath, planInsertion, planScriptInsertion, type FieldInfo } from "./paths";
import { adjustScriptTestMessage, problemLines, scriptProblems } from "./script";
import { ExpressionSourcesContext } from "./sources";
import { earlierSteps } from "./steps";
import { expressionAt, parseTemplate, pathToken } from "./template";
import { templateLanguage } from "./templateLanguage";

import "./expressions.css";

const PREVIEW_DELAY = 350;
const NO_STEPS: WorkflowNode[] = [];

const highlightStyle = HighlightStyle.define([
  { tag: [tags.keyword, tags.atom], fontWeight: "600" },
  { tag: [tags.string, tags.regexp, tags.number], color: "var(--muted-foreground)" },
  { tag: tags.comment, color: "var(--muted-foreground)", fontStyle: "italic" },
  { tag: tags.meta, backgroundColor: "var(--hover)", color: "var(--foreground)", fontWeight: "600" },
  { tag: tags.special(tags.variableName), fontWeight: "600" },
  { tag: tags.propertyName, color: "var(--foreground)" },
  { tag: tags.operator, color: "var(--muted-foreground)" },
  { tag: tags.invalid, color: "var(--status-failed)", textDecoration: "underline wavy var(--status-failed)" },
  { tag: tags.content, color: "var(--foreground)" },
]);

interface Reply {
  key: string;
  status: "ok" | "error" | "pending";
  value?: Json;
  message?: string;
}

interface PreviewState {
  status: "idle" | "pending" | "ok" | "error";
  value?: Json;
  message?: string;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "Could not check the expression.";
}

function flattenItems(ports: PortMap | null | undefined): JsonObject[] {
  if (!ports) return [];
  const items: JsonObject[] = [];
  for (const port of Object.values(ports)) {
    for (const item of port ?? []) {
      const json = item?.json;
      if (json && typeof json === "object" && !Array.isArray(json)) items.push(json);
    }
  }
  return items;
}

function formatValue(value: Json): string {
  return JSON.stringify(value, null, 2) ?? "";
}

function hasPathDrag(dataTransfer: DataTransfer | null | undefined): boolean {
  if (!dataTransfer) return false;
  const types = dataTransfer.types ? Array.from(dataTransfer.types) : [];
  return types.includes(PATH_MIME);
}

/** Reads the workflow ID from a `/workflows/$workflowId` route without requiring a router. */
function useRouteWorkflowId(): string | undefined {
  const router = useRouter({ warn: false }) as unknown as
    | { state?: { matches?: readonly { params?: Record<string, unknown> }[] } }
    | null;
  const matches = router?.state?.matches;
  if (!matches) return undefined;
  for (let i = matches.length - 1; i >= 0; i--) {
    const value = matches[i]?.params?.workflowId;
    if (typeof value === "string" && value) return value;
  }
  return undefined;
}

/** Inserts an expression path at the selection or at a drop position. */
function insertAtCursor(
  view: EditorView,
  expression: string,
  language: ExpressionEditorProps["language"],
  position?: number,
) {
  const { state } = view;
  const from = position ?? state.selection.main.from;
  const to = position ?? state.selection.main.to;
  const doc = state.doc.toString();
  const plan = language === "javascript"
    ? planScriptInsertion(from, to, expression, doc)
    : planInsertion(from, to, expression, expressionAt(doc, from));
  view.dispatch({
    changes: { from: plan.from, to: plan.to, insert: plan.text },
    selection: { anchor: plan.from + plan.text.length },
    scrollIntoView: true,
  });
  view.focus();
  window.setTimeout(() => {
    if (!view.dom.isConnected) return;
    view.focus();
  }, 0);
}

function toCompletion(suggestion: Suggestion): Completion {
  return { label: suggestion.label, type: suggestion.type, detail: suggestion.detail, info: suggestion.info };
}

function templateLinter(view: EditorView): Diagnostic[] {
  const text = view.state.doc.toString();
  return parseTemplate(text).errors.map((error) => {
    const from = Math.min(error.from, text.length);
    const to = Math.max(from + 1, Math.min(error.to, text.length));
    return { from, to: Math.min(to, text.length), severity: "error" as const, message: error.message };
  });
}

function scriptLinter(view: EditorView): Diagnostic[] {
  const text = view.state.doc.toString();
  return scriptProblems(text).map((problem) => {
    const from = Math.min(problem.from, text.length);
    const to = problem.to > problem.from ? Math.min(problem.to, text.length) : Math.min(from + 1, text.length);
    return {
      from,
      to: Math.max(from, to),
      severity: "error" as const,
      message: `Line ${problem.line}: ${problem.message}`,
    };
  });
}

function contentAttributes(
  id: string,
  ariaLabel: string | undefined,
  describedBy: string | undefined,
  invalid: boolean | undefined,
  multiline: boolean,
  labelId: string | null,
): Record<string, string> {
  const attributes: Record<string, string> = {
    id,
    spellcheck: "false",
    autocapitalize: "off",
    autocomplete: "off",
    "aria-multiline": multiline ? "true" : "false",
  };
  if (describedBy) attributes["aria-describedby"] = describedBy;
  if (invalid) attributes["aria-invalid"] = "true";
  if (ariaLabel) attributes["aria-label"] = ariaLabel;
  else if (labelId) attributes["aria-labelledby"] = labelId;
  else attributes["aria-label"] = multiline ? "Code editor" : "Expression editor";
  return attributes;
}

interface CompletionSources {
  expression: CompletionSource;
  script: CompletionSource;
}

function completionSourceExtension(language: ExpressionEditorProps["language"], completions: CompletionSources): Extension {
  return language === "expression"
    ? autocompletion({ override: [completions.expression], activateOnTyping: true })
    : javascriptLanguage.data.of({ autocomplete: completions.script });
}

interface SurfaceProps {
  id: string;
  value: string;
  language: ExpressionEditorProps["language"];
  multiline: boolean;
  ariaLabel?: string;
  describedBy?: string;
  invalid?: boolean;
  placeholderText: string;
  completions: CompletionSources;
  full: boolean;
  viewRef: MutableRefObject<EditorView | null>;
  onChange: (value: string) => void;
  onBlur: () => void;
  onEscape?: () => void;
}

/** One CodeMirror instance. The inline field and the full-size view never coexist. */
function EditorSurface({
  id, value, language, multiline, ariaLabel, describedBy, invalid, placeholderText,
  completions, full, viewRef, onChange, onBlur, onEscape,
}: SurfaceProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const localViewRef = useRef<EditorView | null>(null);
  const callbacksRef = useRef({ onChange, onBlur });
  const escapeRef = useRef(onEscape);
  const valueRef = useRef(value);
  const latestRef = useRef({ ariaLabel, describedBy, invalid, placeholderText, completions });
  const applyingExternalRef = useRef(false);
  const labelIdRef = useRef<string | null>(null);
  const attrsCompartment = useMemo(() => new Compartment(), []);
  const completionCompartment = useMemo(() => new Compartment(), []);

  useEffect(() => {
    callbacksRef.current = { onChange, onBlur };
    escapeRef.current = onEscape;
    valueRef.current = value;
    latestRef.current = { ariaLabel, describedBy, invalid, placeholderText, completions };
  });

  // Recreate the editor when its shape changes; ordinary typing stays in place.
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    const initial = latestRef.current;

    const label = !initial.ariaLabel
      ? Array.from(document.querySelectorAll("label")).find((candidate) => candidate.htmlFor === id) ?? null
      : null;
    if (label) {
      if (!label.id) label.id = `${id}-label`;
      labelIdRef.current = label.id;
    }
    const handleLabelClick = (event: Event) => {
      event.preventDefault();
      localViewRef.current?.focus();
    };
    label?.addEventListener("click", handleLabelClick);

    let view: EditorView | null = null;

    const listener = EditorView.updateListener.of((update) => {
      if (!update.docChanged || applyingExternalRef.current) return;
      callbacksRef.current.onChange(update.state.doc.toString());
    });

    const keyBindings = [
      {
        key: "Escape",
        run: (target: EditorView) => {
          if (escapeRef.current) escapeRef.current();
          else target.contentDOM.blur();
          return true;
        },
      },
      ...(multiline ? [] : [{ key: "Enter", run: () => true }]),
      ...defaultKeymap,
      ...historyKeymap,
    ];

    const extensions: Extension[] = [
      history(),
      drawSelection(),
      EditorView.lineWrapping,
      placeholder(initial.placeholderText),
      // The full-size editor lives in a modal dialog: tooltips inside the host
      // stay outside the aria-hidden area Radix puts around the rest of the page.
      tooltips({ parent: full ? host : document.body }),
      syntaxHighlighting(highlightStyle),
      keymap.of(keyBindings),
      attrsCompartment.of(
        EditorView.contentAttributes.of(
          contentAttributes(id, initial.ariaLabel, initial.describedBy, initial.invalid, multiline, labelIdRef.current),
        ),
      ),
      listener,
      EditorView.domEventHandlers({
        blur: () => {
          callbacksRef.current.onBlur();
          return false;
        },
      }),
      ...(multiline
        ? []
        : [
            EditorState.transactionFilter.of((transaction) => {
              if (!transaction.docChanged || !transaction.annotation(Transaction.userEvent)) return transaction;
              let newline = false;
              transaction.changes.iterChanges((_fromA, _toA, _fromB, _toB, inserted) => {
                if (inserted.toString().includes("\n")) newline = true;
              });
              return newline ? [] : transaction;
            }),
          ]),
    ];

    if (language === "expression") {
      extensions.push(
        templateLanguage,
        linter(templateLinter, { delay: 150 }),
        completionCompartment.of(completionSourceExtension(language, initial.completions)),
      );
    } else {
      extensions.push(
        javascript(),
        autocompletion(),
        linter(scriptLinter, { delay: 200 }),
        lintGutter(),
        lineNumbers(),
        completionCompartment.of(completionSourceExtension(language, initial.completions)),
      );
    }

    view = new EditorView({
      parent: host,
      state: EditorState.create({ doc: valueRef.current, extensions }),
    });
    localViewRef.current = view;
    viewRef.current = view;

    return () => {
      label?.removeEventListener("click", handleLabelClick);
      view?.destroy();
      if (localViewRef.current === view) localViewRef.current = null;
      if (viewRef.current === view) viewRef.current = null;
    };
  }, [attrsCompartment, completionCompartment, full, id, language, multiline, viewRef]);

  // Keep external value changes, such as undo or a reopened full-size view, in sync.
  useEffect(() => {
    const view = localViewRef.current;
    if (!view) return;
    const current = view.state.doc.toString();
    if (current === value) return;
    applyingExternalRef.current = true;
    try {
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: value },
        selection: { anchor: Math.min(view.state.selection.main.anchor, value.length) },
      });
    } finally {
      applyingExternalRef.current = false;
    }
  }, [value, language, multiline]);

  // Suggestion sources change when the workflow, run, or fields do.
  useEffect(() => {
    const view = localViewRef.current;
    if (!view) return;
    view.dispatch({
      effects: completionCompartment.reconfigure(completionSourceExtension(language, completions)),
    });
  }, [completionCompartment, completions, language]);

  // Update ARIA props without recreating the view, which would drop focus and IME state.
  useEffect(() => {
    const view = localViewRef.current;
    if (!view) return;
    const attrs = contentAttributes(id, ariaLabel, describedBy, invalid, multiline, labelIdRef.current);
    view.dispatch({
      effects: attrsCompartment.reconfigure(EditorView.contentAttributes.of(attrs)),
    });
  }, [attrsCompartment, id, ariaLabel, describedBy, invalid, multiline]);

  return <div ref={hostRef} className="h-full w-full" />;
}

function ItemPicker({ value, count, onChange, label }: {
  value: number;
  count: number;
  onChange: (index: number) => void;
  label: string;
}) {
  if (count <= 1) return null;
  return (
    <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
      <span>Item</span>
      <Input
        type="number"
        inputMode="numeric"
        aria-label={label}
        min={1}
        max={count}
        value={value + 1}
        className="h-6 w-14 px-1.5 text-xs tabular-nums"
        onChange={(event) => {
          const next = Number(event.currentTarget.value);
          if (Number.isInteger(next) && next >= 1 && next <= count) onChange(next - 1);
        }}
      />
      <span>of {count}</span>
    </span>
  );
}

function ResultValue({ label, children }: { label: ReactNode; children: ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-1 rounded-md border bg-background px-2 py-1.5">
      <span className="text-xs text-muted-foreground">{label}</span>
      {children}
    </div>
  );
}

function ErrorLine({ children }: { children: ReactNode }) {
  return (
    <span className="flex min-w-0 items-start gap-1.5 text-xs text-destructive">
      <CircleAlertIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />
      <span className="min-w-0 break-words">{children}</span>
    </span>
  );
}

/** The CodeMirror expression and JavaScript editors, loaded on demand by `ExpressionEditor`. */
export default function CodeEditor(props: ExpressionEditorProps) {
  const { id, value, onChange, onBlur, language, multiline, nodeId } = props;
  const ariaLabel = props["aria-label"];
  const describedBy = props["aria-describedby"];
  const invalid = props["aria-invalid"] === true;

  const sources = useContext(ExpressionSourcesContext);
  const routeWorkflowId = useRouteWorkflowId();
  const workflowId = sources.workflowId ?? routeWorkflowId;
  const queryClient = useQueryClient();
  const viewRef = useRef<EditorView | null>(null);

  const [itemIndex, setItemIndex] = useState(0);
  const [previewReply, setPreviewReply] = useState<Reply | null>(null);
  const [testReply, setTestReply] = useState<Reply | null>(null);
  const [fullSize, setFullSize] = useState(false);
  const fullSizeTriggerRef = useRef<HTMLButtonElement>(null);
  const [dragging, setDragging] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuFields, setMenuFields] = useState<Map<string, FieldInfo[]>>(new Map());
  const [menuLoading, setMenuLoading] = useState(false);
  const sequence = useRef(0);
  const testSequence = useRef(0);

  const workflowQuery = useQuery({
    queryKey: ["workflow", workflowId],
    queryFn: ({ signal }) => api.workflow(workflowId!, signal),
    enabled: Boolean(workflowId),
    retry: false,
  });

  const runQuery = useQuery({
    queryKey: ["expression-run", workflowId ?? "", nodeId, sources.runId ?? "latest"],
    enabled: Boolean(workflowId || sources.runId),
    staleTime: 10_000,
    retry: false,
    queryFn: async ({ signal }) => {
      if (sources.runId) {
        const run = await api.run(sources.runId, signal);
        return run.definition.nodes.some((node) => node.id === nodeId) ? { id: run.id, run } : null;
      }
      if (!workflowId) return null;
      const page = await api.runs({ workflow_id: workflowId, limit: 8 }, signal);
      for (const summary of page.runs) {
        if (signal.aborted) return null;
        const run = await api.run(summary.id, signal);
        if (run.definition.nodes.some((node) => node.id === nodeId)) return { id: run.id, run };
      }
      return null;
    },
  });

  const stepQuery = useQuery({
    queryKey: ["stepData", runQuery.data?.id, nodeId],
    queryFn: ({ signal }) => api.stepData(runQuery.data!.id, nodeId, signal),
    enabled: Boolean(runQuery.data?.id),
    retry: false,
  });

  const workflow = workflowQuery.data?.draft;
  const steps = useMemo(() => (workflow ? earlierSteps(workflow, nodeId) : NO_STEPS), [workflow, nodeId]);
  const inputItems = useMemo(() => flattenItems(stepQuery.data?.input), [stepQuery.data]);
  const currentFields = useMemo(() => fieldsOf(inputItems), [inputItems]);
  const itemCount = inputItems.length;
  const item = itemCount > 0 && itemIndex >= itemCount ? 0 : itemIndex;
  const runId = runQuery.data?.id;
  const runLoading = Boolean(workflowId || sources.runId) && runQuery.isLoading;

  const loadStepFields = useCallback(
    async (stepList: readonly WorkflowNode[], activeRunId: string | undefined): Promise<Map<string, FieldInfo[]>> => {
      const fields = new Map<string, FieldInfo[]>();
      if (!activeRunId || !stepList.length) return fields;
      await Promise.all(
        stepList.map(async (step) => {
          try {
            const data = await queryClient.fetchQuery({
              queryKey: ["stepData", activeRunId, step.id],
              queryFn: ({ signal }) => api.stepData(activeRunId, step.id, signal),
              staleTime: 30_000,
              retry: false,
            });
            fields.set(step.id, fieldsOf(flattenItems(data.output)));
          } catch {
            // Keep the step root suggestion even when its data could not be read.
          }
        }),
      );
      return fields;
    },
    [queryClient],
  );

  const completions = useMemo<CompletionSources>(() => {
    const source =
      (insideExpression: boolean): CompletionSource =>
      async (context: CompletionContext): Promise<CompletionResult | null> => {
        const doc = context.state.doc.toString();
        let token: { start: number; text: string };
        let from: number;
        if (insideExpression) {
          const segment = expressionAt(doc, context.pos);
          if (!segment) return null;
          const relative = pathToken(segment.source, context.pos - segment.contentFrom);
          token = relative;
          const justOpened = relative.text === "" && segment.source.slice(0, context.pos - segment.contentFrom).trim() === "";
          if (!wantsSuggestions(relative.text, context.explicit || justOpened)) return null;
          from = segment.contentFrom + relative.start;
        } else {
          const whole = pathToken(doc, context.pos);
          token = whole;
          if (!wantsSuggestions(whole.text, context.explicit)) return null;
          from = whole.start;
        }
        const wantsSteps = token.text === "" || "$steps".startsWith(token.text) || token.text.startsWith("$steps");
        const stepFields = wantsSteps ? await loadStepFields(steps, runId) : undefined;
        const suggestionSources: SuggestionSources = {
          currentFields,
          steps: wantsSteps ? steps.map((node) => ({ node })) : [],
          stepFields,
        };
        const options = filterSuggestions(suggestionsFor(suggestionSources), token.text).map(toCompletion);
        if (!options.length) return null;
        return { from, options, filter: false };
      };
    return { expression: source(true), script: source(false) };
  }, [currentFields, loadStepFields, runId, steps]);

  useEffect(() => {
    if (!menuOpen || !runId || !steps.length) return;
    let cancelled = false;
    void loadStepFields(steps, runId).then((fields) => {
      if (cancelled) return;
      setMenuFields(fields);
      setMenuLoading(false);
    });
    return () => {
      cancelled = true;
    };
  }, [menuOpen, steps, runId, loadStepFields]);

  const parsedTemplate = useMemo(
    () => (language === "expression" ? parseTemplate(value) : null),
    [language, value],
  );
  const localError = parsedTemplate?.errors[0]?.message;
  const hasExpression = language === "expression" && value.includes("{{");
  const previewKey = JSON.stringify([value, runId ?? null, item, nodeId]);
  const filledPreview = previewReply?.key === previewKey ? previewReply : null;
  const preview: PreviewState = !hasExpression
    ? { status: "idle" }
    : localError
      ? { status: "error", message: localError }
      : filledPreview
        ? filledPreview.status === "ok"
          ? { status: "ok", value: filledPreview.value }
          : { status: "error", message: filledPreview.message }
        : { status: "pending" };

  // Expression preview: debounce fast typing, and ignore replies from older requests.
  useEffect(() => {
    const current = ++sequence.current;
    if (language !== "expression" || !value.includes("{{") || localError || runLoading) return;
    const key = JSON.stringify([value, runId ?? null, item, nodeId]);
    const body: ExpressionPreviewRequest = { expression: value, item_index: item };
    if (runId) {
      body.run_id = runId;
      body.node_id = nodeId;
    }
    const timer = window.setTimeout(() => {
      api.previewExpression(body).then(
        (result) => {
          if (sequence.current !== current) return;
          setPreviewReply(result.ok ? { key, status: "ok", value: result.value } : { key, status: "error", message: result.message });
        },
        (error: unknown) => {
          if (sequence.current !== current) return;
          setPreviewReply({ key, status: "error", message: errorMessage(error) });
        },
      );
    }, PREVIEW_DELAY);
    return () => window.clearTimeout(timer);
  }, [language, value, localError, runId, runLoading, nodeId, item]);

  // Replies belong to the code and item they were requested for.
  useEffect(() => {
    testSequence.current++;
  }, [value, item, runId, nodeId]);

  const testKey = JSON.stringify([value, item, runId ?? null, nodeId]);
  const test: Reply = testReply?.key === testKey ? testReply : { key: testKey, status: "pending" };
  const testStatus = testReply?.key === testKey ? testReply.status : "idle";

  const runTest = useCallback(() => {
    const current = ++testSequence.current;
    const key = JSON.stringify([value, item, runId ?? null, nodeId]);
    setTestReply({ key, status: "pending" });
    const body: ExpressionPreviewRequest = {
      expression: `{{ (function(){\n${value}\n})() }}`,
      item_index: item,
    };
    if (runId) {
      body.run_id = runId;
      body.node_id = nodeId;
    }
    api.previewExpression(body).then(
      (result) => {
        if (testSequence.current !== current) return;
        setTestReply(
          result.ok
            ? { key, status: "ok", value: result.value }
            : { key, status: "error", message: adjustScriptTestMessage(result.message) },
        );
      },
      (error: unknown) => {
        if (testSequence.current !== current) return;
        setTestReply({ key, status: "error", message: errorMessage(error) });
      },
    );
  }, [value, item, runId, nodeId]);

  const problems = useMemo(() => (language === "javascript" ? scriptProblems(value) : []), [language, value]);

  const insertExpression = useCallback((expression: string) => {
    const view = viewRef.current;
    if (!view) return;
    insertAtCursor(view, expression, language);
  }, [language]);

  const onDragOver = (event: DragEvent<HTMLDivElement>) => {
    if (!hasPathDrag(event.dataTransfer)) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "copy";
    setDragging(true);
  };
  const onDragLeave = (event: DragEvent<HTMLDivElement>) => {
    if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
    setDragging(false);
  };
  const onDrop = (event: DragEvent<HTMLDivElement>) => {
    setDragging(false);
    const path = parseDraggedPath(event.dataTransfer?.getData(PATH_MIME) ?? null);
    if (!path) return;
    const view = viewRef.current;
    if (!view) return;
    event.preventDefault();
    let position: number | undefined;
    try {
      position = view.posAtCoords({ x: event.clientX, y: event.clientY }) ?? undefined;
    } catch {
      // Layout is unavailable in tests; insert at the cursor instead.
    }
    insertAtCursor(view, fieldExpression("$json", path), language, position);
  };

  const onMenuOpenChange = (open: boolean) => {
    setMenuOpen(open);
    if (open) {
      setMenuFields(new Map());
      setMenuLoading(Boolean(runId && steps.length));
    }
  };

  const placeholderText = language === "javascript" ? "// Write JavaScript that returns an object" : "Text or {{ $json.field }}";
  const surface = (surfaceId: string, full: boolean) => (
    <EditorSurface
      id={surfaceId}
      value={value}
      language={language}
      multiline={multiline}
      ariaLabel={full ? "JavaScript editor" : ariaLabel}
      describedBy={full ? undefined : describedBy}
      invalid={full ? undefined : invalid}
      placeholderText={placeholderText}
      completions={completions}
      full={full}
      viewRef={viewRef}
      onChange={onChange}
      onBlur={onBlur}
      onEscape={full ? () => setFullSize(false) : undefined}
    />
  );

  const expressionResult = language === "expression" && preview.status !== "idle" && (
    <div role="status" aria-live="polite" aria-atomic="true" className="flex min-w-0 flex-col gap-1">
      <ResultValue
        label={
          <span className="flex flex-wrap items-center gap-2">
            <span>Result</span>
            <ItemPicker value={item} count={itemCount} onChange={setItemIndex} label="Preview item" />
            {preview.status === "pending" && <span>Checking…</span>}
          </span>
        }
      >
        {preview.status === "ok" && preview.value !== undefined && (
          <pre className="max-h-40 overflow-auto font-mono text-xs whitespace-pre-wrap break-words">{formatValue(preview.value)}</pre>
        )}
        {preview.status === "error" && <ErrorLine>{preview.message}</ErrorLine>}
      </ResultValue>
    </div>
  );

  const scriptResult = language === "javascript" && (
    <div className="flex min-w-0 flex-col gap-2">
      {problems.length > 0 && (
        <ul aria-label="Script problems" className="flex flex-col gap-1">
          {problemLines(problems).map((line) => (
            <li key={line}>
              <ErrorLine>{line}</ErrorLine>
            </li>
          ))}
        </ul>
      )}
      {testStatus !== "idle" && (
        <div role="status" aria-live="polite" aria-atomic="true">
          <ResultValue label="Test result">
            {testStatus === "pending" && <span className="text-xs text-muted-foreground">Testing script…</span>}
            {testStatus === "ok" && test.value !== undefined && (
              <pre className="max-h-48 overflow-auto font-mono text-xs whitespace-pre-wrap break-words">{formatValue(test.value)}</pre>
            )}
            {testStatus === "error" && <ErrorLine>{test.message}</ErrorLine>}
          </ResultValue>
        </div>
      )}
    </div>
  );

  const testControls = (
    <div className="flex flex-wrap items-center gap-1">
      <ItemPicker value={item} count={itemCount} onChange={setItemIndex} label="Test item" />
      <Button type="button" variant="ghost" size="xs" onClick={runTest} loading={testStatus === "pending"}>
        Test script
      </Button>
      {!fullSize && (
        <Button ref={fullSizeTriggerRef} type="button" variant="ghost" size="xs" onClick={() => setFullSize(true)} title="Open the full-size editor">
          <Maximize2Icon aria-hidden />
          Full size
        </Button>
      )}
    </div>
  );

  return (
    <div className="flex min-w-0 flex-col gap-1">
      {!fullSize && (
        <div
          className={cn(
            "ip-code",
            language === "javascript" ? "ip-code-script" : multiline ? "ip-code-multiline" : "ip-code-single",
            dragging && "ip-code-drop",
          )}
          data-invalid={invalid ? "true" : undefined}
          onDragOver={onDragOver}
          onDragLeave={onDragLeave}
          onDragEnd={() => setDragging(false)}
          onDrop={onDrop}
        >
          {surface(id, false)}
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
        <span className="text-xs text-muted-foreground">Press Esc or Tab to leave the editor.</span>
        <div className="flex flex-wrap items-center gap-1">
          <DropdownMenu open={menuOpen} onOpenChange={onMenuOpenChange} modal={false}>
            <DropdownMenuTrigger asChild>
              <Button type="button" variant="ghost" size="xs" title="Insert data">
                <BracesIcon aria-hidden />
                Insert data
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="max-h-80 w-80 max-w-[calc(100vw-24px)] overflow-y-auto">
              <DropdownMenuLabel>Variables</DropdownMenuLabel>
              <DropdownMenuGroup>
                {DATA_VARIABLES.map((suggestion) => (
                  <DropdownMenuItem
                    key={suggestion.label}
                    className="font-mono text-xs"
                    onSelect={() => {
                      insertExpression(suggestion.label);
                      setMenuOpen(false);
                    }}
                  >
                    <span>{suggestion.label}</span>
                    <span className="ml-auto pl-3 font-sans text-xs text-muted-foreground">{suggestion.detail}</span>
                  </DropdownMenuItem>
                ))}
              </DropdownMenuGroup>
              <DropdownMenuSeparator />
              <DropdownMenuLabel>Current item</DropdownMenuLabel>
              <DropdownMenuGroup>
                {currentFields.length === 0 ? (
                  <DropdownMenuItem disabled>No run data yet. Run the step to see its fields.</DropdownMenuItem>
                ) : (
                  currentFields.map((field) => {
                    const label = fieldExpression("$json", field.path);
                    return (
                      <DropdownMenuItem
                        key={label}
                        className="font-mono text-xs"
                        onSelect={() => {
                          insertExpression(label);
                          setMenuOpen(false);
                        }}
                      >
                        <span>{label}</span>
                      </DropdownMenuItem>
                    );
                  })
                )}
              </DropdownMenuGroup>
              {steps.length > 0 && (
                <>
                  <DropdownMenuSeparator />
                  <DropdownMenuLabel>Steps before this one</DropdownMenuLabel>
                  {menuLoading && <DropdownMenuItem disabled>Loading fields…</DropdownMenuItem>}
                  {steps.map((step) => {
                    const root = `$steps.${step.id}.json`;
                    const fields = menuFields.get(step.id) ?? [];
                    return (
                      <DropdownMenuGroup key={step.id}>
                        <DropdownMenuLabel className="pl-4 font-normal text-muted-foreground">
                          {step.name}
                        </DropdownMenuLabel>
                        <DropdownMenuItem
                          className="font-mono text-xs"
                          onSelect={() => {
                            insertExpression(root);
                            setMenuOpen(false);
                          }}
                        >
                          <span>{root}</span>
                        </DropdownMenuItem>
                        {fields.slice(0, 30).map((field) => {
                          const label = fieldExpression(root, field.path);
                          return (
                            <DropdownMenuItem
                              key={label}
                              className="font-mono text-xs"
                              onSelect={() => {
                                insertExpression(label);
                                setMenuOpen(false);
                              }}
                            >
                              <span>{label}</span>
                            </DropdownMenuItem>
                          );
                        })}
                      </DropdownMenuGroup>
                    );
                  })}
                </>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
          {language === "javascript" && !fullSize && testControls}
        </div>
      </div>

      {!fullSize && expressionResult}
      {!fullSize && scriptResult}

      <Dialog open={fullSize} onOpenChange={setFullSize}>
        {fullSize && (
          <DialogContent
            className="flex h-[calc(100dvh-16px)] w-[calc(100vw-16px)] max-w-none flex-col gap-0 overflow-hidden p-0 sm:h-[calc(100dvh-32px)] sm:w-[calc(100vw-32px)] sm:max-w-none"
            onOpenAutoFocus={(event) => {
              event.preventDefault();
              setTimeout(() => viewRef.current?.focus(), 0);
            }}
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              fullSizeTriggerRef.current?.focus();
            }}
          >
            <div className="flex shrink-0 flex-col gap-1 border-b p-4 pr-12">
              <DialogTitle className="text-lg">JavaScript editor</DialogTitle>
              <DialogDescription className="text-xs text-muted-foreground">
                Edit and test the whole script. Press Esc to close this view.
              </DialogDescription>
            </div>
            <div className="flex min-h-0 flex-1 flex-col gap-2 p-4">
              <div
                className={cn("ip-code ip-code-script ip-code-full min-h-0 flex-1", dragging && "ip-code-drop")}
                onDragOver={onDragOver}
                onDragLeave={onDragLeave}
                onDragEnd={() => setDragging(false)}
                onDrop={onDrop}
              >
                {surface(`${id}-full`, true)}
              </div>
              <div className="flex shrink-0 flex-wrap items-center justify-end gap-1">
                {testControls}
              </div>
              {scriptResult}
            </div>
          </DialogContent>
        )}
      </Dialog>
    </div>
  );
}

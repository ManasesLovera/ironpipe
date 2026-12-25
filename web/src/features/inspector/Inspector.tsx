import {
  BoxIcon, CalendarClockIcon, ClockIcon, CodeIcon, Columns3Icon, EllipsisVerticalIcon, FileTextIcon, FilterIcon,
  GitBranchIcon, GitForkIcon, GlobeIcon, MergeIcon, MessageSquareIcon, OctagonXIcon, PenLineIcon, PlayIcon,
  SendIcon, SparklesIcon, SplitIcon, TriangleAlertIcon, WebhookIcon, WorkflowIcon, XIcon,
  type LucideIcon,
} from "lucide-react";
import { useCallback, useId, useState, useSyncExternalStore } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { DataViewer } from "@/features/data-viewer";
import type { Issue, NodeDescriptor, PortMap, WorkflowNode } from "@/lib/api";
import { browserTimezone } from "@/lib/format";

import { FormContext } from "./context";
import { PlainExpressionEditor } from "./controls";
import { DefaultCredentialForm } from "./credential";
import { CurlImport } from "./CurlImport";
import { ParamForm } from "./ParamForm";
import { validateParams } from "./params";
import { StepSettings } from "./StepSettings";
import type { InspectorComponents } from "./types";

/** Descriptor icon names; unknown ones get a box, without bundling every icon. */
const ICONS: Record<string, LucideIcon> = {
  "calendar-clock": CalendarClockIcon, clock: ClockIcon, code: CodeIcon, "file-text": FileTextIcon, filter: FilterIcon,
  "git-branch": GitBranchIcon, "git-fork": GitForkIcon, globe: GlobeIcon, merge: MergeIcon,
  "message-square": MessageSquareIcon, "octagon-x": OctagonXIcon, "pen-line": PenLineIcon, play: PlayIcon,
  send: SendIcon, sparkles: SparklesIcon, split: SplitIcon, "triangle-alert": TriangleAlertIcon,
  webhook: WebhookIcon, workflow: WorkflowIcon,
};

export interface InspectorProps {
  node: WorkflowNode;
  descriptor: NodeDescriptor;
  /** Called on every change that can be stored, so the caller can save automatically. */
  onChange: (node: WorkflowNode) => void;
  /** Closes the inspector. */
  onClose: () => void;
  /** The workflow's timezone, for schedules. */
  timezone?: string;
  /** Problems reported by the server; those of other steps are ignored. */
  issues?: Issue[];
  /** Data of the last run; `null` when there is none. */
  input?: PortMap | null;
  output?: PortMap | null;
  onTest?: () => void;
  testing?: boolean;
  onDuplicate?: () => void;
  onDelete?: () => void;
  components?: InspectorComponents;
}

/** DESIGN.md: below this width the inspector is a full-height sheet. */
const NARROW = "(max-width: 899px)";

function subscribeNarrow(notify: () => void) {
  const media = window.matchMedia(NARROW);
  media.addEventListener("change", notify);
  return () => media.removeEventListener("change", notify);
}

/**
 * Settings and data of the selected step. On a desktop it fills its container and
 * can open a wide view; on small screens it is a sheet.
 */
export function Inspector(props: InspectorProps) {
  const narrow = useSyncExternalStore(subscribeNarrow, () => window.matchMedia(NARROW).matches);
  const [wide, setWide] = useState(false);
  const title = `${props.node.name} settings`;
  // Remounting per step drops the half-typed text and touched state of the previous one.
  const body = (isWide: boolean) => (
    <Panel key={props.node.id} {...props} wide={isWide} onWide={narrow ? undefined : setWide} />
  );

  if (narrow) {
    return (
      <Sheet open onOpenChange={(open) => !open && props.onClose()}>
        <SheetContent showCloseButton={false} className="gap-0 bg-panel data-[side=right]:w-full data-[side=right]:sm:max-w-none">
          <SheetTitle className="sr-only">{title}</SheetTitle>
          <SheetDescription className="sr-only">Settings, input, and output of this step.</SheetDescription>
          {body(false)}
        </SheetContent>
      </Sheet>
    );
  }
  if (wide) {
    return (
      <Dialog open onOpenChange={setWide}>
        <DialogContent showCloseButton={false} className="flex h-[calc(100dvh-32px)] w-[calc(100vw-32px)] max-w-none flex-col gap-0 overflow-hidden bg-panel p-0 sm:max-w-none">
          <DialogTitle className="sr-only">{title}</DialogTitle>
          <DialogDescription className="sr-only">Input, settings, and output side by side.</DialogDescription>
          {body(true)}
        </DialogContent>
      </Dialog>
    );
  }
  return (
    <aside aria-label={title} className="flex h-full min-h-0 flex-col bg-panel">
      {body(false)}
    </aside>
  );
}

function Panel({
  node, descriptor, onChange, onClose, timezone = browserTimezone(), issues = [], input = null, output = null,
  onTest, testing, onDuplicate, onDelete, components, wide, onWide,
}: InspectorProps & { wide: boolean; onWide?: (wide: boolean) => void }) {
  const [name, setName] = useState<string | null>(null);
  const [touched, setTouched] = useState<ReadonlySet<string>>(new Set());
  const [showAll, setShowAll] = useState(false);
  const [invalid, setInvalidState] = useState<Readonly<Record<string, string>>>({});
  const [tab, setTab] = useState("settings");
  const [imports, setImports] = useState(0);
  const nameId = useId();

  const touch = useCallback((path: string) => setTouched((old) => (old.has(path) ? old : new Set(old).add(path))), []);
  const setInvalid = useCallback((id: string, message: string | null) => {
    setInvalidState((old) => {
      if ((old[id] ?? null) === message) return old;
      const next = { ...old };
      if (message === null) delete next[id];
      else next[id] = message;
      return next;
    });
  }, []);

  const problems = validateParams(descriptor.params, node.params);
  const mine = issues.filter((issue) => issue.node_id === node.id);
  const errorFor = (path: string) =>
    mine.find((issue) => issue.path.replace(/^nodes\[\d+\]\.params\./, "") === path)?.message ??
    (showAll || touched.has(path) ? problems[path] : undefined);
  const blocked = Object.keys(problems).length > 0 || Object.keys(invalid).length > 0;

  const test = () => {
    if (!blocked) return onTest?.();
    setShowAll(true);
    setTab("settings");
  };

  const Icon = ICONS[descriptor.icon] ?? BoxIcon;
  const settings = (
    <div className="flex flex-col gap-4 p-4">
      <p className="text-xs text-muted-foreground">{descriptor.description}</p>
      {mine.length > 0 && (
        <ul aria-label="Problems" className="text-xs text-destructive">
          {mine.map((issue) => (
            <li key={`${issue.path}:${issue.message}`}>{issue.message}</li>
          ))}
        </ul>
      )}
      {showAll && blocked && (
        <p role="alert" className="text-xs text-destructive">Fix the marked fields before testing this step.</p>
      )}
      {descriptor.type === "action.http" && (
        <CurlImport
          onImport={(params) => {
            onChange({ ...node, params });
            setImports((n) => n + 1);
          }}
        />
      )}
      <ParamForm key={imports} fields={descriptor.params} params={node.params} onChange={(params) => onChange({ ...node, params })} />
      <details className="border-t pt-4">
        <summary className="cursor-pointer text-sm font-medium">Step settings</summary>
        <div className="mt-4 flex flex-col gap-4">
          <StepSettings node={node} onChange={onChange} />
        </div>
      </details>
    </div>
  );
  const inputView = <DataViewer label="Input" data={input} />;
  const outputView = <DataViewer label="Output" data={output} />;
  const column = "flex min-h-0 min-w-0 flex-col";

  return (
    <FormContext.Provider
      value={{
        nodeId: node.id,
        timezone: typeof node.params.timezone === "string" && node.params.timezone ? node.params.timezone : timezone,
        ExpressionEditor: components?.ExpressionEditor ?? PlainExpressionEditor,
        CredentialForm: components?.CredentialForm ?? DefaultCredentialForm,
        errorFor,
        touch,
        setInvalid,
      }}
    >
      <header className="flex shrink-0 items-center gap-2 border-b p-2">
        <span className="flex size-8 shrink-0 items-center justify-center rounded-sm bg-hover">
          <Icon aria-hidden className="size-[18px]" />
        </span>
        <label htmlFor={nameId} className="sr-only">Step name</label>
        <Input
          id={nameId}
          className="min-w-0 flex-1 font-semibold"
          value={name ?? node.name}
          onChange={(e) => {
            setName(e.currentTarget.value);
            // A blank name is never stored; leaving the field restores the old one.
            if (e.currentTarget.value.trim()) onChange({ ...node, name: e.currentTarget.value });
          }}
          onBlur={() => setName(null)}
        />
        {onWide && (
          <Button variant="ghost" size="icon" aria-label="Wide view" title="Wide view" aria-pressed={wide} onClick={() => onWide(!wide)}>
            <Columns3Icon aria-hidden />
          </Button>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant="ghost" size="icon" aria-label="Step actions" title="Step actions">
              <EllipsisVerticalIcon aria-hidden />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            {onDuplicate && <DropdownMenuItem onSelect={onDuplicate}>Duplicate</DropdownMenuItem>}
            <DropdownMenuItem onSelect={() => onChange({ ...node, disabled: !node.disabled })}>
              {node.disabled ? "Enable" : "Disable"}
            </DropdownMenuItem>
            {onDelete && <DropdownMenuItem variant="destructive" onSelect={onDelete}>Delete</DropdownMenuItem>}
          </DropdownMenuContent>
        </DropdownMenu>
        <Button variant="ghost" size="icon" aria-label="Close inspector" title="Close inspector" onClick={onClose}>
          <XIcon aria-hidden />
        </Button>
      </header>

      {wide ? (
        <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_minmax(280px,400px)_minmax(0,1fr)] grid-rows-[minmax(0,1fr)] divide-x">
          <section aria-label="Input" className={column}>{inputView}</section>
          <section aria-label="Settings" className={`${column} overflow-y-auto`}>{settings}</section>
          <section aria-label="Output" className={column}>{outputView}</section>
        </div>
      ) : (
        <Tabs value={tab} onValueChange={setTab} className="min-h-0 flex-1 gap-0">
          <TabsList variant="line" className="mx-2 my-1">
            <TabsTrigger value="settings">Settings</TabsTrigger>
            <TabsTrigger value="input">Input</TabsTrigger>
            <TabsTrigger value="output">Output</TabsTrigger>
          </TabsList>
          {/* Kept mounted so half-typed text survives a look at the data. */}
          <TabsContent value="settings" forceMount className="min-h-0 overflow-y-auto data-[state=inactive]:hidden">{settings}</TabsContent>
          <TabsContent value="input" className={column}>{inputView}</TabsContent>
          <TabsContent value="output" className={column}>{outputView}</TabsContent>
        </Tabs>
      )}

      {onTest && (
        <footer className="flex shrink-0 justify-end border-t p-2">
          <Button onClick={test} loading={testing}>Test step</Button>
        </footer>
      )}
    </FormContext.Provider>
  );
}

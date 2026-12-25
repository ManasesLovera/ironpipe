import { InboxIcon, PlusIcon, TrashIcon } from "lucide-react";
import { useState, type ReactNode } from "react";
import { toast } from "sonner";

import { CommandMenu } from "@/components/app/CommandMenu";
import { QueryError } from "@/components/app/QueryError";
import { ThemeMenu } from "@/components/app/ThemeMenu";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { DataTable } from "@/components/ui/data-table";
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { EmptyState } from "@/components/ui/empty-state";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { PageHeader } from "@/components/ui/page-header";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { Loading } from "@/components/ui/spinner";
import { StatusLabel, type Status } from "@/components/ui/status-label";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useCommands, type Command } from "@/lib/commands";
import { formatDuration } from "@/lib/format";

const STATUSES: Status[] = [
  "not_run", "queued", "running", "success", "failed", "waiting", "cancelled", "disabled", "needs_setup",
];

const RUNS: { id: string; name: string; status: Status; ms: number }[] = [
  { id: "1", name: "Support chatbot", status: "success", ms: 1420 },
  { id: "2", name: "Daily sales report", status: "failed", ms: 64_000 },
  { id: "3", name: "Order webhook", status: "running", ms: 310 },
];

const SAMPLE_COMMANDS: Command[] = [
  { id: "gallery:toast", label: "Show a toast", group: "Gallery", run: () => toast.success("Workflow published") },
];

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title} className="mb-8">
      <h2 className="mb-4 text-xl font-semibold">{title}</h2>
      <div className="flex flex-wrap items-start gap-4">{children}</div>
    </section>
  );
}

/** Component gallery, available only in development. */
export function Gallery() {
  const [commandsOpen, setCommandsOpen] = useState(false);
  useCommands(SAMPLE_COMMANDS);

  return (
    <main className="mx-auto max-w-5xl px-4 py-8">
      <PageHeader title="Component gallery" description="Every shared component and its states." actions={<ThemeMenu />} />

      <Section title="Buttons">
        <Button>Primary</Button>
        <Button variant="outline">Default</Button>
        <Button variant="ghost">Ghost</Button>
        <Button variant="destructive">
          <TrashIcon aria-hidden />
          Danger
        </Button>
        <Button disabled>Disabled</Button>
        <Button loading>Saving</Button>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button variant="outline" size="icon" aria-label="Add step">
              <PlusIcon aria-hidden />
            </Button>
          </TooltipTrigger>
          <TooltipContent>Add step</TooltipContent>
        </Tooltip>
      </Section>

      <Section title="Form fields">
        <div className="grid w-full gap-4 sm:grid-cols-2">
          <Field label="Name" hint="Shown in the workflow list.">
            {(control) => <Input {...control} placeholder="Support chatbot" />}
          </Field>
          <Field label="URL" error="Enter a URL.">
            {(control) => <Input {...control} />}
          </Field>
          <Field label="Notes">{(control) => <Textarea {...control} />}</Field>
          <Field label="Method">
            {(control) => (
              <Select defaultValue="GET">
                <SelectTrigger {...control} className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="GET">GET</SelectItem>
                  <SelectItem value="POST">POST</SelectItem>
                </SelectContent>
              </Select>
            )}
          </Field>
          <Field label="Disabled">{(control) => <Input {...control} disabled value="Read only" />}</Field>
        </div>
        <Label>
          <Checkbox defaultChecked /> Save successful runs
        </Label>
        <Label>
          <Switch defaultChecked /> Active
        </Label>
        <Label>
          <Switch /> Inactive
        </Label>
      </Section>

      <Section title="Status">
        {STATUSES.map((status) => (
          <StatusLabel key={status} status={status} badge />
        ))}
        <Badge variant="outline">3 items</Badge>
      </Section>

      <Section title="Overlays">
        <Dialog>
          <DialogTrigger asChild>
            <Button variant="outline">Open dialog</Button>
          </DialogTrigger>
          <DialogContent>
            <DialogTitle>Publish workflow</DialogTitle>
            <DialogDescription>Published workflows respond to their triggers.</DialogDescription>
          </DialogContent>
        </Dialog>
        <ConfirmDialog
          trigger={<Button variant="destructive">Delete workflow</Button>}
          title="Delete Support chatbot?"
          description="Its triggers stop and it leaves the list."
          confirmLabel="Delete workflow"
          onConfirm={() => void toast.success("Workflow deleted")}
        />
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant="outline">Actions</Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent className="w-40">
            <DropdownMenuItem>Duplicate</DropdownMenuItem>
            <DropdownMenuItem>Export</DropdownMenuItem>
            <DropdownMenuItem variant="destructive">Delete</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <Popover>
          <PopoverTrigger asChild>
            <Button variant="outline">Open popover</Button>
          </PopoverTrigger>
          <PopoverContent aria-label="Details">A short explanation.</PopoverContent>
        </Popover>
        <Sheet>
          <SheetTrigger asChild>
            <Button variant="outline">Open sheet</Button>
          </SheetTrigger>
          <SheetContent>
            <SheetHeader>
              <SheetTitle>Inspector</SheetTitle>
              <SheetDescription>Settings for the selected step.</SheetDescription>
            </SheetHeader>
          </SheetContent>
        </Sheet>
        <Button variant="outline" onClick={() => setCommandsOpen(true)}>
          Open commands
        </Button>
        <Button variant="outline" onClick={() => toast.success("Workflow published")}>
          Show toast
        </Button>
        <CommandMenu open={commandsOpen} onOpenChange={setCommandsOpen} />
      </Section>

      <Section title="Tabs and panels">
        <Tabs defaultValue="settings" className="w-full">
          <TabsList aria-label="Step">
            <TabsTrigger value="settings">Settings</TabsTrigger>
            <TabsTrigger value="input">Input</TabsTrigger>
            <TabsTrigger value="output">Output</TabsTrigger>
          </TabsList>
          <TabsContent value="settings">Step settings</TabsContent>
          <TabsContent value="input">Step input</TabsContent>
          <TabsContent value="output">Step output</TabsContent>
        </Tabs>
        <ResizablePanelGroup className="h-24! rounded-lg border bg-panel">
          <ResizablePanel className="p-4">Canvas</ResizablePanel>
          <ResizableHandle withHandle aria-label="Resize inspector" />
          <ResizablePanel className="p-4">Inspector</ResizablePanel>
        </ResizablePanelGroup>
      </Section>

      <Section title="Data table">
        <div className="w-full">
          <DataTable
            label="Runs"
            rows={RUNS}
            rowKey={(run) => run.id}
            empty={<EmptyState title="No runs yet" />}
            columns={[
              { id: "name", header: "Workflow", cell: (run) => run.name, sortValue: (run) => run.name },
              { id: "status", header: "Status", cell: (run) => <StatusLabel status={run.status} /> },
              { id: "ms", header: "Duration", cell: (run) => formatDuration(run.ms), sortValue: (run) => run.ms },
            ]}
          />
        </div>
      </Section>

      <Section title="Empty, loading, and error">
        <div className="grid w-full gap-4 md:grid-cols-3">
          <div className="rounded-lg border bg-panel">
            <EmptyState
              icon={InboxIcon}
              title="No workflows yet"
              description="Create one to get started."
              action={<Button variant="outline">New workflow</Button>}
            />
          </div>
          <div className="rounded-lg border bg-panel">
            <Loading label="Loading runs" />
          </div>
          <div className="rounded-lg border bg-panel">
            <QueryError error={new Error("The runs could not be loaded. Try again.")} onRetry={() => {}} />
          </div>
        </div>
      </Section>
    </main>
  );
}

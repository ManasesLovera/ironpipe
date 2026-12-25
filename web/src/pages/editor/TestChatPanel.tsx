import { CircleAlertIcon, ExternalLinkIcon, LoaderCircleIcon, SendIcon } from "lucide-react";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { isActive, type LiveState, type StartOutcome } from "@/features/run-live";
import { api } from "@/lib/api";
import type { JsonObject, PortMap, RunDetail } from "@/lib/api/types";
import { cn } from "@/lib/utils";

type ChatMessage =
  | { id: number; role: "visitor"; text: string }
  | { id: number; role: "assistant"; text: string }
  | { id: number; role: "error"; text: string };

/** Reads the reply text from a step's output item. */
export function replyText(json: JsonObject): string {
  for (const key of ["reply", "text", "message", "output", "content", "response"]) {
    const value = json[key];
    if (typeof value === "string" && value.trim()) return value;
  }
  const strings = Object.values(json).filter((value): value is string => typeof value === "string" && value.trim().length > 0);
  if (strings.length === 1) return strings[0]!;
  return JSON.stringify(json);
}

function portsWithItems(output: PortMap | null): PortMap {
  return output ?? {};
}

/** The text to show for a finished chat run. */
export async function readChatReply(detail: RunDetail): Promise<string> {
  const steps = [...detail.steps].sort((a, b) => b.seq - a.seq);
  const withOutput = steps.find((step) => step.status === "success" && Object.values(step.item_counts).some((n) => n > 0));
  if (!withOutput) return "The workflow finished without a reply.";
  const data = await api.stepData(detail.id, withOutput.node_id);
  const ports = portsWithItems(data.output);
  const items = ports.main ?? Object.values(ports).find((list) => list.length > 0);
  const item = items?.[0];
  if (!item) return "The workflow finished without a reply.";
  return replyText(item.json);
}

export interface TestChatPanelProps {
  chatTrigger: { id: string; name: string; path: string };
  live: LiveState;
  onSend: (text: string, triggerNode: string, session: string) => Promise<StartOutcome>;
  onClose: () => void;
}

/** A fresh chat session ID, matching the public chat page. */
export function newChatSession(): string {
  try {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") return crypto.randomUUID();
  } catch {
    // Older browsers without randomUUID fall through.
  }
  return `session-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

/** A visitor chat beside the canvas; each message starts a draft run. */
export function TestChatPanel({ chatTrigger, live, onSend, onClose }: TestChatPanelProps) {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [text, setText] = useState("");
  const [session, setSession] = useState(newChatSession);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pendingRunId, setPendingRunId] = useState<string | null>(null);
  const nextId = useRef(1);
  const alive = useRef(true);
  const resolving = useRef<string | null>(null);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const add = (role: ChatMessage["role"], value: string) => {
    const id = nextId.current++;
    setMessages((old) => [...old, { id, role, text: value }]);
  };

  const active =
    pendingRunId !== null && live.runId === pendingRunId && isActive(live.status) && !live.resultUnavailable;

  useEffect(() => {
    const runId = pendingRunId;
    if (!runId || live.runId !== runId) return;
    if (!live.status) return;
    if (isActive(live.status) && !live.resultUnavailable) return;
    if (resolving.current === runId) return;
    resolving.current = runId;
    void (async () => {
      if (live.resultUnavailable) {
        resolving.current = null;
        await Promise.resolve();
        if (!alive.current) return;
        add(
          "error",
          "The run ended, but its reply is not available. This workflow does not keep every finished run; set Save runs to save every run to read replies here.",
        );
        setPendingRunId((current) => (current === runId ? null : current));
        return;
      }
      try {
        const detail = live.detail?.id === runId ? live.detail : await api.run(runId);
        if (!alive.current) return;
        if (detail.status === "failed" || detail.status === "cancelled") {
          const message =
            detail.error?.error.message ??
            (detail.status === "cancelled" ? "The run was cancelled." : "The run failed.");
          add("error", message);
        } else {
          const reply = await readChatReply(detail);
          if (!alive.current) return;
          add("assistant", reply);
        }
      } catch (cause) {
        if (!alive.current) return;
        const message = cause instanceof Error ? cause.message : "Couldn't read the reply. Try again.";
        add("error", message);
      } finally {
        if (resolving.current === runId) resolving.current = null;
        if (alive.current) setPendingRunId((current) => (current === runId ? null : current));
      }
    })();
  }, [live.detail, live.resultUnavailable, live.runId, live.status, pendingRunId]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const value = text.trim();
    if (!value || sending || pendingRunId !== null) return;
    setSending(true);
    setError(null);
    try {
      const outcome = await onSend(value, chatTrigger.id, session);
      if (!alive.current) return;
      if (!outcome.ok) {
        setError(outcome.message);
        return;
      }
      add("visitor", value);
      setText("");
      setPendingRunId(outcome.runId);
    } finally {
      if (alive.current) setSending(false);
    }
  }

  const publicUrl = `/chat/${chatTrigger.path.split("/").map(encodeURIComponent).join("/")}`;

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent side="right" className="gap-0 data-[side=right]:w-full data-[side=right]:sm:max-w-md">
        <SheetHeader className="border-b px-4 py-4">
          <div className="flex items-start justify-between gap-2 pr-8">
            <div className="min-w-0">
              <SheetTitle>Test chat</SheetTitle>
              <SheetDescription>
                Messages go to {chatTrigger.name} as a visitor.
              </SheetDescription>
            </div>
            {messages.length > 0 ? (
              <Button
                variant="ghost"
                size="sm"
                disabled={pendingRunId !== null}
                onClick={() => {
                  setMessages([]);
                  setError(null);
                  setSession(newChatSession());
                }}
              >
                New conversation
              </Button>
            ) : null}
          </div>
          <a
            href={publicUrl}
            target="_blank"
            rel="noreferrer"
            className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground underline underline-offset-4 hover:text-foreground"
          >
            Open public chat page
            <ExternalLinkIcon aria-hidden className="size-3.5" />
          </a>
        </SheetHeader>

        <div
          role="log"
          aria-live="polite"
          aria-label="Chat messages"
          className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto bg-background p-4"
        >
          {messages.length === 0 ? (
            <p className="m-auto max-w-xs text-center text-sm text-muted-foreground">
              Send a message to start a test conversation. Each message runs the saved draft.
            </p>
          ) : null}
          {messages.map((message) => (
            <div
              key={message.id}
              className={cn(
                "max-w-[85%] rounded-lg px-3 py-2 text-sm break-words",
                message.role === "visitor" && "self-end bg-primary text-primary-foreground",
                message.role === "assistant" && "self-start bg-muted text-foreground",
                message.role === "error" && "inline-flex items-start gap-1.5 self-start text-xs text-failed",
              )}
            >
              {message.role === "error" ? <CircleAlertIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" /> : null}
              <span>{message.text}</span>
            </div>
          ))}
          {active ? (
            <p role="status" className="inline-flex items-center gap-1.5 self-start text-xs text-muted-foreground">
              <LoaderCircleIcon aria-hidden className="size-3.5 motion-safe:animate-spin" />
              Waiting for reply…
            </p>
          ) : null}
        </div>

        <form onSubmit={(event) => void submit(event)} className="flex shrink-0 flex-col gap-2 border-t p-4">
          <Field label="Message" error={error ?? undefined}>
            {(control) => (
              <Input
                {...control}
                value={text}
                placeholder="Write a message"
                autoComplete="off"
                onChange={(event) => setText(event.currentTarget.value)}
              />
            )}
          </Field>
          <div className="flex justify-end">
            <Button type="submit" loading={sending} disabled={!text.trim() || pendingRunId !== null || sending}>
              <SendIcon aria-hidden />
              Send message
            </Button>
          </div>
        </form>
      </SheetContent>
    </Sheet>
  );
}

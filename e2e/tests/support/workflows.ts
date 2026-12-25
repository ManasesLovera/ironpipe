import type { ApiClient } from "./server";

export type Json = any;

export interface StepSpec {
  id: string;
  type: string;
  name: string;
  params?: Record<string, unknown>;
  position?: { x: number; y: number };
  [key: string]: unknown;
}

export interface EdgeSpec {
  from: string;
  to: string;
  output?: string;
  input?: string;
}

export function step(
  id: string,
  type: string,
  name: string,
  params: Record<string, unknown> = {},
  extra: Record<string, unknown> = {},
): StepSpec {
  return { id, type, type_version: 1, name, params, ...extra };
}

export function edge(from: string, to: string, output = "main", input = "main"): EdgeSpec {
  return { from, output, to, input };
}

export function workflow(
  name: string,
  options: {
    nodes: StepSpec[];
    edges?: EdgeSpec[];
    settings?: Partial<{
      timezone: string;
      timeout_ms: number;
      error_workflow: string | null;
      save_runs: "all" | "failed" | "none";
    }>;
  },
): Json {
  const nodes = options.nodes.map((node, index) => ({
    position: { x: 260 * index, y: 0 },
    ...node,
  }));
  return {
    format: 1,
    name,
    settings: {
      timezone: "UTC",
      timeout_ms: 30_000,
      error_workflow: null,
      save_runs: "all",
      ...(options.settings ?? {}),
    },
    nodes,
    edges: options.edges ?? [],
  };
}

export function linearWorkflow(
  name: string,
  nodes: StepSpec[],
  settings: Record<string, unknown> = {},
): Json {
  const edges: EdgeSpec[] = [];
  for (let i = 1; i < nodes.length; i += 1) {
    edges.push(edge(nodes[i - 1]!.id, nodes[i]!.id));
  }
  return workflow(name, { nodes, edges, settings });
}

export function manualStep(id = "start", name = "Manual trigger", extra?: Record<string, unknown>) {
  return step(id, "trigger.manual", name, {}, extra);
}

export function setStep(
  id: string,
  name: string,
  fields: { path: string; type?: string; value: string }[],
  extra?: Record<string, unknown>,
) {
  return step(
    id,
    "logic.set",
    name,
    {
      mode: "add_replace",
      fields: fields.map((field) => ({
        path: field.path,
        type: field.type ?? "string",
        value: field.value,
      })),
    },
    extra,
  );
}

export function scriptStep(
  id: string,
  name: string,
  code: string,
  mode: "all" | "each" = "all",
  extra?: Record<string, unknown>,
) {
  return step(id, "action.script", name, { mode, code }, extra);
}

export function httpStep(
  id: string,
  name: string,
  url: string,
  options: Record<string, unknown> = {},
  extra?: Record<string, unknown>,
) {
  return step(
    id,
    "action.http",
    name,
    {
      method: "GET",
      url,
      auth_type: "none",
      body_type: "none",
      response_type: "auto",
      mode: "all",
      timeout_ms: 5_000,
      ...options,
    },
    extra ?? {},
  );
}

export function webhookTrigger(
  id: string,
  name: string,
  path: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "trigger.webhook", name, {
    path,
    method: "POST",
    authentication: "none",
    response_mode: "immediate",
    ...params,
  });
}

export function formTrigger(
  id: string,
  name: string,
  path: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "trigger.form", name, {
    path,
    title: "Test form",
    description: "",
    fields: [],
    ending: "message",
    ending_message: "Thank you. Your response has been recorded.",
    submit_label: "Submit",
    ...params,
  });
}

export function chatTrigger(
  id: string,
  name: string,
  path: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "trigger.chat", name, {
    path,
    welcome_message: "",
    access: "public",
    allowed_origins: "",
    ...params,
  });
}

export function scheduleTrigger(
  id: string,
  name: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "trigger.schedule", name, {
    mode: "interval",
    interval: 400,
    missed_run_policy: "skip",
    skip_if_running: false,
    ...params,
  });
}

export function waitStep(
  id: string,
  name: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "logic.wait", name, {
    mode: "duration",
    duration_ms: 300,
    notify: "detail",
    ...params,
  });
}

export function approvalStep(
  id: string,
  name: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "logic.approval", name, {
    message: "Approve this run?",
    details: "",
    allow_comment: true,
    approve_label: "Approve",
    reject_label: "Reject",
    timeout_ms: 0,
    notify: "detail",
    ...params,
  });
}

export function respondStep(
  id: string,
  name: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "action.respond", name, {
    status: 200,
    headers: [],
    body_type: "json",
    body_json: { ok: true },
    ...params,
  });
}

export function runWorkflowStep(
  id: string,
  name: string,
  workflowId: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "action.run_workflow", name, {
    workflow: workflowId,
    mode: "all",
    wait: true,
    ...params,
  });
}

export function telegramTrigger(
  id: string,
  name: string,
  credential: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "trigger.telegram", name, {
    credential,
    allowed_chats: "",
    commands: "",
    ...params,
  });
}

export function telegramSendStep(
  id: string,
  name: string,
  credential: string,
  chatId: string,
  text: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "action.telegram", name, {
    credential,
    chat_id: chatId,
    text,
    parse_mode: "none",
    buttons: [],
    ...params,
  });
}

export function ifStep(
  id: string,
  name: string,
  condition: string,
  extra?: Record<string, unknown>,
) {
  return step(
    id,
    "logic.if",
    name,
    { mode: "expression", expression: condition },
    extra,
  );
}

export function switchStep(
  id: string,
  name: string,
  rules: { value: string; label?: string }[],
  fallback = "fallback",
) {
  return step(id, "logic.switch", name, {
    mode: "rules",
    rules,
    fallback,
  });
}

export function filterStep(
  id: string,
  name: string,
  conditions: Record<string, unknown>,
) {
  return step(id, "logic.filter", name, { conditions });
}

export function mergeStep(id: string, name: string, mode = "append") {
  return step(id, "logic.merge", name, { mode });
}

export function stopStep(id: string, name: string, message = "Stopped on purpose") {
  return step(id, "logic.stop", name, { message });
}

export function aiStep(
  id: string,
  name: string,
  credential: string,
  params: Record<string, unknown> = {},
) {
  return step(id, "ai.generate", name, {
    credential,
    model: "mock-model",
    message: "Say hello",
    temperature: 0.2,
    memory: false,
    output_format: "text",
    ...params,
  });
}

export interface PublishedWorkflow {
  workflow: any;
  version: any;
}

export async function createPublished(
  api: ApiClient,
  draft: Json,
  versionName = "v1",
): Promise<PublishedWorkflow> {
  const created = await api.createWorkflow(draft);
  const version = await api.publish(created.id, versionName);
  return { workflow: created, version };
}

export async function createDraftAndRun(
  api: ApiClient,
  draft: Json,
  request: Record<string, unknown> = {},
) {
  const created = await api.createWorkflow(draft);
  const started = await api.run(created.id, request);
  return { workflow: created, runId: started.run_id };
}

/** A unique suffix for paths and names so parallel tests never collide. */
let uniqueCounter = 0;
export function unique(prefix: string): string {
  uniqueCounter += 1;
  return `${prefix}-${process.pid.toString(36)}-${Date.now().toString(36)}-${uniqueCounter}`;
}

/** Finds the resume URL logged by a Wait or Approval step. */
export async function resumeUrlFor(
  api: ApiClient,
  runId: string,
  nodeId: string,
  timeout = 10_000,
): Promise<string> {
  const { poll } = await import("./server");
  const run = await poll(
    `resume link for ${nodeId} in run ${runId}`,
    () => api.runDetail(runId),
    (detail) => {
      const stepRecord = detail.steps.find((s: any) => s.node_id === nodeId);
      return Boolean(stepRecord?.logs?.some((log: any) => log.message.includes("Resume link: ")));
    },
    { timeout },
  );
  const stepRecord = run.steps.find((s: any) => s.node_id === nodeId);
  const line = stepRecord.logs
    .map((log: any) => String(log.message))
    .find((message: string) => message.includes("Resume link: "));
  const match = /Resume link:\s*(\S+)/.exec(line);
  if (!match) throw new Error(`No resume link in step logs: ${line}`);
  return match[1]!;
}

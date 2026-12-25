import type * as T from "@/lib/api/types";

const MINUTE = 60_000;
const NOW = Date.UTC(2026, 11, 24, 15, 0);

const settings: T.WorkflowSettings = {
  timezone: "America/Santo_Domingo",
  timeout_ms: 300_000,
  error_workflow: null,
  save_runs: "all",
};

const chatbot: T.Workflow = {
  format: 1,
  name: "Support chatbot",
  settings,
  nodes: [
    { id: "chat", type: "trigger.chat", type_version: 1, name: "Chat message", position: { x: 0, y: 0 }, params: { path: "support" } },
    { id: "urgent", type: "logic.if", type_version: 1, name: "Is it urgent?", position: { x: 260, y: 0 }, params: { condition: "{{ $json.message.includes('down') }}" } },
    { id: "ticket", type: "action.http", type_version: 1, name: "Create ticket", position: { x: 520, y: 0 }, params: { method: "POST", url: "https://tickets.example.com/api" } },
  ],
  edges: [
    { from: "chat", to: "urgent" },
    { from: "urgent", output: "true", to: "ticket" },
  ],
};

const report: T.Workflow = {
  format: 1,
  name: "Daily sales report",
  settings,
  nodes: [
    { id: "every_day", type: "trigger.schedule", type_version: 1, name: "Every morning", position: { x: 0, y: 0 }, params: { cron: "0 8 * * *" } },
    { id: "summarize", type: "ai.generate", type_version: 1, name: "Summarize sales", position: { x: 260, y: 0 }, params: { credential: "cred_ai", prompt: "Summarize {{ $json }}" } },
  ],
  edges: [{ from: "every_day", to: "summarize" }],
};

const field = (key: string, label: string, kind: T.ParamKind, extra: Partial<T.ParamField> = {}): T.ParamField => ({
  key, label, help: null, kind, required: false, default: null, expressions: false, once: false, show_when: null, ...extra,
});

const descriptor = (
  node_type: string,
  name: string,
  description: string,
  group: T.NodeGroup,
  icon: string,
  params: T.ParamField[] = [],
): T.NodeDescriptor => ({
  node_type, version: 1, name, description, group, icon, params,
  inputs: group === "trigger" ? [] : ["main"],
  safe_to_repeat: !["action.http", "ai.generate"].includes(node_type),
});

const nodeTypes: T.NodeDescriptor[] = [
  descriptor("trigger.manual", "Manual", "Start the workflow by hand.", "trigger", "play"),
  descriptor("trigger.chat", "Chat message", "Start when a visitor sends a message.", "trigger", "message-square", [
    field("path", "Path", { type: "text" }, { required: true }),
  ]),
  descriptor("trigger.schedule", "Schedule", "Start at set times.", "trigger", "calendar-clock", [
    field("cron", "Schedule", { type: "cron" }, { required: true, default: "0 8 * * *" }),
  ]),
  descriptor("logic.if", "If", "Split items by a condition.", "logic", "split", [
    field("condition", "Condition", { type: "text" }, { required: true, expressions: true }),
  ]),
  descriptor("action.http", "HTTP Request", "Call another service.", "action", "globe", [
    field("method", "Method", { type: "select", options: ["GET", "POST", "PUT", "DELETE"].map((m) => ({ value: m, label: m })) }, { default: "GET" }),
    field("url", "URL", { type: "text" }, { required: true, expressions: true }),
  ]),
  descriptor("ai.generate", "AI", "Generate text with a model.", "ai", "sparkles", [
    field("credential", "Credential", { type: "credential", credential_type: "openai" }, { required: true }),
    field("prompt", "Prompt", { type: "long_text" }, { required: true, expressions: true }),
  ]),
];

const detail = (
  id: string,
  draft: T.Workflow,
  published: boolean,
  updated_at: number,
): T.WorkflowDetail => ({
  id,
  name: draft.name,
  draft,
  revision: 3,
  published_version_id: published ? `${id}_v1` : null,
  archived: false,
  created_at: NOW - 86_400_000,
  updated_at,
  issues: [],
});

function makeRun(
  id: string,
  workflow: T.WorkflowDetail,
  status: T.RunStatus,
  mode: T.RunMode,
  started_at: number,
): T.RunDetail {
  const done = status !== "running" && status !== "waiting";
  const error: T.RunError | null =
    status === "failed"
      ? { code: "http_503", message: "Create ticket returned 503. Try again or check the service.", node_id: "ticket" }
      : null;
  return {
    id,
    workflow_id: workflow.id,
    workflow_name: workflow.name,
    version_id: workflow.published_version_id,
    trigger_node: workflow.draft.nodes[0]?.id ?? "",
    mode,
    status,
    parent_run_id: null,
    error,
    started_at,
    ended_at: done ? started_at + 1420 : null,
    definition: workflow.draft,
    steps: workflow.draft.nodes.map((node, index) => {
      const last = index === workflow.draft.nodes.length - 1;
      return {
        node_id: node.id,
        seq: index + 1,
        status: last && status === "failed" ? "failed" : last && !done ? status === "waiting" ? "waiting" : "running" : "success",
        attempts: 1,
        items: last && status !== "success" ? {} : { [node.type === "logic.if" ? "true" : "main"]: 1 },
        error: last ? error : null,
        logs: [],
        started_at: started_at + index * 100,
        ended_at: last && !done ? null : started_at + index * 100 + 90,
      };
    }),
  };
}

/** A fresh set of records, so tests do not affect each other. */
export function createData() {
  const workflows = [
    detail("wf_chat", structuredClone(chatbot), true, NOW - 12 * MINUTE),
    detail("wf_report", structuredClone(report), false, NOW - 3 * 60 * MINUTE),
  ];
  const [chat, sales] = workflows as [T.WorkflowDetail, T.WorkflowDetail];
  return {
    nodeTypes,
    workflows,
    versions: [
      { id: "wf_chat_v1", number: 1, name: "First release", description: "", created_at: NOW - 3600_000, definition: chat.draft },
    ] as T.Version[],
    runs: [
      makeRun("run_live", sales, "running", "manual", NOW - MINUTE),
      makeRun("run_failed", chat, "failed", "chat", NOW - 5 * MINUTE),
      makeRun("run_ok", chat, "success", "chat", NOW - 9 * MINUTE),
      makeRun("run_wait", sales, "waiting", "schedule", NOW - 30 * MINUTE),
    ],
    stepData: {
      input: { main: [{ json: { message: "The site is down", customer: "Acme" } }] },
      output: { main: [{ json: { ticket: 4127, status: "open" } }] },
    } as T.StepData,
    sessions: [
      { id: "ses_1", created_at: NOW - 3600_000, last_used_at: NOW, user_agent: "Firefox on Linux", current: true },
      { id: "ses_2", created_at: NOW - 86_400_000, last_used_at: NOW - 3600_000, user_agent: "Safari on iPhone", current: false },
    ] as T.Session[],
    tokens: [{ id: "tok_1", name: "Backup script", created_at: NOW - 86_400_000, last_used_at: null }] as T.ApiToken[],
    credentialTypes: [
      { type: "openai", name: "OpenAI-compatible API", testable: true, fields: [
        { key: "base_url", label: "Base URL", secret: false, required: true, help: "For example, http://localhost:11434/v1" },
        { key: "api_key", label: "API key", secret: true, required: false, help: null },
      ] },
      { type: "bearer", name: "Bearer token", testable: false, fields: [
        { key: "token", label: "Token", secret: true, required: true, help: null },
      ] },
    ] as T.CredentialType[],
    credentials: [
      { id: "cred_ai", name: "Local Ollama", type: "openai", fields: { base_url: "http://localhost:11434/v1" }, secrets_set: [], used_by: [{ id: "wf_report", name: report.name }], created_at: NOW - 86_400_000, updated_at: NOW - 86_400_000 },
    ] as T.Credential[],
    variables: { support_email: "help@example.com" } as T.Variables,
    settings: {
      timezone: settings.timezone,
      run_retention_days: 30,
      public_url: "http://localhost:7878",
      max_concurrent_runs: 20,
    } as T.Settings,
  };
}

export type MockData = ReturnType<typeof createData>;

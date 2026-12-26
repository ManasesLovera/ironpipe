import type * as T from "@/lib/api/types";

const MINUTE = 60_000;
const NOW = Date.UTC(2026, 11, 24, 15, 0);
const at = (ms: number) => new Date(ms).toISOString();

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
    { id: "urgent", type: "logic.if", type_version: 1, name: "Is it urgent?", position: { x: 260, y: 0 }, params: { conditions: { match: "all", conditions: [{ left: "{{ $json.message }}", operator: "contains", right: "down" }] } } },
    { id: "ticket", type: "action.http", type_version: 1, name: "Create ticket", position: { x: 520, y: 0 }, params: { method: "POST", url: "https://tickets.example.com/api", headers: [{ name: "Accept", value: "application/json" }] } },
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
  type: string,
  name: string,
  description: string,
  group: T.NodeGroup,
  icon: string,
  params: T.ParamField[] = [],
): T.NodeDescriptor => ({
  type, version: 1, name, description, group, icon, params,
  inputs: group === "trigger" ? [] : ["main"],
  safe_to_repeat: !["action.http", "ai.generate"].includes(type),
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
    field("conditions", "Conditions", { type: "conditions" }, { required: true, expressions: true }),
  ]),
  descriptor("action.http", "HTTP Request", "Call another service.", "action", "globe", [
    field("method", "Method", { type: "select", value: ["GET", "POST", "PUT", "DELETE"].map((m) => ({ value: m, label: m })) }, { default: "GET" }),
    field("url", "URL", { type: "text" }, { required: true, expressions: true }),
    field("headers", "Headers", { type: "key_value" }, { expressions: true }),
  ]),
  descriptor("ai.generate", "AI", "Generate text with a model.", "ai", "sparkles", [
    field("credential", "Credential", { type: "credential", value: "ai" }, { required: true }),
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
  draft,
  revision: 3,
  published_version_id: published ? `${id}_v1` : null,
  archived: false,
  created_at: at(NOW - 86_400_000),
  updated_at: at(updated_at),
  problems: { errors: [], warnings: [] },
});

function makeRun(
  id: string,
  workflow: T.WorkflowDetail,
  status: T.RunStatus,
  mode: T.RunMode,
  started: number,
): T.RunDetail {
  const done = status !== "running" && status !== "waiting";
  const failure: T.NodeError | null =
    status === "failed"
      ? { code: "http_503", message: "Create ticket returned 503. Try again or check the service.", retryable: true }
      : null;
  const nodes = workflow.draft.nodes;
  return {
    id,
    workflow_id: workflow.id,
    workflow_name: workflow.draft.name,
    version_id: workflow.published_version_id,
    trigger_node: nodes[0]?.id ?? "",
    mode,
    status,
    parent_run_id: null,
    error: failure ? { node_id: "ticket", error: failure } : null,
    created_at: at(started),
    started_at: at(started),
    ended_at: done ? at(started + 1420) : null,
    definition: workflow.draft,
    steps: nodes.map((node, index) => {
      const last = index === nodes.length - 1;
      const unfinished = last && !done;
      return {
        node_id: node.id,
        seq: index + 1,
        status: unfinished ? (status === "waiting" ? "waiting" : "running") : last && failure ? "failed" : "success",
        attempts: 1,
        item_counts: unfinished || (last && failure) ? {} : { [node.type === "logic.if" ? "true" : "main"]: 1 },
        duration_ms: unfinished ? null : 90,
        error: last ? failure : null,
        logs: [],
        started_at: at(started + index * 100),
        ended_at: unfinished ? null : at(started + index * 100 + 90),
      };
    }),
  };
}

const secret = (key: string, label: string, required = true) => ({ key, label, secret: true, required, help: null });
const plain = (key: string, label: string, help: string | null = null) => ({ key, label, secret: false, required: true, help });

const credentialTypes: T.CredentialType[] = [
  { type: "basic", name: "Basic sign-in", testable: false, fields: [plain("username", "Username"), secret("password", "Password")] },
  { type: "bearer", name: "Bearer token", testable: false, fields: [secret("token", "Token")] },
  { type: "header", name: "Header", testable: false, fields: [plain("name", "Header name"), secret("value", "Value")] },
  { type: "ai", name: "AI provider", testable: true, fields: [plain("base_url", "Base URL", "For example, http://localhost:11434/v1"), secret("api_key", "API key", false)] },
  { type: "telegram", name: "Telegram bot", testable: true, fields: [secret("token", "Bot token")] },
];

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
      { id: "wf_chat_v1", workflow_id: "wf_chat", number: 1, name: "First release", description: "", created_at: at(NOW - 3600_000), definition: chat.draft },
    ] as T.Version[],
    runs: [
      makeRun("run_live", sales, "running", "manual", NOW - MINUTE),
      makeRun("run_failed", chat, "failed", "published", NOW - 5 * MINUTE),
      makeRun("run_ok", chat, "success", "published", NOW - 9 * MINUTE),
      makeRun("run_wait", sales, "waiting", "published", NOW - 30 * MINUTE),
    ],
    stepData: {
      input: { main: [{ json: { message: "The site is down", customer: "Acme" } }] },
      output: { main: [{ json: { ticket: 4127, status: "open" } }] },
    } as T.StepData,
    sessions: [
      { id: "ses_1", created_at: at(NOW - 3600_000), expires_at: at(NOW + 86_400_000), last_seen_at: at(NOW), user_agent: "Firefox on Linux", ip: "127.0.0.1", current: true },
      { id: "ses_2", created_at: at(NOW - 86_400_000), expires_at: at(NOW + 3600_000), last_seen_at: at(NOW - 3600_000), user_agent: "Safari on iPhone", ip: null, current: false },
    ] as T.Session[],
    tokens: [{ id: "tok_1", name: "Backup script", created_at: at(NOW - 86_400_000), last_used_at: null }] as T.ApiToken[],
    credentialTypes,
    credentials: [
      { id: "cred_ai", name: "Local Ollama", type: "ai", fields_set: ["base_url"], used_by: [{ id: "wf_report", name: report.name }], created_at: at(NOW - 86_400_000), updated_at: at(NOW - 86_400_000) },
    ] as T.Credential[],
    profile: { full_name: "Ada Lovelace", email: "ada@example.com" } as T.ProfileRequest,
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

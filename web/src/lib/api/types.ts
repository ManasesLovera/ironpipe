/**
 * Types for the HTTP API in plan/ARCHITECTURE.md. Names follow the JSON on the
 * wire (snake_case). Times are UTC milliseconds.
 */

export type Json = string | number | boolean | null | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };

// Workflow format

export interface Item {
  json: JsonObject;
}
export type PortMap = Record<string, Item[]>;

export interface WorkflowSettings {
  timezone: string;
  timeout_ms: number;
  error_workflow: string | null;
  save_runs: "all" | "failed" | "none";
}

export interface WorkflowNode {
  id: string;
  type: string;
  type_version: number;
  name: string;
  position: { x: number; y: number };
  params: JsonObject;
  disabled?: boolean;
  notes?: string;
  on_error?: "stop" | "continue" | "error_output";
  always_output?: boolean;
  retry?: { max_attempts: number; delay_ms: number; backoff: "fixed" | "exponential" };
  timeout_ms?: number;
  mock_output?: Item[] | null;
}

export interface WorkflowEdge {
  from: string;
  output?: string;
  to: string;
  input?: string;
}

export interface Workflow {
  format: 1;
  name: string;
  settings: WorkflowSettings;
  nodes: WorkflowNode[];
  edges: WorkflowEdge[];
}

// Errors

export interface Issue {
  path: string;
  node_id: string | null;
  message: string;
}

export interface ErrorBody {
  error: {
    code: string;
    message: string;
    run_id: string | null;
    issues: Issue[];
  };
}

export interface Page<T> {
  items: T[];
  next_cursor: string | null;
}

// Health, setup, and session

export interface Health {
  status: "ok";
  version: string;
}

export interface SetupState {
  required: boolean;
  /** True when the server listens on a non-local address and printed a code. */
  code_required: boolean;
}

export interface SetupRequest {
  password: string;
  timezone: string;
  setup_code?: string;
}

export interface Me {
  timezone: string;
}

export interface Session {
  id: string;
  created_at: number;
  last_used_at: number;
  user_agent: string;
  current: boolean;
}

export interface ApiToken {
  id: string;
  name: string;
  created_at: number;
  last_used_at: number | null;
}

/** The value is returned only when the token is created. */
export interface CreatedApiToken extends ApiToken {
  value: string;
}

// Step descriptors

export type NodeGroup = "trigger" | "logic" | "action" | "ai";

export type ParamKind =
  | {
      type:
        | "text"
        | "long_text"
        | "number"
        | "boolean"
        | "json"
        | "code"
        | "key_value"
        | "conditions"
        | "workflow"
        | "cron"
        | "duration"
        | "form_fields";
    }
  | { type: "select"; options: { value: string; label: string }[] }
  | { type: "list"; fields: ParamField[] }
  | { type: "credential"; credential_type: string };

export interface ParamField {
  key: string;
  label: string;
  help: string | null;
  kind: ParamKind;
  required: boolean;
  default: Json;
  expressions: boolean;
  once: boolean;
  show_when: { key: string; equals: Json[] } | null;
}

export interface NodeDescriptor {
  node_type: string;
  version: number;
  name: string;
  description: string;
  group: NodeGroup;
  /** Lucide icon name. */
  icon: string;
  inputs: string[];
  params: ParamField[];
  safe_to_repeat: boolean;
}

// Workflows and versions

export interface WorkflowSummary {
  id: string;
  name: string;
  revision: number;
  published_version_id: string | null;
  archived: boolean;
  created_at: number;
  updated_at: number;
  last_run: { id: string; status: RunStatus; started_at: number } | null;
}

export interface WorkflowDetail extends Omit<WorkflowSummary, "last_run"> {
  draft: Workflow;
  /** Problems in the draft. Saving is allowed; publishing is not. */
  issues: Issue[];
}

export interface WorkflowQuery {
  search?: string;
  sort?: "name" | "updated_at" | "created_at";
  order?: "asc" | "desc";
  cursor?: string;
  limit?: number;
}

export interface ImportResult {
  workflow: WorkflowDetail;
  /** Credential types that must be connected before publishing. */
  required_credential_types: string[];
}

export interface ExportedWorkflow extends Workflow {
  required_credential_types: string[];
}

export interface Version {
  id: string;
  number: number;
  name: string;
  description: string;
  created_at: number;
  definition: Workflow;
}

export interface ManualRunRequest {
  trigger_node?: string;
  input?: Item[];
  /** Run only up to this step. */
  target_node?: string;
}

export interface Listening {
  url: string;
  expires_at: number;
}

// Runs

export type RunStatus = "queued" | "running" | "waiting" | "success" | "failed" | "cancelled";
export type StepStatus = "running" | "waiting" | "success" | "failed" | "skipped" | "cancelled";
export type RunMode = "manual" | "webhook" | "schedule" | "form" | "chat" | "telegram" | "workflow_call" | "error";
export type LogLevel = "debug" | "info" | "warn" | "error";

export interface RunError {
  code: string;
  message: string;
  node_id: string | null;
}

export interface RunSummary {
  id: string;
  workflow_id: string;
  workflow_name: string;
  version_id: string | null;
  trigger_node: string;
  mode: RunMode;
  status: RunStatus;
  parent_run_id: string | null;
  error: RunError | null;
  started_at: number;
  ended_at: number | null;
}

export interface RunStep {
  node_id: string;
  seq: number;
  status: StepStatus;
  attempts: number;
  /** Item count per output. */
  items: Record<string, number>;
  error: RunError | null;
  logs: { level: LogLevel; message: string }[];
  started_at: number;
  ended_at: number | null;
}

export interface RunDetail extends RunSummary {
  definition: Workflow;
  steps: RunStep[];
}

/** Full data of one step; null once removed by settings or retention. */
export interface StepData {
  input: PortMap | null;
  output: PortMap | null;
}

export interface RunQuery {
  workflow_id?: string;
  status?: RunStatus;
  cursor?: string;
  limit?: number;
}

// Server-sent events

export interface RunEventData {
  snapshot: { run: RunDetail };
  run_started: { run_id: string };
  step_started: { node_id: string; seq: number };
  step_log: { node_id: string; level: LogLevel; message: string };
  step_text: { node_id: string; text: string };
  step_finished: {
    node_id: string;
    status: StepStatus;
    items: Record<string, number>;
    duration_ms: number;
    error: RunError | null;
  };
  run_waiting: { run_id: string };
  run_finished: { status: RunStatus; error: RunError | null };
}

export type RunEventType = keyof RunEventData;
export type RunEvent = {
  [Type in RunEventType]: { id: number; type: Type; data: RunEventData[Type] };
}[RunEventType];

// Credentials, variables, settings, and tools

export interface CredentialType {
  type: string;
  name: string;
  fields: { key: string; label: string; secret: boolean; required: boolean; help: string | null }[];
  testable: boolean;
}

/** Secret values are never returned. */
export interface Credential {
  id: string;
  name: string;
  type: string;
  /** Values of fields that are not secret. */
  fields: Record<string, string>;
  secrets_set: string[];
  used_by: { id: string; name: string }[];
  created_at: number;
  updated_at: number;
}

export interface CredentialInput {
  name: string;
  type: string;
  /** A secret left out on update keeps its old value. */
  data: Record<string, string>;
}

export interface CredentialTest {
  ok: boolean;
  message: string;
}

export type Variables = Record<string, string>;

export interface Settings {
  timezone: string;
  run_retention_days: number;
  public_url: string;
  max_concurrent_runs: number;
}

export interface SettingsUpdate extends Settings {
  /** Names of changed settings that apply after a restart. */
  restart_required: (keyof Settings)[];
}

export interface ExpressionPreviewRequest {
  expression: string;
  run_id?: string;
  node_id?: string;
  item_index?: number;
}

export type ExpressionPreview = { ok: true; value: Json } | { ok: false; message: string };

export interface SchedulePreviewRequest {
  cron: string;
  timezone: string;
  count?: number;
}

export interface SchedulePreview {
  next: number[];
}

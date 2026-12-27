/**
 * Types for the HTTP API in plan/ARCHITECTURE.md. Shapes follow the serde types
 * in `crates/core`; where neither defines a response body, it is derived from the
 * store records there.
 */

export type Json = string | number | boolean | null | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };
/** RFC 3339 text in UTC, as chrono serializes it. */
export type Timestamp = string;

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

export interface ProfileRequest {
  full_name: string;
  email: string;
}

export interface SetupRequest extends ProfileRequest {
  password: string;
  timezone: string;
  setup_code?: string;
}

/** Full name and email are empty until set on an upgraded server. */
export interface Me extends ProfileRequest {
  timezone: string;
}

export interface Session {
  id: string;
  created_at: Timestamp;
  expires_at: Timestamp;
  last_seen_at: Timestamp;
  user_agent: string | null;
  ip: string | null;
  current: boolean;
}

export interface ApiToken {
  id: string;
  name: string;
  created_at: Timestamp;
  last_used_at: Timestamp | null;
}

/** The value is returned only when the token is created. */
export interface CreatedApiToken extends ApiToken {
  value: string;
}

// Step descriptors

export type NodeGroup = "trigger" | "logic" | "action" | "ai";

export interface SelectOption {
  value: string;
  label: string;
}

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
  | { type: "select"; value: SelectOption[] }
  | { type: "list"; value: ParamField[] }
  | { type: "credential"; value: CredentialTypeName };

// Stored parameter values ("Parameter values" in the architecture file)

/** `KeyValue`: in order; names may repeat. `Duration` is whole milliseconds. */
export type KeyValue = { name: string; value: string }[];

export type ConditionOperator =
  | "equals"
  | "not_equals"
  | "exists"
  | "not_exists"
  | "is_empty"
  | "is_not_empty"
  | "contains"
  | "not_contains"
  | "starts_with"
  | "ends_with"
  | "matches"
  | "greater"
  | "greater_or_equal"
  | "less"
  | "less_or_equal"
  | "before"
  | "after"
  | "is_true"
  | "is_false";

export interface Conditions {
  match: "all" | "any";
  /** Unary operators ignore `right`. */
  conditions: { left: Json; operator: ConditionOperator; right?: Json }[];
}

export interface FormFieldDefinition {
  key: string;
  label: string;
  type: "text" | "long_text" | "email" | "number" | "date" | "select" | "checkbox";
  required: boolean;
  placeholder: string;
  options: string[];
}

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
  type: string;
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

export interface ValidationReport {
  /** Block publishing and running. */
  errors: Issue[];
  warnings: Issue[];
}

export interface WorkflowSummary {
  id: string;
  name: string;
  revision: number;
  published_version_id: string | null;
  archived: boolean;
  created_at: Timestamp;
  updated_at: Timestamp;
  /** The latest stored run, or null before the first one. */
  last_run: { id: string; status: RunStatus; started_at: Timestamp | null } | null;
}

export interface WorkflowDetail {
  id: string;
  draft: Workflow;
  revision: number;
  published_version_id: string | null;
  archived: boolean;
  created_at: Timestamp;
  updated_at: Timestamp;
  /** Problems in the draft. Saving is allowed; publishing is not. */
  problems: ValidationReport;
}

export interface WorkflowPage {
  workflows: WorkflowSummary[];
  /** Matching rows on all pages. */
  total: number;
}

export interface WorkflowQuery {
  search?: string;
  archived?: boolean;
  sort?: "updated" | "created" | "name";
  offset?: number;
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

export interface VersionSummary {
  id: string;
  workflow_id: string;
  number: number;
  name: string;
  description: string;
  created_at: Timestamp;
}

export interface Version extends VersionSummary {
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
  expires_at: Timestamp;
}

// Runs

export type RunStatus = "queued" | "running" | "waiting" | "success" | "failed" | "cancelled";
export type StepStatus = "running" | "waiting" | "success" | "failed" | "skipped" | "cancelled";
export type RunMode = "manual" | "test" | "published" | "error";
export type LogLevel = "debug" | "info" | "warn" | "error";

export interface LogEntry {
  level: LogLevel;
  message: string;
}

export interface NodeError {
  code: string;
  message: string;
  retryable: boolean;
  retry_after_ms?: number;
  details?: Json;
}

export interface RunError {
  /** The failed step, if one caused it. */
  node_id: string | null;
  error: NodeError;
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
  created_at: Timestamp;
  started_at: Timestamp | null;
  ended_at: Timestamp | null;
}

export interface StepSummary {
  node_id: string;
  seq: number;
  status: StepStatus;
  /** Items per output. */
  item_counts: Record<string, number>;
  duration_ms: number | null;
  error: NodeError | null;
}

export interface RunStep extends StepSummary {
  attempts: number;
  logs: LogEntry[];
  started_at: Timestamp | null;
  ended_at: Timestamp | null;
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

export interface RunCursor {
  created_at: Timestamp;
  id: string;
}

export interface RunPage {
  /** Newest first. */
  runs: RunSummary[];
  next: RunCursor | null;
}

export interface RunQuery {
  workflow_id?: string;
  status?: RunStatus;
  mode?: RunMode;
  /** Continue after `RunPage.next`. */
  after_created_at?: Timestamp;
  after_id?: string;
  limit?: number;
}

// Server-sent events: each `data` is one of these, and the event name is `type`.

export type RunEventKind =
  | { type: "snapshot"; status: RunStatus; steps: StepSummary[] }
  | { type: "run_started" }
  | { type: "step_started"; node_id: string; seq: number; attempt: number }
  | { type: "step_log"; node_id: string; entry: LogEntry }
  | { type: "step_text"; node_id: string; text: string }
  | ({ type: "step_finished" } & StepSummary)
  | { type: "run_waiting" }
  | { type: "run_finished"; status: RunStatus; error: RunError | null };

export type RunEventType = RunEventKind["type"];
export type RunEvent = { id: number; run_id: string; at: Timestamp } & RunEventKind;

// Credentials, variables, settings, and tools

export type CredentialTypeName = "basic" | "bearer" | "header" | "ai" | "telegram";

export interface CredentialType {
  type: CredentialTypeName;
  name: string;
  fields: { key: string; label: string; secret: boolean; required: boolean; help: string | null }[];
  testable: boolean;
}

/** Every field is treated as secret, so values are never returned. */
export interface Credential {
  id: string;
  name: string;
  type: CredentialTypeName;
  fields_set: string[];
  used_by: { id: string; name: string }[];
  created_at: Timestamp;
  updated_at: Timestamp;
}

export interface CredentialInput {
  name: string;
  type: CredentialTypeName;
  /** A field left out on update keeps its old value. */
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
  /** Server data directory, when reported. */
  data_dir?: string;
  /** Database file size in bytes, when reported. */
  database_bytes?: number;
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
  next: Timestamp[];
}

import { request } from "./http";
import type * as T from "./types";

const id = encodeURIComponent;
const workflow = (workflowId: string) => `/api/workflows/${id(workflowId)}`;
const run = (runId: string) => `/api/runs/${id(runId)}`;
const credential = (credentialId: string) => `/api/credentials/${id(credentialId)}`;

const get = <R>(path: string, signal?: AbortSignal, query?: object) =>
  request<R>(path, { signal, query });
const post = <R = void>(path: string, body?: unknown) => request<R>(path, { method: "POST", body });
const put = <R>(path: string, body: unknown) => request<R>(path, { method: "PUT", body });
const del = (path: string) => request<void>(path, { method: "DELETE" });

/** One function per route. Run events are in `events.ts`. */
export const api = {
  health: (signal?: AbortSignal) => get<T.Health>("/healthz", signal),

  setupState: (signal?: AbortSignal) => request<T.SetupState>("/api/setup", { signal, anonymous: true }),
  setup: (body: T.SetupRequest) =>
    request<T.Me>("/api/setup", { method: "POST", body, anonymous: true }),
  login: (password: string) =>
    request<T.Me>("/api/login", { method: "POST", body: { password }, anonymous: true }),
  logout: () => post("/api/logout"),
  me: (signal?: AbortSignal) => get<T.Me>("/api/me", signal),
  updateMe: (body: T.ProfileRequest) => put<T.Me>("/api/me", body),
  changePassword: (current_password: string, new_password: string) =>
    // A wrong current password answers 422 or 403, so 401 still means signed out.
    post("/api/password", { current_password, new_password }),
  sessions: (signal?: AbortSignal) => get<T.Session[]>("/api/sessions", signal),
  deleteSession: (sessionId: string) => del(`/api/sessions/${id(sessionId)}`),
  tokens: (signal?: AbortSignal) => get<T.ApiToken[]>("/api/tokens", signal),
  createToken: (name: string) => post<T.CreatedApiToken>("/api/tokens", { name }),
  deleteToken: (tokenId: string) => del(`/api/tokens/${id(tokenId)}`),

  nodeTypes: (signal?: AbortSignal) => get<T.NodeDescriptor[]>("/api/node-types", signal),

  workflows: (query?: T.WorkflowQuery, signal?: AbortSignal) =>
    get<T.WorkflowPage>("/api/workflows", signal, query),
  createWorkflow: (draft: T.Workflow) => post<T.WorkflowDetail>("/api/workflows", { draft }),
  workflow: (workflowId: string, signal?: AbortSignal) =>
    get<T.WorkflowDetail>(workflow(workflowId), signal),
  saveWorkflow: (workflowId: string, revision: number, draft: T.Workflow) =>
    put<T.WorkflowDetail>(workflow(workflowId), { revision, draft }),
  archiveWorkflow: (workflowId: string) => del(workflow(workflowId)),
  duplicateWorkflow: (workflowId: string) =>
    post<T.WorkflowDetail>(`${workflow(workflowId)}/duplicate`),
  importWorkflow: (file: T.Json) => post<T.ImportResult>("/api/workflows/import", file),
  exportWorkflow: (workflowId: string, signal?: AbortSignal) =>
    get<T.ExportedWorkflow>(`${workflow(workflowId)}/export`, signal),
  validateWorkflow: (draft: T.Workflow) =>
    post<T.ValidationReport>("/api/workflows/validate", { draft }),
  publishWorkflow: (workflowId: string, name: string, description: string) =>
    post<T.VersionSummary>(`${workflow(workflowId)}/publish`, { name, description }),
  unpublishWorkflow: (workflowId: string) => post(`${workflow(workflowId)}/unpublish`),
  versions: (workflowId: string, signal?: AbortSignal) =>
    get<T.Version[]>(`${workflow(workflowId)}/versions`, signal),
  restoreVersion: (workflowId: string, versionId: string) =>
    post<T.WorkflowDetail>(`${workflow(workflowId)}/versions/${id(versionId)}/restore`),
  runWorkflow: (workflowId: string, body: T.ManualRunRequest = {}) =>
    post<{ run_id: string }>(`${workflow(workflowId)}/run`, body),
  listen: (workflowId: string, trigger_node: string) =>
    post<T.Listening>(`${workflow(workflowId)}/listen`, { trigger_node }),
  stopListening: (workflowId: string) => del(`${workflow(workflowId)}/listen`),

  runs: (query?: T.RunQuery, signal?: AbortSignal) =>
    get<T.RunPage>("/api/runs", signal, query),
  run: (runId: string, signal?: AbortSignal) => get<T.RunDetail>(run(runId), signal),
  deleteRun: (runId: string) => del(run(runId)),
  stepData: (runId: string, nodeId: string, signal?: AbortSignal) =>
    get<T.StepData>(`${run(runId)}/steps/${id(nodeId)}/data`, signal),
  cancelRun: (runId: string) => post(`${run(runId)}/cancel`),
  retryRun: (runId: string, version: "original" | "current") =>
    post<{ run_id: string }>(`${run(runId)}/retry`, { version }),

  credentialTypes: (signal?: AbortSignal) => get<T.CredentialType[]>("/api/credential-types", signal),
  credentials: (signal?: AbortSignal) => get<T.Credential[]>("/api/credentials", signal),
  createCredential: (body: T.CredentialInput) => post<T.Credential>("/api/credentials", body),
  credential: (credentialId: string, signal?: AbortSignal) =>
    get<T.Credential>(credential(credentialId), signal),
  updateCredential: (credentialId: string, body: T.CredentialInput) =>
    put<T.Credential>(credential(credentialId), body),
  deleteCredential: (credentialId: string, confirm = false) =>
    del(`${credential(credentialId)}${confirm ? "?confirm=true" : ""}`),
  testCredential: (credentialId: string) =>
    post<T.CredentialTest>(`${credential(credentialId)}/test`),
  credentialModels: (credentialId: string, signal?: AbortSignal) =>
    get<string[]>(`${credential(credentialId)}/models`, signal),

  variables: (signal?: AbortSignal) => get<T.Variables>("/api/variables", signal),
  saveVariables: (variables: T.Variables) => put<T.Variables>("/api/variables", variables),
  settings: (signal?: AbortSignal) => get<T.Settings>("/api/settings", signal),
  saveSettings: (settings: T.Settings) => put<T.SettingsUpdate>("/api/settings", settings),

  previewExpression: (body: T.ExpressionPreviewRequest) =>
    post<T.ExpressionPreview>("/api/expressions/preview", body),
  previewSchedule: (body: T.SchedulePreviewRequest) =>
    post<T.SchedulePreview>("/api/schedules/preview", body),
  importCurl: (command: string) => post<{ params: T.JsonObject }>("/api/import/curl", { command }),
};

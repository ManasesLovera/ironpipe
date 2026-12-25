import { http, HttpResponse } from "msw/http";
import { sse } from "msw/sse";

import type * as T from "@/lib/api/types";

import { data, session, setSession } from "./state";

/** The mock server rejects this password and accepts any other. */
export const WRONG_PASSWORD = "wrong-password";

export function error(status: number, code: string, message: string, issues: T.Issue[] = []) {
  return HttpResponse.json({ error: { code, message, run_id: null, issues } }, { status });
}

const noContent = () => new HttpResponse(null, { status: 204 });
const notFound = () => error(404, "not_found", "That item no longer exists.");
const now = () => new Date().toISOString();
const later = (ms: number) => new Date(Date.now() + ms).toISOString();
const newId = (prefix: string) => `${prefix}_${crypto.randomUUID().slice(0, 8)}`;
const body = async <Value>(request: Request) => (await request.json()) as Value;

type Method = "get" | "post" | "put" | "delete";
type Params = Record<string, string>;
type Resolver = (info: { request: Request; params: Params }) => Response | Promise<Response>;

/** A route that needs a signed-in session. */
const route = (method: Method, path: string, resolve: Resolver) =>
  http[method](path, ({ request, params }) =>
    session === "signed-in"
      ? resolve({ request, params: params as Params })
      : error(401, "unauthorized", "Sign in to continue."),
  );

const workflowById = (id?: string) => data.workflows.find((w) => w.id === id && !w.archived);
const runById = (id?: string) => data.runs.find((r) => r.id === id);

function summary(workflow: T.WorkflowDetail): T.WorkflowSummary {
  const last = data.runs.find((r) => r.workflow_id === workflow.id);
  const { id, draft, revision, published_version_id, archived, created_at, updated_at } = workflow;
  return {
    id, name: draft.name, revision, published_version_id, archived, created_at, updated_at,
    last_run: last ? { id: last.id, status: last.status, started_at: last.started_at } : null,
  };
}

function runSummary(run: T.RunDetail): T.RunSummary {
  const { id, workflow_id, workflow_name, version_id, trigger_node, mode, status, parent_run_id, error, created_at, started_at, ended_at } = run;
  return { id, workflow_id, workflow_name, version_id, trigger_node, mode, status, parent_run_id, error, created_at, started_at, ended_at };
}

function stepSummary({ node_id, seq, status, item_counts, duration_ms, error }: T.RunStep): T.StepSummary {
  return { node_id, seq, status, item_counts, duration_ms, error };
}

function versionSummary({ id, workflow_id, number, name, description, created_at }: T.Version): T.VersionSummary {
  return { id, workflow_id, number, name, description, created_at };
}

function addWorkflow(draft: T.Workflow) {
  const workflow: T.WorkflowDetail = {
    id: newId("wf"), draft, revision: 1, published_version_id: null, archived: false,
    created_at: now(), updated_at: now(), problems: { errors: [], warnings: [] },
  };
  data.workflows.push(workflow);
  return workflow;
}

function addRun(source: T.RunDetail | undefined, workflow: T.WorkflowDetail) {
  const run: T.RunDetail = {
    ...structuredClone(source ?? data.runs[0]!),
    id: newId("run"), workflow_id: workflow.id, workflow_name: workflow.draft.name,
    definition: workflow.draft, mode: "manual", status: "success", error: null,
    created_at: now(), started_at: now(), ended_at: later(200), steps: [],
  };
  data.runs.unshift(run);
  return run;
}

function withWorkflow(id: string | undefined, respond: (w: T.WorkflowDetail) => Response) {
  const workflow = workflowById(id);
  return workflow ? respond(workflow) : notFound();
}

function saveCredential(input: T.CredentialInput, existing?: T.Credential): T.Credential {
  return {
    id: existing?.id ?? newId("cred"), name: input.name, type: input.type,
    fields_set: [...new Set([...(existing?.fields_set ?? []), ...Object.keys(input.data)])],
    used_by: existing?.used_by ?? [], created_at: existing?.created_at ?? now(), updated_at: now(),
  };
}

const events = sse<Record<T.RunEventType, T.RunEvent>>(
  "/api/runs/:runId/events",
  ({ client, params }) => {
    const run = runById(params.runId as string);
    if (!run || session !== "signed-in") return client.close();
    let id = 0;
    const send = (kind: T.RunEventKind) => {
      const event: T.RunEvent = { id: ++id, run_id: run.id, at: now(), ...kind };
      client.send({ id: String(event.id), event: event.type, data: event } as Parameters<typeof client.send>[0]);
    };

    send({ type: "snapshot", status: run.status, steps: run.steps.map(stepSummary) });
    if (run.status === "waiting") return send({ type: "run_waiting" });
    if (run.status !== "running") return client.close();

    const step = run.steps.at(-1)!;
    const { node_id, seq } = step;
    setTimeout(() => send({ type: "step_text", node_id, text: "Sales rose 4% " }), 500);
    setTimeout(() => send({ type: "step_log", node_id, entry: { level: "info", message: "Model replied" } }), 900);
    setTimeout(() => {
      send({ type: "step_finished", node_id, seq, status: "success", item_counts: { main: 1 }, duration_ms: 1400, error: null });
      send({ type: "run_finished", status: "success", error: null });
    }, 1400);
  },
);

/** One handler for every route in plan/ARCHITECTURE.md. */
export const handlers = [
  http.get("/healthz", () => HttpResponse.json({ status: "ok", version: "0.1.0-mock" })),

  http.get("/api/setup", () =>
    HttpResponse.json({ required: session === "fresh", code_required: false }),
  ),
  http.post("/api/setup", async ({ request }) => {
    if (session !== "fresh") return error(409, "setup_done", "ironpipe is already set up. Sign in instead.");
    data.settings.timezone = (await body<T.SetupRequest>(request)).timezone;
    setSession("signed-in");
    return HttpResponse.json({ timezone: data.settings.timezone });
  }),
  http.post("/api/login", async ({ request }) => {
    const { password } = await body<{ password: string }>(request);
    if (password === WRONG_PASSWORD) return error(401, "wrong_password", "That password is not correct. Try again.");
    setSession("signed-in");
    return HttpResponse.json({ timezone: data.settings.timezone });
  }),
  route("post", "/api/logout", () => {
    setSession("signed-out");
    return noContent();
  }),
  route("get", "/api/me", () => HttpResponse.json({ timezone: data.settings.timezone })),
  route("post", "/api/password", noContent),
  route("get", "/api/sessions", () => HttpResponse.json(data.sessions)),
  route("delete", "/api/sessions/:id", ({ params }) => {
    data.sessions = data.sessions.filter((s) => s.id !== params.id);
    return noContent();
  }),
  route("get", "/api/tokens", () => HttpResponse.json(data.tokens)),
  route("post", "/api/tokens", async ({ request }) => {
    const { name } = await body<{ name: string }>(request);
    const token = { id: newId("tok"), name, created_at: now(), last_used_at: null };
    data.tokens.push(token);
    return HttpResponse.json({ ...token, value: "mock-token-shown-once" }, { status: 201 });
  }),
  route("delete", "/api/tokens/:id", ({ params }) => {
    data.tokens = data.tokens.filter((t) => t.id !== params.id);
    return noContent();
  }),

  route("get", "/api/node-types", () => HttpResponse.json(data.nodeTypes)),

  route("get", "/api/workflows", ({ request }) => {
    const search = new URL(request.url).searchParams.get("search")?.toLowerCase() ?? "";
    const found = data.workflows.filter((w) => !w.archived && w.draft.name.toLowerCase().includes(search));
    return HttpResponse.json({ workflows: found.map(summary), total: found.length });
  }),
  route("post", "/api/workflows", async ({ request }) =>
    HttpResponse.json(addWorkflow((await body<{ draft: T.Workflow }>(request)).draft), { status: 201 }),
  ),
  route("post", "/api/workflows/import", async ({ request }) => {
    const file = await body<T.Workflow>(request);
    if (file.format !== 1) {
      return error(422, "validation_failed", "The file has 1 problem.", [
        { path: "format", node_id: null, message: "This is not an ironpipe workflow file." },
      ]);
    }
    return HttpResponse.json({ workflow: addWorkflow(file), required_credential_types: [] }, { status: 201 });
  }),
  route("post", "/api/workflows/validate", () => HttpResponse.json({ errors: [], warnings: [] })),
  route("get", "/api/workflows/:id", ({ params }) => withWorkflow(params.id, (w) => HttpResponse.json(w))),
  route("put", "/api/workflows/:id", async ({ request, params }) => {
    const { revision, draft } = await body<{ revision: number; draft: T.Workflow }>(request);
    return withWorkflow(params.id, (w) => {
      if (revision !== w.revision) {
        return error(409, "revision_conflict", `Someone else saved revision ${w.revision}. Reload to continue.`);
      }
      Object.assign(w, { draft, revision: revision + 1, updated_at: now() });
      return HttpResponse.json(w);
    });
  }),
  route("delete", "/api/workflows/:id", ({ params }) =>
    withWorkflow(params.id, (w) => {
      w.archived = true;
      return noContent();
    }),
  ),
  route("post", "/api/workflows/:id/duplicate", ({ params }) =>
    withWorkflow(params.id, (w) =>
      HttpResponse.json(addWorkflow({ ...structuredClone(w.draft), name: `${w.draft.name} copy` }), { status: 201 }),
    ),
  ),
  route("get", "/api/workflows/:id/export", ({ params }) =>
    withWorkflow(params.id, (w) => HttpResponse.json({ ...w.draft, required_credential_types: [] })),
  ),
  route("post", "/api/workflows/:id/publish", async ({ request, params }) => {
    const { name, description } = await body<{ name: string; description: string }>(request);
    return withWorkflow(params.id, (w) => {
      const number = data.versions.filter((v) => v.workflow_id === w.id).length + 1;
      const summary = { id: `${w.id}_v${number}`, workflow_id: w.id, number, name, description, created_at: now() };
      data.versions.push({ ...summary, definition: structuredClone(w.draft) });
      w.published_version_id = summary.id;
      return HttpResponse.json(summary);
    });
  }),
  route("post", "/api/workflows/:id/unpublish", ({ params }) =>
    withWorkflow(params.id, (w) => {
      w.published_version_id = null;
      return noContent();
    }),
  ),
  route("get", "/api/workflows/:id/versions", ({ params }) =>
    withWorkflow(params.id, (w) =>
      HttpResponse.json(
        data.versions.filter((v) => v.workflow_id === w.id).map(versionSummary).reverse(),
      ),
    ),
  ),
  route("post", "/api/workflows/:id/versions/:version/restore", ({ params }) =>
    withWorkflow(params.id, (w) => {
      const version = data.versions.find((v) => v.id === params.version);
      if (!version) return notFound();
      w.draft = structuredClone(version.definition);
      w.revision += 1;
      return HttpResponse.json(w);
    }),
  ),
  route("post", "/api/workflows/:id/run", ({ params }) =>
    withWorkflow(params.id, (w) => HttpResponse.json({ run_id: addRun(undefined, w).id }, { status: 202 })),
  ),
  route("post", "/api/workflows/:id/listen", ({ params }) =>
    withWorkflow(params.id, () =>
      HttpResponse.json({ url: "http://localhost:7878/hook-test/orders", expires_at: later(120_000) }),
    ),
  ),
  route("delete", "/api/workflows/:id/listen", noContent),

  route("get", "/api/runs", ({ request }) => {
    const query = new URL(request.url).searchParams;
    const found = data.runs.filter(
      (r) =>
        (!query.get("workflow_id") || r.workflow_id === query.get("workflow_id")) &&
        (!query.get("status") || r.status === query.get("status")),
    );
    return HttpResponse.json({ runs: found.map(runSummary), next: null });
  }),
  route("get", "/api/runs/:id", ({ params }) => {
    const run = runById(params.id);
    return run ? HttpResponse.json(run) : notFound();
  }),
  route("delete", "/api/runs/:id", ({ params }) => {
    const run = runById(params.id);
    if (!run) return notFound();
    if (run.status === "running" || run.status === "waiting") {
      return error(409, "run_active", "Cancel the run before you delete it.");
    }
    data.runs = data.runs.filter((r) => r !== run);
    return noContent();
  }),
  route("get", "/api/runs/:id/steps/:node/data", ({ params }) =>
    runById(params.id) ? HttpResponse.json(data.stepData) : notFound(),
  ),
  route("post", "/api/runs/:id/cancel", ({ params }) => {
    const run = runById(params.id);
    if (!run) return notFound();
    Object.assign(run, { status: "cancelled", ended_at: now() });
    return noContent();
  }),
  route("post", "/api/runs/:id/retry", ({ params }) => {
    const run = runById(params.id);
    const workflow = workflowById(run?.workflow_id);
    return run && workflow ? HttpResponse.json({ run_id: addRun(run, workflow).id }, { status: 202 }) : notFound();
  }),
  events,

  route("get", "/api/credential-types", () => HttpResponse.json(data.credentialTypes)),
  route("get", "/api/credentials", () => HttpResponse.json(data.credentials)),
  route("post", "/api/credentials", async ({ request }) => {
    const credential = saveCredential(await body<T.CredentialInput>(request));
    data.credentials.push(credential);
    return HttpResponse.json(credential, { status: 201 });
  }),
  route("get", "/api/credentials/:id", ({ params }) => {
    const found = data.credentials.find((c) => c.id === params.id);
    return found ? HttpResponse.json(found) : notFound();
  }),
  route("put", "/api/credentials/:id", async ({ request, params }) => {
    const index = data.credentials.findIndex((c) => c.id === params.id);
    if (index < 0) return notFound();
    const updated = saveCredential(await body<T.CredentialInput>(request), data.credentials[index]);
    data.credentials[index] = updated;
    return HttpResponse.json(updated);
  }),
  route("delete", "/api/credentials/:id", ({ params }) => {
    data.credentials = data.credentials.filter((c) => c.id !== params.id);
    return noContent();
  }),
  route("post", "/api/credentials/:id/test", () => HttpResponse.json({ ok: true, message: "Connected." })),
  route("get", "/api/credentials/:id/models", () => HttpResponse.json(["llama3.2", "qwen2.5"])),

  route("get", "/api/variables", () => HttpResponse.json(data.variables)),
  route("put", "/api/variables", async ({ request }) => {
    data.variables = await body<T.Variables>(request);
    return HttpResponse.json(data.variables);
  }),
  route("get", "/api/settings", () => HttpResponse.json(data.settings)),
  route("put", "/api/settings", async ({ request }) => {
    const next = await body<T.Settings>(request);
    const restart_required = next.max_concurrent_runs !== data.settings.max_concurrent_runs ? ["max_concurrent_runs"] : [];
    data.settings = next;
    return HttpResponse.json({ ...next, restart_required });
  }),
  route("post", "/api/expressions/preview", () => HttpResponse.json({ ok: true, value: "The site is down" })),
  route("post", "/api/schedules/preview", () =>
    HttpResponse.json({ next: [1, 2, 3].map((day) => later(day * 86_400_000)) }),
  ),
  route("post", "/api/import/curl", async ({ request }) => {
    const { command } = await body<{ command: string }>(request);
    const url = /https?:\/\/[^\s'"]+/.exec(command)?.[0];
    return url
      ? HttpResponse.json({ params: { method: "GET", url } })
      : error(422, "validation_failed", "Paste a cURL command that has a URL.");
  }),

  // Anything else under /api is a mistake; do not let it reach the dev proxy.
  http.all("/api/*", () => notFound()),
];

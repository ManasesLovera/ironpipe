import "@/components/app/test-env";

import { readFileSync } from "node:fs";

import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { afterAll, afterEach, beforeAll, beforeEach, expect, it } from "vitest";

import { api, ApiError } from "@/lib/api";
import { connectionLost, sessionExpired } from "@/lib/status";
import { handlers, WRONG_PASSWORD } from "@/mocks/handlers";
import { data, resetMocks, setSession } from "@/mocks/state";

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => {
  resetMocks();
  connectionLost.set(false);
  sessionExpired.set(false);
});
afterEach(() => server.resetHandlers());

/** "GET /api/runs/{id}" for each route in the architecture file. */
function documentedRoutes() {
  const doc = readFileSync("../plan/ARCHITECTURE.md", "utf8");
  const table = doc.slice(doc.indexOf("## HTTP API"), doc.indexOf("### Public routes"));
  const routes: string[] = [];
  for (const [, cell] of table.matchAll(/^\| (`.+?) \|/gm)) {
    let methods: string[] = [];
    let base = "";
    for (const [, part] of cell!.matchAll(/`([^`]+)`/g)) {
      const [, verbs, path] = /^((?:[A-Z]+(?:, )?)+)?\s*(.*)$/.exec(part!)!;
      if (verbs) methods = verbs.split(", ");
      // "/unpublish" and ".../versions" continue the previous path.
      let full = path!;
      if (full.startsWith("...")) full = base.replace(/\/(publish|unpublish|versions)$/, "") + full.slice(3);
      else if (!/^\/(api|healthz)/.test(full)) full = base.replace(/\/[^/]+$/, "") + full;
      base = full;
      routes.push(...methods.map((method) => `${method} ${full}`));
    }
  }
  return routes;
}

it("has a typed call and a mock for every documented route", async () => {
  const seen: string[] = [];
  const record = ({ request }: { request: Request }) =>
    seen.push(`${request.method} ${new URL(request.url).pathname}`);
  server.events.on("request:start", record);

  const draft = data.workflows[0]!.draft;
  await api.health();
  await api.setupState();
  setSession("fresh");
  await api.setup({ full_name: "Ada", email: "ada@example.com", password: "long enough", timezone: "UTC" });
  await api.login("long enough");
  await api.me();
  await api.updateMe({ full_name: "Ada Lovelace", email: "ada@example.com" });
  await api.changePassword("long enough", "longer still");
  await api.sessions();
  await api.deleteSession("ses_2");
  await api.tokens();
  await api.createToken("CI");
  await api.deleteToken("tok_1");
  await api.nodeTypes();
  await api.workflows({ search: "chat" });
  await api.createWorkflow(draft);
  await api.workflow("wf_chat");
  await api.saveWorkflow("wf_chat", 3, draft);
  await api.duplicateWorkflow("wf_chat");
  await api.importWorkflow(JSON.parse(JSON.stringify(draft)));
  await api.exportWorkflow("wf_chat");
  await api.validateWorkflow(draft);
  await api.publishWorkflow("wf_chat", "Second", "");
  await api.unpublishWorkflow("wf_chat");
  await api.versions("wf_chat");
  await api.restoreVersion("wf_chat", "wf_chat_v1");
  await api.runWorkflow("wf_chat");
  await api.listen("wf_chat", "chat");
  await api.stopListening("wf_chat");
  await api.archiveWorkflow("wf_report");
  await api.runs({ status: "failed" });
  await api.run("run_ok");
  await api.stepData("run_ok", "chat");
  await api.cancelRun("run_live");
  await api.retryRun("run_failed", "current");
  await api.deleteRun("run_ok");
  await api.credentialTypes();
  await api.credentials();
  await api.createCredential({ name: "Token", type: "bearer", data: { token: "test-value" } });
  await api.credential("cred_ai");
  await api.updateCredential("cred_ai", { name: "Ollama", type: "ai", data: {} });
  await api.testCredential("cred_ai");
  await api.credentialModels("cred_ai");
  await api.deleteCredential("cred_ai");
  await api.variables();
  await api.saveVariables({ a: "b" });
  await api.settings();
  await api.saveSettings(data.settings);
  await api.previewExpression({ expression: "{{ $json.message }}" });
  await api.previewSchedule({ cron: "0 8 * * *", timezone: "UTC" });
  await api.importCurl("curl https://example.com");
  await api.logout();
  server.events.removeListener("request:start", record);

  // Run events use EventSource, which is tested in events.test.ts.
  const routes = documentedRoutes().filter((route) => !route.endsWith("/events"));
  expect(routes.length).toBeGreaterThan(45);
  const missing = routes.filter((route) => {
    const pattern = new RegExp(`^${route.replace(/\{[^}]+\}/g, "[^/]+")}$`);
    return !seen.some((request) => pattern.test(request));
  });
  expect(missing).toEqual([]);
});

it("turns the error shape into an ApiError", async () => {
  server.use(
    http.post("/api/workflows/validate", () =>
      HttpResponse.json(
        {
          error: {
            code: "validation_failed",
            message: "The workflow has 1 problem.",
            run_id: null,
            issues: [{ path: "nodes[1].params.url", node_id: "fetch", message: "Enter a URL." }],
          },
        },
        { status: 422 },
      ),
    ),
  );

  const error = await api.validateWorkflow(data.workflows[0]!.draft).catch((e: unknown) => e);

  expect(error).toBeInstanceOf(ApiError);
  expect(error).toMatchObject({ status: 422, code: "validation_failed", issues: [{ node_id: "fetch" }] });
});

it("marks the session expired on 401, but not for a wrong password", async () => {
  setSession("signed-out");

  await expect(api.login(WRONG_PASSWORD)).rejects.toMatchObject({ status: 401 });
  expect(sessionExpired.get()).toBe(false);

  await expect(api.me()).rejects.toMatchObject({ status: 401 });
  expect(sessionExpired.get()).toBe(true);
});

it.each([
  ["a network failure", () => HttpResponse.error()],
  ["a proxy with no server behind it", () => new HttpResponse("Bad gateway", { status: 502 })],
])("reports a lost connection after %s, until a request succeeds", async (_, respond) => {
  server.use(http.get("/api/me", respond, { once: true }));

  await expect(api.me()).rejects.toMatchObject({ code: "network_error" });
  expect(connectionLost.get()).toBe(true);

  await api.me();
  expect(connectionLost.get()).toBe(false);
});

it("does not treat a cancelled request as a lost connection", async () => {
  const controller = new AbortController();
  controller.abort();

  await expect(api.me(controller.signal)).rejects.toMatchObject({ name: "AbortError" });
  expect(connectionLost.get()).toBe(false);
});

it("never returns credential values", async () => {
  const created = await api.createCredential({ name: "T", type: "bearer", data: { token: "not-a-real-token" } });

  expect(JSON.stringify([created, await api.credentials()])).not.toContain("not-a-real-token");
});

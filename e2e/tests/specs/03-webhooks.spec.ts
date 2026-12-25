import { createHmac } from "node:crypto";

import { expect, outputItem, stepOf, test } from "../support/fixtures";
import { poll } from "../support/server";
import {
  createPublished,
  edge,
  linearWorkflow,
  respondStep,
  setStep,
  unique,
  webhookTrigger,
  workflow,
} from "../support/workflows";

async function post(url: string, body: unknown, headers: Record<string, string> = {}) {
  return await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

test.describe("webhook trigger and response modes", () => {
  test("immediate mode accepts a published request and runs with request data", async ({
    server,
  }) => {
    const path = unique("immediate");
    const draft = linearWorkflow(
      "Immediate webhook",
      [
        webhookTrigger("hook", "Order webhook", path, { response_mode: "immediate" }),
        setStep("set", "Greet", [
          { path: "greeting", value: "Hello {{ $json.body.name }}" },
          { path: "query_tag", value: "{{ $json.query.tag }}" },
        ]),
      ],
    );
    const { workflow: created } = await createPublished(server.api, draft, "v1");

    const wrongMethod = await fetch(`${server.baseUrl}/hook/${path}`, { method: "GET" });
    expect(wrongMethod.status).toBe(405);

    const response = await post(
      `${server.baseUrl}/hook/${path}?tag=urgent`,
      { name: "Ada" },
      { "x-test-header": "present", authorization: "Bearer should-not-be-stored" },
    );
    expect(response.status).toBe(202);
    const accepted = (await response.json()) as { run_id: string };
    expect(accepted.run_id).toMatch(/^[0-9a-f-]+$/i);

    const run = await server.api.waitForTerminalRun(accepted.run_id);
    expect(run.status).toBe("success");
    expect(run.mode).toBe("published");
    expect(run.workflow_id).toBe(created.id);
    expect(run.version_id).toBeTruthy();

    const step = stepOf(run, "set");
    expect(step.status).toBe("success");
    const output = await outputItem(server.api, accepted.run_id, "set");
    expect(output.greeting).toBe("Hello Ada");
    expect(output.query_tag).toBe("urgent");
    expect(output.body).toEqual({ name: "Ada" });
    expect(output.headers["x-test-header"]).toBe("present");
    expect(output.headers.authorization).toBeUndefined();
  });

  test("last_step mode replies with the workflow's last step output", async ({ server }) => {
    const path = unique("last-step");
    const draft = linearWorkflow("Last step webhook", [
      webhookTrigger("hook", "Hook", path, { response_mode: "last_step" }),
      setStep("set", "Transform", [
        { path: "message", value: "processed {{ $json.body.message }}" },
      ]),
    ]);
    const { workflow: created } = await createPublished(server.api, draft);

    const response = await post(`${server.baseUrl}/hook/${path}`, { message: "ping" });
    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toContain("application/json");
    const body = await response.json();
    expect(body.message).toBe("processed ping");
    expect(body.body).toEqual({ message: "ping" });

    const list = await poll(
      "published run for last_step webhook",
      () => server.api.listRuns({ workflow_id: created.id }),
      (page) => page.runs.some((run: any) => run.mode === "published" && run.status === "success"),
    );
    expect(list.runs[0].workflow_id).toBe(created.id);
  });

  test("respond_step mode sends the Respond step's status, headers, and body", async ({
    server,
  }) => {
    const path = unique("respond-step");
    const draft = workflow("Respond webhook", {
      nodes: [
        webhookTrigger("hook", "Hook", path, { response_mode: "respond_step" }),
        respondStep("reply", "Reply", {
          status: 201,
          headers: [
            { name: "X-Custom", value: "yes" },
            { name: "X-Greeting", value: "Hello" },
          ],
          body_type: "json",
          body_json: { accepted: true, name: "{{ $json.body.name }}" },
        }),
        setStep("after", "After reply", [
          { path: "handled", type: "string", value: "yes" },
        ]),
      ],
      edges: [edge("hook", "reply"), edge("reply", "after")],
    });
    const { workflow: created } = await createPublished(server.api, draft);

    const response = await post(`${server.baseUrl}/hook/${path}`, { name: "Grace" });
    expect(response.status).toBe(201);
    expect(response.headers.get("x-custom")).toBe("yes");
    expect(response.headers.get("x-greeting")).toBe("Hello");
    expect(await response.json()).toEqual({ accepted: true, name: "Grace" });

    const list = await poll(
      "published run for respond webhook",
      () => server.api.listRuns({ workflow_id: created.id }),
      (page) => page.runs.some((run: any) => run.mode === "published"),
    );
    const runId = list.runs[0].id;
    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    expect(stepOf(run, "reply").status).toBe("success");
    expect(stepOf(run, "after").status).toBe("success");
    const output = await outputItem(server.api, runId, "after");
    expect(output.handled).toBe("yes");
  });

  test("test hook listens once on the draft until stopped", async ({ server }) => {
    const path = unique("listen");
    const draft = linearWorkflow("Listen webhook", [
      webhookTrigger("hook", "Hook", path),
      setStep("set", "Mark", [{ path: "heard", value: "{{ $json.body.value }}" }]),
    ]);
    const created = await server.api.createWorkflow(draft);

    expect((await post(`${server.baseUrl}/hook-test/${path}`, { value: 1 })).status).toBe(404);

    const listening = await server.api.listen(created.id, "hook");
    expect(listening.url).toBe(`${server.baseUrl}/hook-test/${path}`);

    const first = await post(listening.url, { value: "first" });
    expect(first.status).toBe(202);
    const { run_id } = (await first.json()) as { run_id: string };
    const run = await server.api.waitForTerminalRun(run_id);
    expect(run.status).toBe("success");
    expect(run.mode).toBe("test");
    expect(run.version_id).toBeNull();
    expect((await outputItem(server.api, run_id, "set")).heard).toBe("first");

    // The test hook is single-use.
    expect((await post(listening.url, { value: "second" })).status).toBe(404);

    // A second listen can be stopped explicitly.
    await server.api.listen(created.id, "hook");
    await server.api.stopListen(created.id);
    expect((await post(`${server.baseUrl}/hook-test/${path}`, { value: "third" })).status).toBe(404);
  });

  test("basic and header authentication reject missing or wrong credentials", async ({
    server,
  }) => {
    const basic = await server.api.createCredential("Webhook basic", "basic", {
      username: "hook-user",
      password: "hook-password",
    });
    const basicPath = unique("auth-basic");
    const basicDraft = linearWorkflow("Basic auth webhook", [
      webhookTrigger("hook", "Hook", basicPath, {
        authentication: "basic",
        auth_credential: basic.id,
      }),
      setStep("set", "Mark", [{ path: "ok", value: "yes" }]),
    ]);
    await createPublished(server.api, basicDraft);

    const noAuth = await post(`${server.baseUrl}/hook/${basicPath}`, { a: 1 });
    expect(noAuth.status).toBe(401);
    expect(noAuth.headers.get("www-authenticate")).toContain("Basic");
    const wrongBasic = await post(`${server.baseUrl}/hook/${basicPath}`, { a: 1 }, {
      authorization: `Basic ${Buffer.from("hook-user:wrong").toString("base64")}`,
    });
    expect(wrongBasic.status).toBe(401);
    const rightBasic = await post(`${server.baseUrl}/hook/${basicPath}`, { a: 1 }, {
      authorization: `Basic ${Buffer.from("hook-user:hook-password").toString("base64")}`,
    });
    expect(rightBasic.status).toBe(202);

    const header = await server.api.createCredential("Webhook header", "header", {
      name: "X-Webhook-Token",
      value: "webhook-shared-secret",
    });
    const headerPath = unique("auth-header");
    const headerDraft = linearWorkflow("Header auth webhook", [
      webhookTrigger("hook", "Hook", headerPath, {
        authentication: "header",
        header_credential: header.id,
      }),
      setStep("set", "Mark", [{ path: "ok", value: "yes" }]),
    ]);
    await createPublished(server.api, headerDraft);

    expect((await post(`${server.baseUrl}/hook/${headerPath}`, { a: 1 })).status).toBe(401);
    expect(
      (
        await post(`${server.baseUrl}/hook/${headerPath}`, { a: 1 }, {
          "x-webhook-token": "wrong",
        })
      ).status,
    ).toBe(401);
    const accepted = await post(`${server.baseUrl}/hook/${headerPath}`, { a: 1 }, {
      "x-webhook-token": "webhook-shared-secret",
    });
    expect(accepted.status).toBe(202);
    const { run_id } = (await accepted.json()) as { run_id: string };
    const run = await server.api.waitForTerminalRun(run_id);
    expect(run.status).toBe("success");
    const output = await outputItem(server.api, run_id, "set");
    // The credential header is removed from the run data.
    expect(output.headers["x-webhook-token"]).toBeUndefined();
  });

  test("HMAC authentication verifies the signature over the raw body", async ({ server }) => {
    const credential = await server.api.createCredential("Webhook HMAC", "header", {
      name: "X-Signature",
      value: "hmac-shared-secret",
    });
    const path = unique("auth-hmac");
    const draft = linearWorkflow("HMAC webhook", [
      webhookTrigger("hook", "Hook", path, {
        authentication: "hmac",
        hmac_credential: credential.id,
      }),
      setStep("set", "Mark", [{ path: "ok", value: "yes" }]),
    ]);
    await createPublished(server.api, draft);

    const raw = JSON.stringify({ order: 42 });
    const signature = createHmac("sha256", "hmac-shared-secret").update(raw).digest("hex");
    expect((await post(`${server.baseUrl}/hook/${path}`, raw)).status).toBe(401);
    expect(
      (
        await post(`${server.baseUrl}/hook/${path}`, raw, {
          "x-signature": "sha256=" + "0".repeat(64),
        })
      ).status,
    ).toBe(401);
    const accepted = await post(`${server.baseUrl}/hook/${path}`, raw, {
      "x-signature": `sha256=${signature}`,
    });
    expect(accepted.status).toBe(202);
    const { run_id } = (await accepted.json()) as { run_id: string };
    const run = await server.api.waitForTerminalRun(run_id);
    expect(run.status).toBe("success");
    const output = await outputItem(server.api, run_id, "set");
    expect(output.ok).toBe("yes");
    expect(output.headers["x-signature"]).toBeUndefined();
    expect(output.body).toEqual({ order: 42 });
  });
});


import { expect, outputItem, stepOf, test } from "../support/fixtures";
import { poll } from "../support/server";
import {
  approvalStep,
  createDraftAndRun,
  createPublished,
  edge,
  linearWorkflow,
  manualStep,
  setStep,
  unique,
  waitStep,
  webhookTrigger,
  workflow,
} from "../support/workflows";

async function startAndWait(
  api: any,
  draft: any,
  nodeId: string,
  input: unknown[] = [{ json: { base: "value" } }],
) {
  const { workflow, runId } = await createDraftAndRun(api, draft, {
    trigger_node: "start",
    input,
  });
  const waiting = await api.waitForRun(
    runId,
    (run: any) =>
      run.status === "waiting" &&
      run.steps.some((step: any) => step.node_id === nodeId && step.status === "waiting"),
    `run ${runId} to wait at ${nodeId}`,
  );
  return { workflow, runId, waiting };
}

test.describe("Wait step", () => {
  test("duration and until waits suspend the run and continue on main", async ({ server }) => {
    const durationDraft = linearWorkflow("Wait duration", [
      manualStep(),
      waitStep("wait", "Short pause", { mode: "duration", duration_ms: 2_000 }),
      setStep("after", "After", [{ path: "done", value: "yes" }]),
    ]);
    const startedAt = Date.now();
    const { runId } = await startAndWait(server.api, durationDraft, "wait");
    const run = await server.api.waitForTerminalRun(runId);
    const elapsed = Date.now() - startedAt;
    expect(run.status).toBe("success");
    expect(elapsed).toBeGreaterThanOrEqual(2_000);
    const waitStepRecord = stepOf(run, "wait");
    expect(waitStepRecord.status).toBe("success");
    expect(waitStepRecord.item_counts.main).toBe(1);
    const after = await outputItem(server.api, runId, "after");
    expect(after.done).toBe("yes");
    expect(after.base).toBe("value");

    // Far enough ahead that a slow machine still reaches the step before this time.
    const untilTime = new Date(Date.now() + 5_000).toISOString();
    const untilDraft = linearWorkflow("Wait until", [
      manualStep(),
      waitStep("wait", "Until soon", {
        mode: "until",
        until: untilTime,
      }),
      setStep("after", "After", [{ path: "done", value: "yes" }]),
    ]);
    const until = await startAndWait(server.api, untilDraft, "wait");
    const untilRun = await server.api.waitForTerminalRun(until.runId);
    expect(untilRun.status).toBe("success");
    expect(Date.parse(stepOf(untilRun, "wait").ended_at)).toBeGreaterThanOrEqual(
      Date.parse(untilTime),
    );
    expect((await outputItem(server.api, until.runId, "after")).done).toBe("yes");
  });

  test("webhook wait resumes once from the resume page and rejects reuse", async ({
    page,
    server,
  }) => {
    const draft = linearWorkflow("Wait webhook", [
      manualStep(),
      waitStep("wait", "Wait for call", {
        mode: "webhook",
        title: "Waiting for callback",
        description: "Call the callback when ready.",
        notify: "detail",
      }),
      setStep("after", "After", [
        { path: "received_value", value: "{{ $json.payload }}" },
      ]),
    ]);
    const { runId } = await startAndWait(server.api, draft, "wait");
    const resumeUrl = await (await import("../support/workflows")).resumeUrlFor(
      server.api,
      runId,
      "wait",
    );
    expect(resumeUrl).toMatch(new RegExp(`^${server.baseUrl}/resume/[0-9a-f]{64}$`));

    // GET only renders the page; it never resumes the run.
    await page.goto(resumeUrl);
    await expect(page.getByRole("heading", { level: 1, name: "Waiting for callback" })).toBeVisible();
    await expect(page.getByText("Call the callback when ready.")).toBeVisible();
    await expect(page.getByText(/Opening this page does not change anything/)).toBeVisible();
    expect((await server.api.runDetail(runId)).status).toBe("waiting");

    const response = await fetch(resumeUrl, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ payload: "from webhook" }),
    });
    expect(response.status).toBe(200);
    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    const after = await outputItem(server.api, runId, "after");
    expect(after.received_value).toBe("from webhook");
    expect(after.base).toBe("value");

    // Tokens work once.
    const reused = await fetch(resumeUrl, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ payload: "again" }),
    });
    expect(reused.status).toBe(410);
    await page.goto(resumeUrl);
    await expect(page.getByRole("heading", { level: 1, name: "Link already used" })).toBeVisible();

    const unknown = `${server.baseUrl}/resume/${"a".repeat(64)}`;
    await page.goto(unknown);
    await expect(page.getByRole("heading", { level: 1, name: "Link not found" })).toBeVisible();
  });

  test("webhook wait timeout takes the timeout branch and retires the link", async ({
    page,
    server,
  }) => {
    const draft = workflow("Wait webhook timeout", {
      nodes: [
        manualStep(),
        waitStep("wait", "Wait with timeout", {
          mode: "webhook",
          title: "Waiting briefly",
          timeout_ms: 300,
          notify: "detail",
        }),
        setStep("on_main", "Main branch", [{ path: "branch", value: "main" }]),
        setStep("on_timeout", "Timeout branch", [{ path: "branch", value: "timeout" }]),
      ],
      edges: [
        edge("start", "wait"),
        edge("wait", "on_main", "main"),
        edge("wait", "on_timeout", "timeout"),
      ],
    });
    const { runId } = await startAndWait(server.api, draft, "wait");
    const resumeUrl = await (await import("../support/workflows")).resumeUrlFor(
      server.api,
      runId,
      "wait",
    );
    const run = await server.api.waitForTerminalRun(runId, 5_000);
    expect(run.status).toBe("success");
    const waitRecord = stepOf(run, "wait");
    expect(waitRecord.item_counts.timeout).toBe(1);
    const timeoutOut = await outputItem(server.api, runId, "on_timeout");
    expect(timeoutOut.branch).toBe("timeout");
    expect(stepOf(run, "on_main").status).toBe("skipped");

    await page.goto(resumeUrl);
    await expect(page.getByRole("heading", { level: 1, name: /^Link (already used|expired)$/ })).toBeVisible();
  });

  test("wait form page validates, resumes with typed data, and keeps the input on error", async ({
    page,
    server,
  }) => {
    const draft = linearWorkflow("Wait form", [
      manualStep(),
      waitStep("wait", "Ask for details", {
        mode: "form",
        title: "More details",
        description: "Please fill this in.",
        submit_label: "Send details",
        fields: [
          { key: "note", label: "Note", type: "text", required: true, placeholder: "", options: [] },
          { key: "count", label: "Count", type: "number", required: false, placeholder: "", options: [] },
        ],
      }),
      setStep("after", "After", [
        { path: "got_note", value: "{{ $json.note }}" },
      ]),
    ]);
    const { runId } = await startAndWait(server.api, draft, "wait");
    const resumeUrl = await (await import("../support/workflows")).resumeUrlFor(
      server.api,
      runId,
      "wait",
    );

    // Server-side validation reports the missing field and preserves typed values.
    const invalid = await fetch(resumeUrl, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({ note: "", count: "7" }).toString(),
    });
    expect(invalid.status).toBe(422);
    const invalidHtml = await invalid.text();
    expect(invalidHtml).toContain("Fix the highlighted fields and try again.");
    expect(invalidHtml).toContain('value="7"');

    await page.goto(resumeUrl);
    await expect(page.getByRole("heading", { level: 1, name: "More details" })).toBeVisible();
    await expect(page.getByText("Please fill this in.")).toBeVisible();
    // Required fields block an empty browser submit without losing anything.
    await page.getByRole("button", { name: "Send details" }).click();
    await expect(page.getByLabel("Note")).toBeVisible();
    expect((await server.api.runDetail(runId)).status).toBe("waiting");

    await page.getByLabel("Note").fill("please continue");
    await page.getByLabel("Count").fill("3");
    await page.getByRole("button", { name: "Send details" }).click();
    await expect(page.getByText("Thank you. The workflow will continue.")).toBeVisible();

    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    const after = await outputItem(server.api, runId, "after");
    expect(after.got_note).toBe("please continue");
    expect(after.count).toBe(3);
    expect(after.base).toBe("value");

    // The link cannot be used a second time.
    await page.goto(resumeUrl);
    await expect(page.getByRole("heading", { level: 1, name: "Link already used" })).toBeVisible();
  });

  test("notify HTTP posts the resume link and a webhook wait can reply with it", async ({
    server,
    httpMock,
  }) => {
    const notifyDraft = linearWorkflow("Notify HTTP wait", [
      manualStep(),
      waitStep("wait", "Wait and notify", {
        mode: "webhook",
        title: "Notified wait",
        notify: "http",
        notify_url: `${httpMock.url}/notify`,
        notify_auth: "none",
      }),
      setStep("after", "After", [{ path: "done", value: "yes" }]),
    ]);
    const { runId } = await startAndWait(server.api, notifyDraft, "wait");
    const notification = await httpMock.waitForRequest("/notify", (request) => request.method === "POST");
    expect(notification.body.kind).toBe("webhook");
    expect(notification.body.run_id).toBe(runId);
    expect(notification.body.step_id).toBe("wait");
    expect(notification.body.resume_url).toMatch(/\/resume\/[0-9a-f]{64}$/);
    // Wait until the suspension is stored before posting to the link.
    await server.api.waitForRun(
      runId,
      (run: any) => run.status === "waiting",
      "the notified wait run to be waiting",
    );
    const resumed = await fetch(notification.body.resume_url, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ done: "ok" }),
    });
    expect(resumed.status).toBe(200);
    expect((await server.api.waitForTerminalRun(runId)).status).toBe("success");

    // respond_step webhook with notify=webhook returns the resume URL in the HTTP reply.
    const path = unique("wait-webhook-reply");
    const replyDraft = workflow("Wait replies with link", {
      nodes: [
        webhookTrigger("hook", "Hook", path, { response_mode: "respond_step" }),
        waitStep("wait", "Wait for callback", {
          mode: "webhook",
          title: "Callback please",
          notify: "webhook",
        }),
        setStep("after", "After", [{ path: "got", value: "{{ $json.answer }}" }]),
      ],
      edges: [edge("hook", "wait"), edge("wait", "after")],
    });
    const { workflow: created } = await createPublished(server.api, replyDraft);
    const response = await fetch(`${server.baseUrl}/hook/${path}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ question: "ready?" }),
    });
    expect(response.status).toBe(200);
    const payload = await response.json();
    expect(payload.resume_url).toMatch(/\/resume\/[0-9a-f]{64}$/);
    expect(payload.kind).toBe("webhook");
    await server.api.waitForRun(
      payload.run_id,
      (run: any) => run.status === "waiting",
      "the webhook wait run to be waiting",
    );
    const resumedHook = await fetch(payload.resume_url, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ answer: "yes" }),
    });
    expect(resumedHook.status).toBe(200);
    const runs = await poll(
      "webhook waiting run",
      () => server.api.listRuns({ workflow_id: created.id }),
      (pageData) => pageData.runs.some((run: any) => run.mode === "published" && run.status === "success"),
    );
    const runId2 = runs.runs.find((run: any) => run.mode === "published").id;
    const output = await outputItem(server.api, runId2, "after");
    expect(output.got).toBe("yes");
  });
});

test.describe("Approval step", () => {
  test("approving on the resume page continues on the approved branch", async ({
    page,
    server,
  }) => {
    const draft = workflow("Approval approved", {
      nodes: [
        manualStep(),
        approvalStep("approve", "Approve release", {
          message: "Ship release?",
          details: "Version 1.2.3",
          approve_label: "Ship it",
          reject_label: "Hold it",
          allow_comment: true,
        }),
        setStep("approved", "Approved branch", [
          { path: "decision", value: "{{ $json.approval.decision }}" },
          { path: "comment", value: "{{ $json.approval.comment }}" },
        ]),
        setStep("rejected", "Rejected branch", [{ path: "decision", value: "rejected" }]),
        setStep("timeout", "Timeout branch", [{ path: "decision", value: "timeout" }]),
      ],
      edges: [
        edge("start", "approve"),
        edge("approve", "approved", "approved"),
        edge("approve", "rejected", "rejected"),
        edge("approve", "timeout", "timeout"),
      ],
    });
    const { runId } = await startAndWait(server.api, draft, "approve");
    const resumeUrl = await (await import("../support/workflows")).resumeUrlFor(
      server.api,
      runId,
      "approve",
    );

    await page.goto(resumeUrl);
    await expect(page.getByRole("heading", { level: 1, name: "Ship release?" })).toBeVisible();
    await expect(page.getByText("Version 1.2.3")).toBeVisible();
    await page.getByLabel("Comment (optional)").fill("Looks good");
    await page.getByRole("button", { name: "Ship it" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Approved" })).toBeVisible();
    await expect(page.getByText("The workflow will continue.")).toBeVisible();

    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    const approvalRecord = stepOf(run, "approve");
    expect(approvalRecord.item_counts.approved).toBe(1);
    const approvedOut = await outputItem(server.api, runId, "approved");
    expect(approvedOut.decision).toBe("approved");
    expect(approvedOut.comment).toBe("Looks good");
    expect(approvedOut.base).toBe("value");
    expect(stepOf(run, "rejected").status).toBe("skipped");
    expect(stepOf(run, "timeout").status).toBe("skipped");

    await page.goto(resumeUrl);
    await expect(page.getByRole("heading", { level: 1, name: "Link already used" })).toBeVisible();
  });

  test("rejects through the JSON resume endpoint and keeps the run waiting on invalid input", async ({
    server,
  }) => {
    const draft = workflow("Approval rejected", {
      nodes: [
        manualStep(),
        approvalStep("approve", "Approve delete", {
          message: "Delete everything?",
          allow_comment: false,
        }),
        setStep("approved", "Approved branch", [{ path: "decision", value: "approved" }]),
        setStep("rejected", "Rejected branch", [
          { path: "decision", value: "{{ $json.approval.decision }}" },
          { path: "comment", type: "json", value: "{{ $json.approval.comment }}" },
        ]),
      ],
      edges: [
        edge("start", "approve"),
        edge("approve", "approved", "approved"),
        edge("approve", "rejected", "rejected"),
      ],
    });
    const { runId } = await startAndWait(server.api, draft, "approve");
    const resumeUrl = await (await import("../support/workflows")).resumeUrlFor(
      server.api,
      runId,
      "approve",
    );

    // The approval page honors allow_comment=false.
    const pageHtml = await (await fetch(resumeUrl)).text();
    expect(pageHtml).toContain("Delete everything?");
    expect(pageHtml).not.toContain('name="comment"');

    const invalid = await fetch(resumeUrl, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ decision: "maybe" }),
    });
    expect(invalid.status).toBe(422);
    const invalidBody = await invalid.json();
    expect(invalidBody.error.code).toBe("invalid_decision");
    expect((await server.api.runDetail(runId)).status).toBe("waiting");

    const rejected = await fetch(resumeUrl, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ decision: "rejected", comment: "ignored when comments are off" }),
    });
    expect(rejected.status).toBe(200);
    expect(await rejected.json()).toEqual({ ok: true, decision: "rejected" });

    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    expect(stepOf(run, "approve").item_counts.rejected).toBe(1);
    const rejectedOut = await outputItem(server.api, runId, "rejected");
    expect(rejectedOut.decision).toBe("rejected");
    expect(rejectedOut.comment).toBeNull();
    expect(stepOf(run, "approved").status).toBe("skipped");
  });

  test("approval timeout takes the timeout branch", async ({ server }) => {
    const draft = workflow("Approval timeout", {
      nodes: [
        manualStep(),
        approvalStep("approve", "Approve quickly", {
          message: "Anyone there?",
          allow_comment: false,
          timeout_ms: 300,
        }),
        setStep("approved", "Approved branch", [{ path: "branch", value: "approved" }]),
        setStep("timeout", "Timeout branch", [
          { path: "branch", value: "timeout" },
          { path: "decision", value: "{{ $json.approval.decision }}" },
        ]),
      ],
      edges: [
        edge("start", "approve"),
        edge("approve", "approved", "approved"),
        edge("approve", "timeout", "timeout"),
      ],
    });
    const { runId } = await startAndWait(server.api, draft, "approve");
    const run = await server.api.waitForTerminalRun(runId, 5_000);
    expect(run.status).toBe("success");
    expect(stepOf(run, "approve").item_counts.timeout).toBe(1);
    const timeoutOut = await outputItem(server.api, runId, "timeout");
    expect(timeoutOut.branch).toBe("timeout");
    expect(timeoutOut.decision).toBe("timeout");
    expect(stepOf(run, "approved").status).toBe("skipped");
  });

  test("notify HTTP delivers the approval resume link", async ({ server, httpMock }) => {
    const draft = workflow("Approval notify HTTP", {
      nodes: [
        manualStep(),
        approvalStep("approve", "Approve with notification", {
          message: "Approve via notification?",
          allow_comment: false,
          notify: "http",
          notify_url: `${httpMock.url}/notify`,
          notify_auth: "none",
        }),
        setStep("approved", "Approved branch", [{ path: "decision", value: "approved" }]),
      ],
      edges: [edge("start", "approve"), edge("approve", "approved", "approved")],
    });
    const { runId } = await startAndWait(server.api, draft, "approve");
    const notification = await httpMock.waitForRequest("/notify", (request) => request.method === "POST");
    expect(notification.body.kind).toBe("approval");
    expect(notification.body.run_id).toBe(runId);
    expect(notification.body.resume_url).toMatch(/\/resume\/[0-9a-f]{64}$/);
    const response = await fetch(notification.body.resume_url, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ decision: "approved" }),
    });
    expect(response.status).toBe(200);
    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    expect(stepOf(run, "approve").item_counts.approved).toBe(1);
  });
});

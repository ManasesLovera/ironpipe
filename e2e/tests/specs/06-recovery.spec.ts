import { expect, outputItem, stepOf, test } from "../support/fixtures";
import {
  approvalStep,
  createDraftAndRun,
  edge,
  httpStep,
  linearWorkflow,
  manualStep,
  resumeUrlFor,
  setStep,
  waitStep,
  workflow,
} from "../support/workflows";

test.describe("crash recovery", () => {
  test("killing the process during an active unsafe step fails the run as interrupted", async ({
    server,
    httpMock,
  }) => {
    const draft = linearWorkflow("Crash during HTTP", [
      manualStep(),
      httpStep(
        "call",
        "Slow call",
        `${httpMock.url}/slow?ms=20000`,
        { timeout_ms: 30_000 },
      ),
      setStep("after", "After", [{ path: "done", value: "yes" }]),
    ]);
    const { workflow: created, runId } = await createDraftAndRun(server.api, draft, {
      trigger_node: "start",
      input: [{ json: {} }],
    });
    await server.api.waitForRun(
      runId,
      (run: any) =>
        run.status === "running" &&
        run.steps.some((step: any) => step.node_id === "call" && step.status === "running"),
      "the HTTP step to be running",
    );
    // The mock received the request and is holding it open.
    await httpMock.waitForRequest("/slow", (request) => request.method === "GET");

    await server.kill();
    await server.restart();

    const run = await server.api.waitForRun(
      runId,
      (detail: any) => detail.status === "failed",
      "the interrupted run to be marked failed",
    );
    expect(run.error.node_id).toBe("call");
    expect(run.error.error.code).toBe("interrupted");
    const call = stepOf(run, "call");
    expect(call.status).toBe("failed");
    expect(call.error.code).toBe("interrupted");
    expect(run.steps.some((s: any) => s.node_id === "after")).toBe(false);

    // The restarted server still works: a fresh run succeeds.
    const health = await fetch(`${server.baseUrl}/healthz`);
    expect(health.status).toBe(200);
    const next = await server.api.run(created.id, {
      trigger_node: "start",
      input: [{ json: {} }],
    });
    const nextRun = await server.api.waitForRun(
      next.run_id,
      (detail: any) => detail.status === "running" || detail.status === "waiting",
      "a new run to start after restart",
      5_000,
    );
    expect(["running", "waiting"]).toContain(nextRun.status);
    // Let the slow mock finish by cancelling the new run; wait for it to settle.
    await server.api.cancelRun(next.run_id);
    await server.api.waitForTerminalRun(next.run_id);
  });

  test("a waiting approval survives a restart and its resume link still works", async ({
    server,
  }) => {
    const draft = workflow("Restart waiting approval", {
      nodes: [
        manualStep(),
        approvalStep("approve", "Approve after restart", {
          message: "Ship after restart?",
          allow_comment: false,
        }),
        setStep("approved", "Approved branch", [
          { path: "decision", value: "{{ $json.approval.decision }}" },
        ]),
        setStep("rejected", "Rejected branch", [{ path: "decision", value: "rejected" }]),
      ],
      edges: [
        edge("start", "approve"),
        edge("approve", "approved", "approved"),
        edge("approve", "rejected", "rejected"),
      ],
    });
    const { runId } = await createDraftAndRun(server.api, draft, {
      trigger_node: "start",
      input: [{ json: { marker: "before restart" } }],
    });
    await server.api.waitForRun(
      runId,
      (run: any) => run.status === "waiting" && stepOf(run, "approve").status === "waiting",
      "the approval to wait",
    );
    const resumeUrl = await resumeUrlFor(server.api, runId, "approve");

    await server.kill();
    await server.restart();

    const stillWaiting = await server.api.runDetail(runId);
    expect(stillWaiting.status).toBe("waiting");
    expect(stepOf(stillWaiting, "approve").status).toBe("waiting");

    // The resume page is served after restart.
    const page = await fetch(resumeUrl);
    expect(page.status).toBe(200);
    expect(await page.text()).toContain("Ship after restart?");

    const resumed = await fetch(resumeUrl, {
      method: "POST",
      headers: { "content-type": "application/json", accept: "application/json" },
      body: JSON.stringify({ decision: "approved" }),
    });
    expect(resumed.status).toBe(200);
    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    expect(stepOf(run, "approve").item_counts.approved).toBe(1);
    const approved = await outputItem(server.api, runId, "approved");
    expect(approved.decision).toBe("approved");
    expect(approved.marker).toBe("before restart");
  });

  test("a running timer wait survives a restart and completes", async ({ server }) => {
    const draft = linearWorkflow("Restart waiting timer", [
      manualStep(),
      waitStep("wait", "Long pause", { mode: "duration", duration_ms: 1_200 }),
      setStep("after", "After", [{ path: "done", value: "yes" }]),
    ]);
    const { runId } = await createDraftAndRun(server.api, draft, {
      trigger_node: "start",
      input: [{ json: {} }],
    });
    await server.api.waitForRun(
      runId,
      (run: any) => run.status === "waiting" && stepOf(run, "wait").status === "waiting",
      "the timer wait to start",
    );

    await server.kill();
    await server.restart();

    const waitingAgain = await server.api.runDetail(runId);
    expect(["waiting", "success"]).toContain(waitingAgain.status);
    const run = await server.api.waitForRun(
      runId,
      (detail: any) => detail.status === "success",
      "the timer wait to finish after restart",
      8_000,
    );
    expect(run.status).toBe("success");
    expect(stepOf(run, "wait").item_counts.main).toBe(1);
    const after = await outputItem(server.api, runId, "after");
    expect(after.done).toBe("yes");
  });
});

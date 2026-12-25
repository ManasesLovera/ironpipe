import { expect, outputItem, stepOf, test } from "../support/fixtures";
import { poll } from "../support/server";
import {
  aiStep,
  chatTrigger,
  createDraftAndRun,
  createPublished,
  edge,
  filterStep,
  formTrigger,
  httpStep,
  ifStep,
  linearWorkflow,
  manualStep,
  mergeStep,
  runWorkflowStep,
  scheduleTrigger,
  setStep,
  step,
  stopStep,
  telegramSendStep,
  telegramTrigger,
  unique,
  webhookTrigger,
  workflow,
} from "../support/workflows";

async function postJson(url: string, body: unknown) {
  return await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

test.describe("HTTP and AI steps with local mocks", () => {
  test("HTTP step calls the local mock, parses JSON, and retries retryable failures", async ({
    server,
    httpMock,
  }) => {
    const draft = workflow("HTTP mock workflow", {
      nodes: [
        manualStep(),
        httpStep(
          "call",
          "Call mock",
          `${httpMock.url}/json`,
          { include_status: true, include_headers: true },
          { retry: { max_attempts: 2, delay_ms: 40, backoff: "fixed" } },
        ),
        httpStep(
          "flaky",
          "Flaky endpoint",
          `${httpMock.url}/flaky?fail=1`,
          {},
          { retry: { max_attempts: 2, delay_ms: 40, backoff: "fixed" } },
        ),
        setStep("finish", "Finish", [
          { path: "attempt", type: "number", value: "{{ $json.body.attempt }}" },
        ]),
      ],
      edges: [edge("start", "call"), edge("call", "flaky"), edge("flaky", "finish")],
    });
    const { runId } = await createDraftAndRun(server.api, draft, {
      trigger_node: "start",
      input: [{ json: { name: "Ada" } }],
    });
    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("success");
    expect(stepOf(run, "call").status).toBe("success");
    expect(stepOf(run, "call").item_counts.main).toBe(1);
    expect(stepOf(run, "flaky").attempts).toBe(2);
    expect(stepOf(run, "finish").status).toBe("success");

    const callOutput = await outputItem(server.api, run.id, "call");
    expect(callOutput.status).toBe(200);
    expect(callOutput.body.ok).toBe(true);
    expect(callOutput.headers["content-type"]).toContain("application/json");

    expect(httpMock.requestsTo("/flaky")).toHaveLength(2);

    const finishOutput = await outputItem(server.api, run.id, "finish");
    expect(finishOutput.attempt).toBe(2);
  });

  test("on_error continue, error_output, and stop behave as specified", async ({
    server,
    httpMock,
  }) => {
    // continue: input passes on with an error field.
    const continueDraft = linearWorkflow("Continue on error", [
      manualStep(),
      httpStep(
        "fail",
        "Fails",
        `${httpMock.url}/fail`,
        {},
        { on_error: "continue" },
      ),
      setStep("after", "After", [
        { path: "seen_code", value: "{{ $json.error.code }}" },
        { path: "seen_input", value: "{{ $json.value }}" },
      ]),
    ]);
    const { runId: continueRunId } = await createDraftAndRun(server.api, continueDraft, {
      trigger_node: "start",
      input: [{ json: { value: "kept" } }],
    });
    const continueRun = await server.api.waitForTerminalRun(continueRunId);
    expect(continueRun.status).toBe("success");
    const failedStep = stepOf(continueRun, "fail");
    expect(failedStep.status).toBe("failed");
    expect(failedStep.error.code).toBe("http_status");
    const afterOutput = await outputItem(server.api, continueRun.id, "after");
    expect(afterOutput.seen_code).toBe("http_status");
    expect(afterOutput.seen_input).toBe("kept");
    expect(afterOutput.error.message).toContain("503");

    // error_output: items go on the error port only.
    const errorOutputDraft = workflow("Error output", {
      nodes: [
        manualStep(),
        httpStep(
          "fail",
          "Fails",
          `${httpMock.url}/fail`,
          {},
          { on_error: "error_output" },
        ),
        setStep("caught", "Caught", [
          { path: "handled", value: "{{ $json.error.code }}" },
        ]),
        setStep("main", "Main path", [{ path: "ran", value: "yes" }]),
      ],
      edges: [
        edge("start", "fail"),
        edge("fail", "caught", "error"),
        edge("fail", "main", "main"),
      ],
    });
    const { runId: errorOutputRunId } = await createDraftAndRun(
      server.api,
      errorOutputDraft,
      { trigger_node: "start", input: [{ json: { value: "data" } }] },
    );
    const errorOutputRun = await server.api.waitForTerminalRun(errorOutputRunId);
    expect(errorOutputRun.status).toBe("success");
    expect(stepOf(errorOutputRun, "caught").status).toBe("success");
    const caught = await outputItem(server.api, errorOutputRun.id, "caught");
    expect(caught.handled).toBe("http_status");
    expect(caught.value).toBe("data");
    // The main branch received a skipped edge, so its step was skipped.
    expect(stepOf(errorOutputRun, "fail").item_counts.error).toBe(1);
    expect(stepOf(errorOutputRun, "main").status).toBe("skipped");

    // stop: the run fails at the step.
    const stopDraft = linearWorkflow("Stop on error", [
      manualStep(),
      httpStep("fail", "Fails", `${httpMock.url}/fail`),
      setStep("after", "Never", [{ path: "x", value: "y" }]),
    ]);
    const { runId: stopRunId } = await createDraftAndRun(server.api, stopDraft, {
      trigger_node: "start",
      input: [{ json: {} }],
    });
    const stopRun = await server.api.waitForTerminalRun(stopRunId);
    expect(stopRun.status).toBe("failed");
    expect(stopRun.error.node_id).toBe("fail");
    expect(stopRun.error.error.code).toBe("http_status");
    expect(stopRun.error.error.message).toContain("503");
    expect(stepOf(stopRun, "fail").status).toBe("failed");
    expect(stopRun.steps.some((s: any) => s.node_id === "after")).toBe(false);
  });

  test("logic steps branch, filter, merge, and stop in a real run", async ({ server }) => {
    const draft = workflow("Logic workflow", {
      nodes: [
        manualStep(),
        ifStep("cond", "Is urgent?", "{{ $json.urgent == true }}"),
        setStep("yes", "Yes", [{ path: "branch", value: "yes" }]),
        setStep("no", "No", [{ path: "branch", value: "no" }]),
        filterStep("only_yes", "Keep yes", {
          match: "all",
          conditions: [{ left: "{{ $json.branch }}", operator: "equals", right: "yes" }],
        }),
        stopStep("stop", "Stop with error", "Business rule failed"),
      ],
      edges: [
        edge("start", "cond"),
        edge("cond", "yes", "true"),
        edge("cond", "no", "false"),
        edge("yes", "only_yes"),
        edge("no", "only_yes"),
        edge("only_yes", "stop"),
      ],
    });
    const { runId } = await createDraftAndRun(server.api, draft, {
      trigger_node: "start",
      input: [{ json: { urgent: true } }],
    });
    const run = await server.api.waitForTerminalRun(runId);
    expect(run.status).toBe("failed");
    expect(run.error.error.message).toContain("Business rule failed");
    expect(stepOf(run, "yes").status).toBe("success");
    expect(stepOf(run, "no").status).toBe("skipped");
    const stopOutput = await server.api.stepData(run.id, "only_yes");
    expect(stopOutput.output.main[0].json.branch).toBe("yes");

    // Merge step smoke check with two branches.
    const mergeDraft = workflow("Merge workflow", {
      nodes: [
        manualStep(),
        setStep("left", "Left", [{ path: "side", value: "left" }]),
        setStep("right", "Right", [{ path: "side", value: "right" }]),
        mergeStep("joined", "Join"),
      ],
      edges: [
        edge("start", "left"),
        edge("start", "right"),
        edge("left", "joined", "main", "input_a"),
        edge("right", "joined", "main", "input_b"),
      ],
    });
    const { runId: mergeRunId } = await createDraftAndRun(server.api, mergeDraft, {
      trigger_node: "start",
      input: [{ json: {} }],
    });
    const mergeRun = await server.api.waitForTerminalRun(mergeRunId);
    expect(mergeRun.status).toBe("success");
    expect(stepOf(mergeRun, "joined").item_counts.main).toBe(2);
  });

  test("AI step uses the local OpenAI-compatible mock for text and structured output", async ({
    server,
    aiMock,
  }) => {
    const credential = await server.api.createCredential("Local AI", "ai", {
      base_url: `${aiMock.url}/v1`,
      api_key: "local-test-key",
    });

    const textDraft = linearWorkflow("AI text", [
      manualStep(),
      aiStep("ai", "Ask model", credential.id, {
        message: "Hello {{ $json.name }}",
        system_prompt: "Be brief.",
      }),
      setStep("answer", "Keep answer", [
        { path: "text", value: "{{ $json.text }}" },
      ]),
    ]);
    const { runId: textRunId } = await createDraftAndRun(server.api, textDraft, {
      trigger_node: "start",
      input: [{ json: { name: "Ada" } }],
    });
    const textRun = await server.api.waitForTerminalRun(textRunId);
    expect(textRun.status).toBe("success");
    const aiOutput = await outputItem(server.api, textRun.id, "ai");
    expect(aiOutput.text).toContain("Hello Ada");
    expect(aiOutput.model).toBe("mock-model");
    expect(aiOutput.usage.total_tokens).toBe(12);
    const answer = await outputItem(server.api, textRun.id, "answer");
    expect(answer.text).toBe(aiOutput.text);

    const completion = await aiMock.waitForRequest("/v1/chat/completions", (request) => request.method === "POST");
    expect(completion.headers.authorization).toBe("Bearer local-test-key");
    expect(completion.body.stream).toBe(true);
    expect(completion.body.messages.at(-1).content).toBe("Hello Ada");

    const structuredDraft = linearWorkflow("AI structured", [
      manualStep(),
      aiStep("ai", "Structured", credential.id, {
        message: "Summarize the input",
        output_format: "json_schema",
        output_schema: {
          type: "object",
          properties: {
            summary: { type: "string" },
            urgent: { type: "boolean" },
            items: { type: "array", items: { type: "string" } },
          },
          required: ["summary", "urgent", "items"],
          additionalProperties: false,
        },
      }),
    ]);
    const { runId: structuredRunId } = await createDraftAndRun(
      server.api,
      structuredDraft,
      { trigger_node: "start", input: [{ json: { note: "hello" } }] },
    );
    const structuredRun = await server.api.waitForTerminalRun(structuredRunId);
    expect(structuredRun.status).toBe("success");
    const structured = await outputItem(server.api, structuredRun.id, "ai");
    expect(structured.data).toEqual({ summary: "mock summary", urgent: false, items: ["a", "b"] });
    expect(JSON.parse(structured.text)).toEqual(structured.data);

    // The mock also answers the models list and credential connection test.
    const models = await server.api.request<string[]>(`/api/credentials/${credential.id}/models`);
    expect(models).toEqual(["mock-model", "mock-model-mini"]);
    const tested = await server.api.request<{ ok: boolean; message: string }>(
      `/api/credentials/${credential.id}/test`,
      { method: "POST", body: {} },
    );
    expect(tested.ok).toBe(true);
  });
});

test.describe("form trigger", () => {
  test("validates, preserves input, submits, and shows the confirmation page", async ({
    page,
    server,
  }) => {
    const path = unique("contact");
    const draft = linearWorkflow("Contact form", [
      formTrigger("form", "Contact form", path, {
        title: "Contact us",
        description: "Tell us how we can help.",
        submit_label: "Send request",
        ending: "message",
        ending_message: "Thanks for reaching out. We will reply soon.",
        fields: [
          { key: "name", label: "Your name", type: "text", required: true, placeholder: "Ada", options: [] },
          { key: "email", label: "Email", type: "email", required: true, placeholder: "", options: [] },
          { key: "topic", label: "Topic", type: "select", required: true, placeholder: "", options: ["support", "sales"] },
          { key: "subscribe", label: "Subscribe to updates", type: "checkbox", required: false, placeholder: "", options: [] },
          { key: "source", label: "Source", type: "hidden", required: false, placeholder: "campaign", options: [] },
        ],
      }),
      setStep("record", "Record", [
        { path: "recorded_name", value: "{{ $json.name }}" },
      ]),
    ]);
    const { workflow: created } = await createPublished(server.api, draft);

    await page.goto(`${server.baseUrl}/form/${path}`);
    await expect(page.getByRole("heading", { level: 1, name: "Contact us" })).toBeVisible();
    await expect(page.getByText("Tell us how we can help.")).toBeVisible();

    // Server-side validation keeps what was typed and lists the problems.
    const invalidBody = new URLSearchParams({ name: "Ada", email: "", topic: "" });
    const invalidResponse = await fetch(`${server.baseUrl}/form/${path}`, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: invalidBody.toString(),
    });
    expect(invalidResponse.status).toBe(422);
    const invalidHtml = await invalidResponse.text();
    expect(invalidHtml).toContain("Fix the highlighted fields and try again.");
    expect(invalidHtml).toContain("Enter an email address.");
    expect(invalidHtml).toContain('value="Ada"');
    const runsBeforeSubmit = await server.api.listRuns({ workflow_id: created.id });
    expect(runsBeforeSubmit.runs).toHaveLength(0);

    // In the browser, required fields block an incomplete submit without losing input.
    const email = page.getByLabel("Email");
    await page.getByLabel("Your name").fill("Ada");
    await page.getByRole("button", { name: "Send request" }).click();
    await expect(page).toHaveURL(`${server.baseUrl}/form/${path}`);
    await expect(page.getByLabel("Your name")).toHaveValue("Ada");
    await expect(page.locator("form")).toBeVisible();
    expect((await server.api.listRuns({ workflow_id: created.id })).runs).toHaveLength(0);

    await email.fill("ada@example.com");
    await page.getByLabel("Topic").selectOption("support");
    await page.getByLabel("Subscribe to updates").check();
    await page.getByRole("button", { name: "Send request" }).click();

    await expect(page).toHaveURL(/\/form\/.+\?done=/);
    await expect(page.getByText("Thanks for reaching out. We will reply soon.")).toBeVisible();
    // Reloading the receipt does not submit a second run.
    await page.reload();
    await expect(page.getByText("Thanks for reaching out. We will reply soon.")).toBeVisible();

    const runs = await poll(
      "published form run",
      () => server.api.listRuns({ workflow_id: created.id }),
      (pageData) => pageData.runs.length >= 1 && pageData.runs[0].status === "success",
    );
    expect(runs.runs).toHaveLength(1);
    const run = await server.api.runDetail(runs.runs[0].id);
    expect(stepOf(run, "form").status).toBe("success");
    const triggerOutput = await outputItem(server.api, run.id, "form");
    expect(triggerOutput).toMatchObject({
      name: "Ada",
      email: "ada@example.com",
      topic: "support",
      subscribe: true,
      source: "campaign",
    });
    const recorded = await outputItem(server.api, run.id, "record");
    expect(recorded.recorded_name).toBe("Ada");
  });

  test("redirect ending sends the visitor to the configured address", async ({ server }) => {
    const path = unique("redirect-form");
    const draft = linearWorkflow("Redirect form", [
      formTrigger("form", "Redirect form", path, {
        title: "Redirect form",
        ending: "redirect",
        ending_url: "/thank-you",
        fields: [
          { key: "name", label: "Name", type: "text", required: true, placeholder: "", options: [] },
        ],
      }),
      setStep("done", "Done", [{ path: "ok", value: "yes" }]),
    ]);
    const { workflow: created } = await createPublished(server.api, draft);
    const response = await fetch(`${server.baseUrl}/form/${path}`, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({ name: "Ada" }).toString(),
      redirect: "manual",
    });
    expect(response.status).toBe(303);
    expect(response.headers.get("location")).toBe("/thank-you");
    const runs = await poll(
      "redirect form run",
      () => server.api.listRuns({ workflow_id: created.id }),
      (pageData) => pageData.runs.some((run: any) => run.status === "success"),
    );
    expect(runs.runs[0].mode).toBe("published");
  });

  test("last step ending shows the workflow output on the form page", async ({ server }) => {
    const path = unique("last-step-form");
    const draft = linearWorkflow("Last step form", [
      formTrigger("form", "Feedback form", path, {
        title: "Feedback",
        ending: "last_step",
        fields: [
          { key: "note", label: "Note", type: "text", required: true, placeholder: "", options: [] },
        ],
      }),
      setStep("process", "Process", [
        { path: "processed", value: "Got: {{ $json.note }}" },
      ]),
    ]);
    await createPublished(server.api, draft);

    const form = new URLSearchParams({ note: "great product" });
    const response = await fetch(`${server.baseUrl}/form/${path}`, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: form.toString(),
      redirect: "manual",
    });
    expect([302, 303, 307]).toContain(response.status);
    const location = response.headers.get("location");
    expect(location).toMatch(/\?done=/);
    const page = await fetch(`${server.baseUrl}${location}`);
    expect(page.status).toBe(200);
    const html = await page.text();
    expect(html).toContain("Feedback");
    expect(html).toContain("Got: great product");
  });
});

test.describe("chat trigger", () => {
  test("public chat page sends a message and shows the reply and history", async ({
    page,
    server,
  }) => {
    const path = unique("support-chat");
    const draft = linearWorkflow("Support chat", [
      chatTrigger("chat", "Support chat", path, {
        welcome_message: "Welcome to support. How can we help?",
      }),
      setStep("reply", "Reply", [
        { path: "text", value: "Echo: {{ $json.message }}" },
      ]),
    ]);
    const { workflow: created } = await createPublished(server.api, draft);

    await page.goto(`${server.baseUrl}/chat/${path}`);
    await expect(page.getByRole("heading", { level: 1, name: "Support chat" })).toBeVisible();
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText(
      "Welcome to support. How can we help?",
    );
    await page.getByLabel("Message").fill("hello from the chat");
    await page.getByRole("button", { name: "Send" }).click();
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText("hello from the chat");
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText("Echo: hello from the chat");

    const runs = await poll(
      "published chat run",
      () => server.api.listRuns({ workflow_id: created.id }),
      (pageData) => pageData.runs.length >= 1 && pageData.runs[0].status === "success",
    );
    const run = await server.api.runDetail(runs.runs[0].id);
    const chatOutput = await outputItem(server.api, run.id, "reply");
    expect(chatOutput.text).toBe("Echo: hello from the chat");
    expect(chatOutput.message).toBe("hello from the chat");

    // History is stored per session and shown again after reload.
    await page.reload();
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText("hello from the chat");
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText("Echo: hello from the chat");
  });

  test("shared password chat unlocks with the credential's token", async ({ page, server }) => {
    const credential = await server.api.createCredential("Chat password", "bearer", {
      token: "let-me-in-token",
    });
    const path = unique("private-chat");
    const draft = linearWorkflow("Private chat", [
      chatTrigger("chat", "Private chat", path, {
        access: "password",
        password_credential: credential.id,
        welcome_message: "Secret welcome",
      }),
      setStep("reply", "Reply", [{ path: "text", value: "Private reply" }]),
    ]);
    await createPublished(server.api, draft);

    const unlock = (password: string) =>
      fetch(`${server.baseUrl}/chat/${path}/unlock`, {
        method: "POST",
        headers: {
          "content-type": "application/x-www-form-urlencoded",
          origin: server.baseUrl,
        },
        body: new URLSearchParams({ password }).toString(),
        redirect: "manual",
      });

    const wrong = await unlock("wrong-password");
    expect(wrong.status).toBe(401);
    expect(await wrong.text()).toContain("That password is not correct. Try again.");

    const right = await unlock("let-me-in-token");
    expect([302, 303]).toContain(right.status);
    expect(right.headers.get("location")).toBe(`/chat/${path}`);
    const setCookie = right.headers.getSetCookie();
    expect(setCookie.length).toBeGreaterThan(0);
    const [name, value] = setCookie[0]!.split(";")[0]!.split("=");
    await page.context().addCookies([{ name: name!, value: value!, url: server.baseUrl }]);

    await page.goto(`${server.baseUrl}/chat/${path}`);
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText("Secret welcome");
    await page.getByLabel("Message").fill("private hello");
    await page.getByRole("button", { name: "Send" }).click();
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText("Private reply");
  });

  // Known app bug reported to the orchestrator: the server sends
  // Referrer-Policy: no-referrer, so Chromium posts the unlock form with
  // `Origin: null` and the chat origin check answers "Requests from other
  // origins are not allowed." This test asserts the expected browser behavior.
  test("shared password chat unlocks from the browser form", async ({ page, server }) => {
    test.fail(
      true,
      "Known app bug: Chromium sends Origin: null on the unlock form POST because of Referrer-Policy: no-referrer, and the server rejects it.",
    );
    const credential = await server.api.createCredential("Chat password", "bearer", {
      token: "let-me-in-token",
    });
    const path = unique("browser-private-chat");
    const draft = linearWorkflow("Browser private chat", [
      chatTrigger("chat", "Browser private chat", path, {
        access: "password",
        password_credential: credential.id,
        welcome_message: "Secret welcome",
      }),
      setStep("reply", "Reply", [{ path: "text", value: "Private reply" }]),
    ]);
    await createPublished(server.api, draft);

    await page.goto(`${server.baseUrl}/chat/${path}`);
    await expect(page.getByLabel("Password")).toBeVisible();
    await page.getByLabel("Password").fill("wrong-password");
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page.getByRole("alert")).toContainText("password is not correct");

    await page.getByLabel("Password").fill("let-me-in-token");
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page).toHaveURL(new RegExp(`/chat/${path}$`));
    await expect(page.getByRole("log", { name: "Conversation" })).toContainText("Secret welcome");
  });
});

test.describe("schedule trigger", () => {
  test("presents a preview of the next times", async ({ server }) => {
    const preview = await server.api.previewSchedule("0 9 * * 1-5", "America/New_York", 3);
    expect(preview.next).toHaveLength(3);
    for (const next of preview.next) {
      expect(Number.isNaN(Date.parse(next))).toBe(false);
    }
  });

  test("published interval schedule starts runs and unpublishing stops it", async ({ server }) => {
    const draft = linearWorkflow(
      "Scheduled workflow",
      [
        scheduleTrigger("tick", "Every moment", { mode: "interval", interval: 250 }),
        setStep("mark", "Mark", [
          { path: "saw_schedule", value: "{{ $json.scheduled_at }}" },
        ]),
      ],
      { timezone: "UTC" },
    );
    const { workflow: created } = await createPublished(server.api, draft);

    const runs = await poll(
      "scheduled run",
      () => server.api.listRuns({ workflow_id: created.id }),
      (pageData) =>
        pageData.runs.some((run: any) => run.mode === "published" && run.status === "success"),
      { timeout: 10_000 },
    );
    const runId = runs.runs.find((run: any) => run.status === "success").id;
    const run = await server.api.runDetail(runId);
    expect(run.status).toBe("success");
    expect(run.mode).toBe("published");
    const markOutput = await outputItem(server.api, runId, "mark");
    expect(typeof markOutput.saw_schedule).toBe("string");
    expect(Number.isNaN(Date.parse(markOutput.saw_schedule))).toBe(false);
    expect(markOutput.saw_schedule).toContain("T");

    await server.api.unpublish(created.id);
    // Allow any in-flight fire to settle, then confirm no new runs start.
    await new Promise((resolve) => setTimeout(resolve, 600));
    const before = (await server.api.listRuns({ workflow_id: created.id })).runs.length;
    await new Promise((resolve) => setTimeout(resolve, 700));
    const after = (await server.api.listRuns({ workflow_id: created.id })).runs.length;
    expect(after).toBe(before);
  });
});

test.describe("Telegram trigger and action", () => {
  test("a polled message starts a run and the action sends a message", async ({
    telegramServer,
    telegramMock,
  }) => {
    const server = telegramServer;
    const credential = await server.api.createCredential("Test bot", "telegram", {
      token: telegramMock.token,
    });
    const draft = linearWorkflow("Telegram echo", [
      telegramTrigger("bot", "Bot messages", credential.id),
      setStep("prepare", "Prepare", [
        { path: "reply", value: "Echo {{ $json.text }}" },
      ]),
      telegramSendStep(
        "send",
        "Send reply",
        credential.id,
        "{{ $json.chat_id }}",
        "{{ $json.reply }}",
      ),
    ]);
    const { workflow: created } = await createPublished(server.api, draft);

    // Publishing starts the poller for the bot credential.
    await telegramMock.waitForRequest("/bot" + telegramMock.token + "/getUpdates", () => true, 10_000);

    telegramMock.pushTextMessage("hello bot", 4242);
    const runs = await poll(
      "telegram triggered run",
      () => server.api.listRuns({ workflow_id: created.id }),
      (pageData) =>
        pageData.runs.some((run: any) => run.mode === "published" && run.status === "success"),
      { timeout: 10_000 },
    );
    const runId = runs.runs.find((run: any) => run.status === "success").id;
    const run = await server.api.runDetail(runId);
    expect(stepOf(run, "bot").status).toBe("success");
    const triggerOut = await outputItem(server.api, runId, "bot");
    expect(triggerOut.text).toBe("hello bot");
    expect(triggerOut.chat_id).toBe(4242);
    expect(triggerOut.is_command).toBe(false);

    const prepareOut = await outputItem(server.api, runId, "prepare");
    expect(prepareOut.reply).toBe("Echo hello bot");

    await poll(
      "Telegram sendMessage",
      () => telegramMock.sentMessages(),
      (messages) => messages.length >= 1,
    );
    const sent = telegramMock.sentMessages()[0];
    expect(String(sent.chat_id)).toBe("4242");
    expect(sent.text).toBe("Echo hello bot");
    expect(telegramMock.requests.some((request) => request.path.includes("/getMe"))).toBe(false);
  });
});

test.describe("workflow call trigger and error workflows", () => {
  test("a published workflow calls another workflow through the workflow call trigger", async ({
    server,
  }) => {
    const childDraft = linearWorkflow("Child workflow", [
      step("called", "trigger.workflow_call", "Called by workflow"),
      setStep("child_set", "Child set", [
        { path: "child_saw", value: "{{ $json.value }}" },
      ]),
    ]);
    const { workflow: child } = await createPublished(server.api, childDraft);

    const parentDraft = linearWorkflow("Parent workflow", [
      manualStep(),
      runWorkflowStep("call", "Call child", child.id, { wait: true, mode: "all" }),
      setStep("parent_set", "Parent set", [
        { path: "parent_saw", value: "{{ $json.child_saw }}" },
      ]),
    ]);
    const { runId: parentRunId } = await createDraftAndRun(server.api, parentDraft, {
      trigger_node: "start",
      input: [{ json: { value: "from parent" } }],
    });
    const run = await server.api.waitForTerminalRun(parentRunId);
    expect(run.status).toBe("success");
    expect(stepOf(run, "call").status).toBe("success");
    const parentOut = await outputItem(server.api, run.id, "parent_set");
    expect(parentOut.parent_saw).toBe("from parent");

    const children = await server.api.listRuns({ workflow_id: child.id });
    expect(children.runs).toHaveLength(1);
    const childRun = await server.api.runDetail(children.runs[0].id);
    expect(childRun.status).toBe("success");
    expect(childRun.parent_run_id).toBe(run.id);
    expect(stepOf(childRun, "called").status).toBe("success");
    const childOut = await outputItem(server.api, childRun.id, "child_set");
    expect(childOut.child_saw).toBe("from parent");
  });

  test("a published failure starts the configured error workflow with error data", async ({
    server,
    httpMock,
  }) => {
    const handlerDraft = linearWorkflow("Error handler", [
      step("on_error", "trigger.error", "On error"),
      setStep("report", "Report", [
        { path: "code", value: "{{ $json.error_code }}" },
        { path: "failed_run", value: "{{ $json.run_id }}" },
        { path: "failed_workflow", value: "{{ $json.workflow.name }}" },
        { path: "failed_step", value: "{{ $json.failed_step }}" },
      ]),
    ]);
    const { workflow: handler } = await createPublished(server.api, handlerDraft);

    const path = unique("failing-hook");
    const failingDraft = linearWorkflow(
      "Failing published workflow",
      [
        webhookTrigger("hook", "Hook", path),
        httpStep("call", "Call failing service", `${httpMock.url}/fail`),
        setStep("after", "Never", [{ path: "x", value: "y" }]),
      ],
      { error_workflow: handler.id },
    );
    const { workflow: failing } = await createPublished(server.api, failingDraft);

    const response = await postJson(`${server.baseUrl}/hook/${path}`, { order: 1 });
    expect(response.status).toBe(202);
    const { run_id: failedRunId } = (await response.json()) as { run_id: string };

    const failedRun = await server.api.waitForTerminalRun(failedRunId);
    expect(failedRun.status).toBe("failed");
    expect(failedRun.error.node_id).toBe("call");
    expect(failedRun.error.error.code).toBe("http_status");

    const errorRuns = await poll(
      "error workflow run",
      () => server.api.listRuns({ workflow_id: handler.id }),
      (pageData) => pageData.runs.some((run: any) => run.mode === "error" && run.status === "success"),
      { timeout: 10_000 },
    );
    const errorSummary = errorRuns.runs.find((run: any) => run.mode === "error");
    const errorRun = await server.api.runDetail(errorSummary.id);
    expect(errorRun.status).toBe("success");
    expect(errorRun.workflow_id).toBe(handler.id);
    const report = await outputItem(server.api, errorRun.id, "report");
    expect(report.code).toBe("http_status");
    expect(report.failed_run).toBe(failedRunId);
    expect(report.failed_workflow).toBe("Failing published workflow");
    expect(report.failed_step).toBe("call");

    // Manual failures do not start an error workflow.
    const manualRunsBefore = (await server.api.listRuns({ workflow_id: handler.id })).runs.length;
    await server.api.run(failing.id, { trigger_node: "hook", input: [{ json: { order: 2 } }] });
    const manualRun = await server.api.listRuns({ workflow_id: failing.id });
    const manualId = manualRun.runs.find((run: any) => run.mode === "manual").id;
    await server.api.waitForTerminalRun(manualId);
    await new Promise((resolve) => setTimeout(resolve, 400));
    const manualRunsAfter = (await server.api.listRuns({ workflow_id: handler.id })).runs.length;
    expect(manualRunsAfter).toBe(manualRunsBefore);
  });
});

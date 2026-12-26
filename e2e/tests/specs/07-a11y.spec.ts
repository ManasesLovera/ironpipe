import { applyTheme, expectAccessible } from "../support/a11y";
import { expect, signInContext, test } from "../support/fixtures";
import {
  approvalStep,
  chatTrigger,
  createPublished,
  createDraftAndRun,
  formTrigger,
  linearWorkflow,
  manualStep,
  resumeUrlFor,
  setStep,
  stopStep,
  unique,
  waitStep,
} from "../support/workflows";

const THEMES = ["light", "dark"] as const;

async function openWithTheme(
  page: any,
  baseUrl: string,
  path: string,
  theme: "light" | "dark",
) {
  await page.emulateMedia({ colorScheme: theme });
  await page.goto(`${baseUrl}/healthz`);
  await page.evaluate((value: string) => {
    localStorage.setItem("ironpipe.theme", value);
  }, theme);
  await page.goto(`${baseUrl}${path}`);
}

test.describe("accessibility", () => {
  test("setup and sign-in pages pass the audit in both themes", async ({ page, blankServer }) => {
    const server = blankServer;
    for (const theme of THEMES) {
      await openWithTheme(page, server.baseUrl, "/setup", theme);
      await expect(page.getByRole("heading", { level: 1, name: "Set up ironpipe" })).toBeVisible();
      await expect(page.getByLabel("Full name")).toBeVisible();
      await expect(page.getByLabel("Email")).toBeVisible();
      await expectAccessible(page, `setup (${theme})`);
    }

    await server.api.setup("a11y password 123", "UTC");
    for (const theme of THEMES) {
      await openWithTheme(page, server.baseUrl, "/signin", theme);
      await expect(page.getByRole("heading", { level: 1, name: "Sign in" })).toBeVisible();
      await expectAccessible(page, `sign-in (${theme})`);
    }
  });

  test("every app and public page passes the audit in both themes", async ({
    page,
    server,
    context,
  }) => {
    await signInContext(context, server);
    await server.api.saveVariables({ support_email: "help@example.com" });
    await server.api.createCredential("Support AI", "ai", {
      base_url: "http://127.0.0.1:9/v1",
      api_key: "not-used",
    });
    await server.api.createCredential("Support header", "header", {
      name: "X-Api-Key",
      value: "not-used",
    });

    const editorWorkflow = await server.api.createWorkflow(
      linearWorkflow("A11y editor workflow", [
        manualStep("start", "Manual start"),
        setStep("greet", "Add greeting", [
          { path: "greeting", value: "Hello, {{ $json.name }}!" },
        ]),
      ]),
    );
    const publishedFormPath = unique("a11y-form");
    await createPublished(
      server.api,
      linearWorkflow("A11y form workflow", [
        formTrigger("form", "Form", publishedFormPath, {
          title: "A11y contact form",
          description: "A short description.",
          fields: [
            { key: "name", label: "Name", type: "text", required: true, placeholder: "Ada", options: [] },
            { key: "topic", label: "Topic", type: "select", required: true, placeholder: "", options: ["one", "two"] },
            { key: "ok", label: "Send updates", type: "checkbox", required: false, placeholder: "", options: [] },
          ],
        }),
        setStep("done", "Done", [{ path: "seen", value: "{{ $json.name }}" }]),
      ]),
    );

    const chatPath = unique("a11y-chat");
    await createPublished(
      server.api,
      linearWorkflow("A11y chat workflow", [
        chatTrigger("chat", "Chat", chatPath, { welcome_message: "Hello from support" }),
        setStep("reply", "Reply", [{ path: "text", value: "Reply" }]),
      ]),
    );

    const failedDraft = linearWorkflow("A11y failed workflow", [
      manualStep(),
      stopStep("stop", "Stop", "Intentional failure"),
    ]);
    const { workflow: failedWorkflow, runId: failedRunId } = await createDraftAndRun(
      server.api,
      failedDraft,
      { trigger_node: "start", input: [{ json: {} }] },
    );
    await server.api.waitForTerminalRun(failedRunId);

    const successDraft = linearWorkflow("A11y success workflow", [
      manualStep(),
      setStep("ok", "Ok", [{ path: "ok", value: "yes" }]),
    ]);
    const { workflow: successWorkflow, runId: successRunId } = await createDraftAndRun(
      server.api,
      successDraft,
      { trigger_node: "start" },
    );
    await server.api.waitForTerminalRun(successRunId);

    const approvalDraft = linearWorkflow("A11y approval", [
      manualStep(),
      approvalStep("approve", "Approve", {
        message: "Approve the request?",
        details: "Some details.",
        allow_comment: true,
      }),
    ]);
    const { runId: approvalRunId } = await createDraftAndRun(server.api, approvalDraft, {
      trigger_node: "start",
      input: [{ json: {} }],
    });
    await server.api.waitForRun(
      approvalRunId,
      (run: any) => run.status === "waiting" && run.steps.some((s: any) => s.status === "waiting"),
      "approval wait",
    );
    const approvalUrl = new URL(await resumeUrlFor(server.api, approvalRunId, "approve"));

    const waitFormDraft = linearWorkflow("A11y wait form", [
      manualStep(),
      waitStep("wait", "Wait form", {
        mode: "form",
        title: "A11y waiting form",
        fields: [
          { key: "answer", label: "Answer", type: "text", required: true, placeholder: "", options: [] },
        ],
      }),
    ]);
    const { runId: waitFormRunId } = await createDraftAndRun(server.api, waitFormDraft, {
      trigger_node: "start",
      input: [{ json: {} }],
    });
    await server.api.waitForRun(
      waitFormRunId,
      (run: any) => run.status === "waiting" && run.steps.some((s: any) => s.status === "waiting"),
      "form wait",
    );
    const waitFormUrl = new URL(await resumeUrlFor(server.api, waitFormRunId, "wait"));

    type Case = {
      name: string;
      path: string;
      ready: () => Promise<void>;
    };

    const cases: Case[] = [
      {
        name: "workflows",
        path: "/",
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();
          await expect(page.getByRole("link", { name: "A11y editor workflow" })).toBeVisible();
        },
      },
      {
        name: "editor with inspector",
        path: `/workflows/${editorWorkflow.id}`,
        ready: async () => {
          await expect(page.getByLabel("Workflow name")).toHaveValue("A11y editor workflow");
          await page.getByRole("group", { name: /^Add greeting,/ }).click();
          await expect(page.getByRole("complementary", { name: "Add greeting settings" })).toBeVisible();
        },
      },
      {
        name: "editor with publish dialog",
        path: `/workflows/${editorWorkflow.id}`,
        ready: async () => {
          await expect(page.getByLabel("Workflow name")).toHaveValue("A11y editor workflow");
          await page.getByRole("button", { name: "Publish", exact: true }).click();
          await expect(page.getByRole("dialog", { name: /Publish A11y editor workflow/ })).toBeVisible();
        },
      },
      {
        name: "runs list",
        path: "/runs",
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Runs" })).toBeVisible();
          await expect(page.getByRole("table", { name: "Runs" })).toBeVisible();
        },
      },
      {
        name: "failed run detail",
        path: `/runs/${failedRunId}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "A11y failed workflow" })).toBeVisible();
          await expect(page.getByRole("alert")).toContainText("Intentional failure");
        },
      },
      {
        name: "success run detail",
        path: `/runs/${successRunId}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "A11y success workflow" })).toBeVisible();
        },
      },
      {
        name: "credentials",
        path: "/credentials",
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Credentials" })).toBeVisible();
          await expect(page.getByRole("list", { name: "Credentials" })).toContainText("Support AI");
        },
      },
      {
        name: "variables",
        path: "/variables",
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Variables" })).toBeVisible();
          await expect(page.getByRole("list", { name: "Variables" })).toContainText("support_email");
        },
      },
      {
        name: "settings",
        path: "/settings",
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Settings" })).toBeVisible();
          await expect(page.getByText("Appearance")).toBeVisible();
          await expect(page.getByLabel("Full name")).toBeVisible();
          await expect(page.getByLabel("Email")).toBeVisible();
        },
      },
      {
        name: "public form",
        path: `/form/${publishedFormPath}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "A11y contact form" })).toBeVisible();
          await expect(page.getByLabel("Name")).toBeVisible();
        },
      },
      {
        name: "public chat",
        path: `/chat/${chatPath}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "A11y chat workflow" })).toBeVisible();
          await expect(page.getByRole("log", { name: "Conversation" })).toContainText("Hello from support");
        },
      },
      {
        name: "approval resume page",
        path: `${approvalUrl.pathname}${approvalUrl.search}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Approve the request?" })).toBeVisible();
          await expect(page.getByRole("button", { name: "Approve" })).toBeVisible();
        },
      },
      {
        name: "wait form resume page",
        path: `${waitFormUrl.pathname}${waitFormUrl.search}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "A11y waiting form" })).toBeVisible();
          await expect(page.getByLabel("Answer")).toBeVisible();
        },
      },
      {
        name: "public not found page",
        path: `/resume/${"b".repeat(64)}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Link not found" })).toBeVisible();
        },
      },
      {
        name: "public form error page",
        path: `/form/${unique("missing-form")}`,
        ready: async () => {
          await expect(page.getByRole("heading", { level: 1, name: "Page not found" })).toBeVisible();
        },
      },
    ];

    for (const theme of THEMES) {
      for (const item of cases) {
        await openWithTheme(page, server.baseUrl, item.path, theme);
        await item.ready();
        await expectAccessible(page, `${item.name} (${theme})`);
        if (theme === "dark") {
          // Leave the page in a state that closes any dialog before moving on.
          await page.keyboard.press("Escape");
        }
      }
    }
    void successWorkflow;
    void failedWorkflow;
  });

  test("focus rings stay visible during keyboard navigation in both themes", async ({
    page,
    server,
    context,
  }) => {
    await signInContext(context, server);
    const wf = await server.api.createWorkflow(
      linearWorkflow("Focus workflow", [
        manualStep("start", "Manual start"),
        setStep("set", "Set value", [{ path: "a", value: "b" }]),
      ]),
    );
    const pages = ["/", "/credentials", "/variables", "/settings", `/workflows/${wf.id}`];
    for (const theme of THEMES) {
      for (const path of pages) {
        await openWithTheme(page, server.baseUrl, path, theme);
        await page.waitForLoadState("networkidle");
        await page.keyboard.press("Tab");
        const focus = await page.evaluate(() => {
          const element = document.activeElement as HTMLElement | null;
          if (!element || element === document.body) return null;
          const style = getComputedStyle(element);
          return {
            tag: element.tagName.toLowerCase(),
            label: element.getAttribute("aria-label") ?? element.textContent?.trim().slice(0, 40) ?? "",
            outlineStyle: style.outlineStyle,
            outlineWidth: Number.parseFloat(style.outlineWidth),
          };
        });
        expect(focus, `first Tab focus on ${path} (${theme})`).not.toBeNull();
        expect(focus!.outlineStyle, `outline style on ${path} (${theme})`).not.toBe("none");
        expect(focus!.outlineWidth, `outline width on ${path} (${theme})`).toBeGreaterThanOrEqual(2);
      }
    }
  });

  test("public pages follow the operating system theme and keep contrast", async ({
    page,
    server,
  }) => {
    const formPath = unique("theme-form");
    await createPublished(
      server.api,
      linearWorkflow("Theme form", [
        formTrigger("form", "Form", formPath, {
          title: "Theme form",
          fields: [
            { key: "name", label: "Name", type: "text", required: true, placeholder: "", options: [] },
          ],
        }),
        setStep("done", "Done", [{ path: "ok", value: "yes" }]),
      ]),
    );
    for (const theme of THEMES) {
      await page.emulateMedia({ colorScheme: theme });
      await page.goto(`${server.baseUrl}/form/${formPath}`);
      await expect(page.getByRole("heading", { level: 1, name: "Theme form" })).toBeVisible();
      const background = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
      if (theme === "dark") {
        expect(background).not.toBe("rgb(245, 245, 246)");
      } else {
        expect(background).toBe("rgb(245, 245, 246)");
      }
      await expectAccessible(page, `theme form (${theme})`);
      await applyTheme(page, theme);
    }
  });
});

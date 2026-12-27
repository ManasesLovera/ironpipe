import { expect, test, stepOf } from "../support/fixtures";
import { poll } from "../support/server";
import { linearWorkflow, manualStep, stopStep } from "../support/workflows";

async function waitDraft(
  server: any,
  workflowId: string,
  done: (detail: any) => boolean,
  what: string,
) {
  return await poll(
    what,
    () => server.api.workflow(workflowId),
    done,
    { timeout: 8_000 },
  );
}

async function waitSaved(page: any) {
  await expect(page.getByRole("status").filter({ hasText: "Saved" }).first()).toBeVisible();
}

test.describe("workflow editor", () => {
  test("builds a workflow by mouse, runs it, publishes, edits, and restores a version", async ({
    page,
    server,
    signIn,
  }) => {
    await signIn(page);
    await page.goto(server.baseUrl);
    await expect(page.getByRole("heading", { level: 1, name: "Workflows" })).toBeVisible();

    // Create a blank workflow from the workflows page.
    await page.getByRole("button", { name: "New workflow", exact: true }).first().click();
    const createDialog = page.getByRole("dialog", { name: "New workflow" });
    await expect(createDialog).toBeVisible();
    await createDialog.getByLabel("Workflow name").fill("Mouse built workflow");
    await createDialog.getByRole("button", { name: "Create workflow" }).click();
    await expect(page).toHaveURL(/\/workflows\/[0-9a-f-]+$/i);
    const workflowId = page.url().split("/").pop()!;
    await expect(page.getByLabel("Workflow name")).toHaveValue("Mouse built workflow");

    const manualNode = page.getByRole("group", { name: /^Manual start,/ });
    await expect(manualNode).toBeVisible();

    // Select the trigger and add a Set step with the toolbar's add-step menu.
    await manualNode.click();
    await page.getByRole("button", { name: "Add step", exact: true }).click();
    const picker = page.getByRole("dialog", { name: "Search steps" });
    await expect(picker).toBeVisible();
    await picker.getByRole("combobox").fill("set");
    await picker.getByRole("option").first().click();
    await expect(picker).toBeHidden();

    const setNode = page.getByRole("group", { name: /^Set,/ });
    await expect(setNode).toBeVisible();
    // The new step is connected to the trigger and selected in the inspector.
    await waitDraft(server, workflowId, (d) => d.draft.edges.length === 1, "the edge to be saved");
    const inspector = page.getByRole("complementary", { name: "Set settings" });
    await expect(inspector).toBeVisible();

    // Rename the step and add a field with an expression value.
    await inspector.getByLabel("Step name").fill("Add greeting");
    const greetingInspector = page.getByRole("complementary", { name: "Add greeting settings" });
    await expect(greetingInspector).toBeVisible();
    await greetingInspector.getByRole("button", { name: "Add to fields" }).click();
    await greetingInspector.getByLabel("Field path").fill("greeting");
    const valueEditor = greetingInspector.getByRole("textbox", { name: "Value", exact: true });
    await valueEditor.click();
    await valueEditor.fill("Hello, {{ $json.name }}!");
    await waitSaved(page);
    await waitDraft(
      server,
      workflowId,
      (d) =>
        d.draft.nodes.some(
          (node: any) =>
            node.name === "Add greeting" &&
            node.params.fields?.[0]?.path === "greeting" &&
            node.params.fields?.[0]?.value === "Hello, {{ $json.name }}!",
        ),
      "the renamed step and field to be saved",
    );
    await expect(page.getByRole("group", { name: /^Add greeting, Set step/ })).toBeVisible();

    // Test run with input data.
    await page.getByRole("button", { name: "Test run" }).click();
    const runDialog = page.getByRole("dialog", { name: "Test run" });
    await expect(runDialog).toBeVisible();
    await runDialog.getByLabel("Input").fill('[{"json": {"name": "Ada"}}]');
    await runDialog.getByRole("button", { name: "Run workflow" }).click();
    await expect(runDialog).toBeHidden();
    await expect(page.getByRole("group", { name: /^Add greeting, Set step, Success/ })).toBeVisible({
      timeout: 15_000,
    });
    await expect(page.getByRole("group", { name: /^Manual start, Manual trigger step, Success/ })).toBeVisible();

    const runs = await poll(
      "manual run",
      () => server.api.listRuns({ workflow_id: workflowId }),
      (pageData) => pageData.runs.some((run: any) => run.status === "success"),
    );
    const runId = runs.runs.find((run: any) => run.status === "success").id;
    const run = await server.api.runDetail(runId);
    const output = await server.api.stepData(runId, "set");
    expect(output.output.main[0].json.greeting).toBe("Hello, Ada!");
    expect(stepOf(run, "set").status).toBe("success");

    // The output data is visible in the inspector's Output tab.
    await page.getByRole("group", { name: /^Add greeting, Set step, Success/ }).click();
    const selectedInspector = page.getByRole("complementary", { name: "Add greeting settings" });
    await expect(selectedInspector).toBeVisible();
    await selectedInspector.getByRole("tab", { name: "Output" }).click();
    await expect(selectedInspector).toContainText("Hello, Ada!");
    await expect(selectedInspector).toContainText("greeting");

    // Publish version 1.
    await page.getByRole("button", { name: "Publish", exact: true }).click();
    const publishDialog = page.getByRole("dialog", { name: "Publish Mouse built workflow" });
    await expect(publishDialog).toBeVisible();
    await publishDialog.getByLabel("Version name").fill("First version");
    await publishDialog.getByLabel("Description").fill("Initial greeting");
    await publishDialog.getByRole("button", { name: "Publish workflow" }).click();
    await expect(publishDialog).toBeHidden();
    await expect(page.getByRole("switch", { name: "Active" })).toHaveAttribute("aria-checked", "true");
    await waitDraft(server, workflowId, (d) => Boolean(d.published_version_id), "version 1 to be published");

    // Edit the draft and publish version 2.
    await page.getByRole("group", { name: /^Add greeting, Set step, Success/ }).click();
    const editInspector = page.getByRole("complementary", { name: "Add greeting settings" });
    if (!(await editInspector.isVisible())) {
      await page.getByRole("group", { name: /^Add greeting, Set step, Success/ }).click();
    }
    await page.getByRole("tab", { name: "Settings" }).click();
    const editValue = page.getByRole("complementary", { name: "Add greeting settings" }).getByRole("textbox", {
      name: "Value",
      exact: true,
    });
    await editValue.click();
    await editValue.fill("Second: {{ $json.name }}!");
    await waitDraft(
      server,
      workflowId,
      (d) => d.draft.nodes.some((node: any) => node.params.fields?.[0]?.value === "Second: {{ $json.name }}!"),
      "the edited value to be saved",
    );

    await page.getByRole("button", { name: "Publish", exact: true }).click();
    const publishDialog2 = page.getByRole("dialog", { name: "Publish Mouse built workflow" });
    await publishDialog2.getByLabel("Version name").fill("Second version");
    await publishDialog2.getByRole("button", { name: "Publish workflow" }).click();
    await expect(publishDialog2).toBeHidden();
    await poll(
      "version 2",
      () => server.api.versions(workflowId),
      (versions: any[]) => versions.length === 2,
    );

    // Open version history and verify both versions and their diffs.
    await page.getByRole("button", { name: "Version history" }).click();
    const history = page.getByRole("dialog", { name: "Version history" });
    await expect(history).toBeVisible();
    const versionList = history.getByRole("list", { name: "Published versions" });
    await expect(versionList.locator(":scope > li")).toHaveCount(2);
    await expect(versionList).toContainText("First version");
    await expect(versionList).toContainText("Second version");
    await expect(versionList).toContainText("Changes from v1");
    // Restore version 1 into the draft. The draft matches v2, so ideally no
    // confirmation appears; accept it if the version sheet considers the draft
    // changed (reported app bug: new editor nodes lack default settings, so the
    // sheet can flag an unpublished change right after publishing).
    await versionList
      .getByRole("listitem")
      .filter({ hasText: "First version" })
      .getByRole("button", { name: "Restore to draft" })
      .click();
    {
      const confirmFirst = page.getByRole("alertdialog", { name: "Restore First version?" });
      const deadline = Date.now() + 5_000;
      let restored = false;
      while (Date.now() < deadline) {
        if (await confirmFirst.isVisible().catch(() => false)) {
          await confirmFirst.getByRole("button", { name: "Restore version" }).click();
          break;
        }
        const detail = await server.api.workflow(workflowId);
        if (detail.draft.nodes.some((node: any) => node.params.fields?.[0]?.value === "Hello, {{ $json.name }}!")) {
          restored = true;
          break;
        }
        await page.waitForTimeout(50);
      }
      if (!restored) {
        await waitDraft(
          server,
          workflowId,
          (d) => d.draft.nodes.some((node: any) => node.params.fields?.[0]?.value === "Hello, {{ $json.name }}!"),
          "version 1 to be restored",
        );
      }
    }
    await history.getByRole("button", { name: "Close" }).click();
    await expect(history).toBeHidden();

    // Make an unpublished edit, then restoring asks for confirmation.
    await page.getByRole("group", { name: /^Add greeting, Set step, Success/ }).click();
    const afterRestore = page.getByRole("complementary", { name: "Add greeting settings" });
    if (!(await afterRestore.isVisible())) {
      await page.getByRole("group", { name: /^Add greeting, Set step, Success/ }).click();
    }
    await page.getByRole("tab", { name: "Settings" }).click();
    const finalValue = page
      .getByRole("complementary", { name: "Add greeting settings" })
      .getByRole("textbox", { name: "Value", exact: true });
    await finalValue.click();
    await finalValue.fill("Local only: {{ $json.name }}!");
    await waitDraft(
      server,
      workflowId,
      (d) => d.draft.nodes.some((node: any) => node.params.fields?.[0]?.value === "Local only: {{ $json.name }}!"),
      "the local edit to be saved",
    );

    await page.getByRole("button", { name: "Version history" }).click();
    const historyAgain = page.getByRole("dialog", { name: "Version history" });
    await expect(historyAgain).toBeVisible();
    await historyAgain
      .getByRole("list", { name: "Published versions" })
      .getByRole("listitem")
      .filter({ hasText: "First version" })
      .getByRole("button", { name: "Restore to draft" })
      .click();
    const confirm = page.getByRole("alertdialog", { name: "Restore First version?" });
    await expect(confirm).toBeVisible();
    await expect(confirm).toContainText("replaces your current draft");
    await confirm.getByRole("button", { name: "Restore version" }).click();
    await waitDraft(
      server,
      workflowId,
      (d) => d.draft.nodes.some((node: any) => node.params.fields?.[0]?.value === "Hello, {{ $json.name }}!"),
      "confirmed restore to apply",
    );
    await expect(confirm).toBeHidden();
    // The published version stays at version 2 even though the draft is v1.
    const detail = await server.api.workflow(workflowId);
    const versions = await server.api.versions(workflowId);
    expect(detail.published_version_id).toBe(versions.find((v: any) => v.number === 2).id);
  });

  test("builds and runs a workflow using only the keyboard", async ({
    page,
    server,
    signIn,
  }) => {
    const created = await server.api.createWorkflow(
      linearWorkflow("Keyboard workflow", [manualStep("start", "Manual start")]),
    );
    await signIn(page);
    await page.goto(`${server.baseUrl}/workflows/${created.id}`);
    await expect(page.getByLabel("Workflow name")).toHaveValue("Keyboard workflow");
    await expect(page.getByRole("group", { name: /^Manual start,/ })).toBeVisible();

    const activeInfo = () =>
      page.evaluate(() => {
        const element = document.activeElement as HTMLElement | null;
        return {
          step: element?.getAttribute("aria-roledescription") === "step",
          label: element?.getAttribute("aria-label") ?? "",
          tag: element?.tagName.toLowerCase() ?? "",
          role: element?.getAttribute("role") ?? "",
          text: element?.textContent?.trim() ?? "",
          id: element?.id ?? "",
        };
      });

    // Tab until focus reaches the first step on the canvas.
    let focused = await activeInfo();
    for (let i = 0; i < 80 && !focused.step; i += 1) {
      await page.keyboard.press("Tab");
      focused = await activeInfo();
    }
    expect(focused.step, "Tab should reach a workflow step").toBe(true);
    expect(focused.label).toMatch(/^Manual start,/);

    // Ctrl+K adds a step after the focused step; type to search and press Enter.
    await page.keyboard.press("Control+k");
    const picker = page.getByRole("dialog", { name: "Search steps" });
    await expect(picker).toBeVisible();
    await expect(picker.getByRole("combobox")).toBeFocused();
    await page.keyboard.type("set");
    await page.keyboard.press("Enter");
    await expect(picker).toBeHidden();
    await expect.poll(async () => (await activeInfo()).step).toBe(true);

    // F2 renames the new step using the keyboard.
    await page.keyboard.press("F2");
    await expect(page.locator('input[aria-label="Step name"]')).toBeFocused();
    await page.keyboard.type("Keyboard step");
    await page.keyboard.press("Enter");
    await expect(page.getByRole("group", { name: /^Keyboard step,/ })).toBeVisible();

    // Arrow keys move the selected step on the grid.
    const beforeMove = await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.some((node: any) => node.name === "Keyboard step"),
      "keyboard step to be saved",
    );
    const movedFrom = beforeMove.draft.nodes.find((node: any) => node.name === "Keyboard step").position;
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("ArrowDown");
    await waitDraft(
      server,
      created.id,
      (d) => {
        const node = d.draft.nodes.find((candidate: any) => candidate.name === "Keyboard step");
        return node?.position.x === movedFrom.x + 20 && node?.position.y === movedFrom.y + 20;
      },
      "the step to move with arrow keys",
    );

    // D disables and re-enables the selected step.
    await page.keyboard.press("d");
    await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.find((node: any) => node.name === "Keyboard step")?.disabled === true,
      "the step to be disabled",
    );
    await expect(page.getByRole("group", { name: /^Keyboard step, .*Skipped/ })).toBeVisible();
    await page.keyboard.press("d");
    await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.find((node: any) => node.name === "Keyboard step")?.disabled !== true,
      "the step to be enabled",
    );

    // Enter opens the inspector for the focused step.
    await page.keyboard.press("Enter");
    await expect(page.getByRole("complementary", { name: "Keyboard step settings" })).toBeVisible();
    await page.keyboard.press("Escape");

    // Ctrl+K with nothing selected adds an unconnected step; connect it via Shift+F10.
    await page.keyboard.press("Control+k");
    await expect(picker).toBeVisible();
    await expect(picker.getByRole("combobox")).toBeFocused();
    await page.keyboard.type("set");
    await page.keyboard.press("Enter");
    await expect(picker).toBeHidden();
    await expect.poll(async () => (await activeInfo()).step).toBe(true);
    await page.keyboard.press("F2");
    await expect(page.locator('input[aria-label="Step name"]')).toBeFocused();
    await page.keyboard.type("Orphan step");
    await page.keyboard.press("Enter");
    await expect(page.getByRole("group", { name: /^Orphan step,/ })).toBeVisible();
    const orphanDraft = await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.some((node: any) => node.name === "Orphan step"),
      "orphan step to be saved",
    );
    const orphanId = orphanDraft.draft.nodes.find((node: any) => node.name === "Orphan step").id;

    await page.keyboard.press("Shift+F10");
    await expect(page.getByRole("menu")).toBeVisible();
    // Shift+F10 focuses the first item asynchronously; wait for it before moving
    // to "Connect to…", the second item.
    await expect(page.getByRole("menuitem", { name: "Open settings" })).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(page.getByRole("menuitem", { name: "Connect to…" })).toBeFocused();
    await page.keyboard.press("Enter");
    const connectPicker = page.getByRole("dialog", { name: /^Connect Orphan step to/ });
    await expect(connectPicker).toBeVisible();
    await expect(connectPicker.getByRole("option").first()).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(connectPicker).toBeHidden();
    await waitDraft(
      server,
      created.id,
      (d) => d.draft.edges.some((edge: any) => edge.from === orphanId),
      "the keyboard connection to be saved",
    );

    // Ctrl+D duplicates, Delete removes, and Ctrl+Z / Ctrl+Shift+Z undo and redo.
    await page.keyboard.press("Control+d");
    await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.length === 4,
      "the duplicate to be saved",
    );
    await page.keyboard.press("Delete");
    await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.length === 3,
      "the delete to be saved",
    );
    await page.keyboard.press("Control+z");
    await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.length === 4,
      "undo of the delete to be saved",
    );
    await page.keyboard.press("Control+Shift+z");
    await waitDraft(
      server,
      created.id,
      (d) => d.draft.nodes.length === 3,
      "redo of the delete to be saved",
    );

    // Ctrl+Enter opens the Test run dialog; finish the run with the keyboard.
    await page.keyboard.press("Control+Enter");
    const runDialog = page.getByRole("dialog", { name: "Test run" });
    await expect(runDialog).toBeVisible();
    let onTextarea = false;
    for (let i = 0; i < 12 && !onTextarea; i += 1) {
      const info = await activeInfo();
      onTextarea = info.tag === "textarea";
      if (!onTextarea) await page.keyboard.press("Tab");
    }
    expect(onTextarea).toBe(true);
    await page.keyboard.type('[{"json": {"name": "Grace"}}]');
    let onRunButton = false;
    for (let i = 0; i < 8 && !onRunButton; i += 1) {
      await page.keyboard.press("Tab");
      const info = await activeInfo();
      onRunButton = info.text.includes("Run workflow");
    }
    expect(onRunButton).toBe(true);
    await page.keyboard.press("Enter");
    await expect(runDialog).toBeHidden();
    await expect(page.getByRole("group", { name: /^Keyboard step, Set step, Success/ })).toBeVisible({
      timeout: 15_000,
    });
    const runs = await poll(
      "keyboard build run",
      () => server.api.listRuns({ workflow_id: created.id }),
      (pageData) => pageData.runs.some((run: any) => run.status === "success"),
    );
    expect(runs.runs.some((run: any) => run.status === "success")).toBe(true);

    // The saved workflow is valid and publishable.
    const detail = await server.api.workflow(created.id);
    const validation = await server.api.validateWorkflow(detail.draft);
    expect(validation.errors).toEqual([]);
  });

  test("a test run without input reaches every step and shows in the workflow list", async ({
    page,
    server,
    signIn,
  }) => {
    const created = await server.api.createWorkflow(
      linearWorkflow("Stops on purpose", [manualStep(), stopStep("stop", "Give up")]),
    );
    await signIn(page);
    await page.goto(server.baseUrl);
    const row = page.getByRole("row", { name: /Stops on purpose/ });
    await expect(row).toContainText("No runs yet");

    await row.getByRole("link", { name: "Stops on purpose" }).click();
    await expect(page).toHaveURL(new RegExp(`/workflows/${created.id}$`));
    await page.getByRole("button", { name: "Test run" }).click();
    const runDialog = page.getByRole("dialog", { name: "Test run" });
    await runDialog.getByRole("button", { name: "Run workflow" }).click();
    await expect(runDialog).toBeHidden();
    await expect(page.getByRole("group", { name: /^Give up, Stop with error step, Failed/ })).toBeVisible({
      timeout: 15_000,
    });

    // Return inside the app, so a cached list would still say "No runs yet".
    await page.getByRole("link", { name: "Back to workflows" }).click();
    await expect(row).toContainText("Failed");
    await expect(row).not.toContainText("No runs yet");
  });

  test("version history does not flag unpublished changes right after publishing", async ({
    page,
    server,
    signIn,
  }) => {
    await signIn(page);
    await page.goto(server.baseUrl);
    await page.getByRole("button", { name: "New workflow", exact: true }).first().click();
    const createDialog = page.getByRole("dialog", { name: "New workflow" });
    await createDialog.getByLabel("Workflow name").fill("Freshly published");
    await createDialog.getByRole("button", { name: "Create workflow" }).click();
    // The dialog has a "Workflow name" field too, so only the URL shows the editor is open.
    await expect(page).toHaveURL(/\/workflows\/[0-9a-f-]+$/i);
    const workflowId = page.url().split("/").pop()!;
    await expect(createDialog).toBeHidden();
    await expect(page.getByLabel("Workflow name")).toHaveValue("Freshly published");
    await page.getByRole("group", { name: /^Manual start,/ }).click();
    await page.getByRole("button", { name: "Add step", exact: true }).click();
    const picker = page.getByRole("dialog", { name: "Search steps" });
    await picker.getByRole("combobox").fill("set");
    await picker.getByRole("option").first().click();
    await expect(picker).toBeHidden();
    await waitDraft(server, workflowId, (d) => d.draft.nodes.length === 2 && d.draft.edges.length === 1, "the added step");
    await page.getByRole("button", { name: "Publish", exact: true }).click();
    const publishDialog = page.getByRole("dialog", { name: "Publish Freshly published" });
    await publishDialog.getByLabel("Version name").fill("Version 1");
    await publishDialog.getByRole("button", { name: "Publish workflow" }).click();
    await expect(publishDialog).toBeHidden();
    await page.getByRole("button", { name: "Version history" }).click();
    const history = page.getByRole("dialog", { name: "Version history" });
    await expect(history.getByRole("list", { name: "Published versions" })).toContainText("Version 1");
    await expect(history.getByText("This draft has unpublished changes")).toBeHidden();
  });
});

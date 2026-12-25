import "@/components/app/test-env";

import { cleanup, render, screen, waitFor, within } from "@testing-library/preact";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { http, HttpResponse } from "msw/http";
import { setupServer } from "msw/node";
import { toast } from "sonner";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { Providers } from "@/components/app/Providers";
import type { Version, Workflow, WorkflowDetail } from "@/lib/api/types";
import { handlers } from "@/mocks/handlers";
import { data, resetMocks } from "@/mocks/state";

import {
  formatDiffHeadline,
  hasUnpublishedChanges,
  PublishDialog,
  summarizeWorkflowDiff,
  VersionHistorySheet,
} from "./index";

vi.setConfig({ testTimeout: 30_000 });

const server = setupServer(...handlers);
beforeAll(() => server.listen({ onUnhandledFrame: "error" }));
afterAll(() => server.close());
beforeEach(() => {
  resetMocks();
});
afterEach(() => {
  cleanup();
  toast.dismiss();
  server.resetHandlers();
});

const baseSettings: Workflow["settings"] = {
  timezone: "UTC",
  timeout_ms: 300_000,
  error_workflow: null,
  save_runs: "all",
};

const workflowV1: Workflow = {
  format: 1,
  name: "Support chatbot",
  settings: baseSettings,
  nodes: [
    { id: "chat", type: "trigger.chat", type_version: 1, name: "Chat message", position: { x: 0, y: 0 }, params: { path: "support" } },
    { id: "reply", type: "action.http", type_version: 1, name: "Send reply", position: { x: 260, y: 0 }, params: { method: "POST", url: "https://example.com/a" } },
  ],
  edges: [{ from: "chat", to: "reply" }],
};

const workflowV2: Workflow = {
  format: 1,
  name: "Support chatbot",
  settings: baseSettings,
  nodes: [
    // Only position changed — should not be reported as a step change.
    { id: "chat", type: "trigger.chat", type_version: 1, name: "Chat message", position: { x: 40, y: 20 }, params: { path: "support" } },
    { id: "urgent", type: "logic.if", type_version: 1, name: "Is it urgent?", position: { x: 260, y: 0 }, params: { condition: "{{ $json.urgent }}" } },
    { id: "ticket", type: "action.http", type_version: 1, name: "Create ticket", position: { x: 520, y: 0 }, params: { method: "POST", url: "https://tickets.example.com" } },
  ],
  edges: [
    { from: "chat", to: "urgent" },
    { from: "urgent", output: "true", to: "ticket" },
  ],
};

const workflowV3: Workflow = {
  format: 1,
  name: "Support chatbot",
  settings: baseSettings,
  nodes: [
    { id: "chat", type: "trigger.chat", type_version: 1, name: "Chat message", position: { x: 40, y: 20 }, params: { path: "support" } },
    { id: "urgent", type: "logic.if", type_version: 1, name: "Urgent check", position: { x: 260, y: 0 }, params: { condition: "{{ $json.priority === 'urgent' }}" } },
    { id: "notify", type: "action.http", type_version: 1, name: "Notify team", position: { x: 520, y: 0 }, params: { method: "POST", url: "https://alerts.example.com/notify" } },
  ],
  edges: [
    { from: "chat", to: "urgent" },
    { from: "urgent", output: "true", to: "notify" },
  ],
};

function makeDetail(draft: Workflow, publishedVersionId: string | null = "wf_1_v1"): WorkflowDetail {
  return {
    id: "wf_1",
    draft,
    revision: 2,
    published_version_id: publishedVersionId,
    archived: false,
    created_at: "2026-12-20T10:00:00.000Z",
    updated_at: "2026-12-24T12:00:00.000Z",
    problems: { errors: [], warnings: [] },
  };
}

/** Two published versions plus unpublished draft edits on the mock workflow. */
function seedChatHistory() {
  const chat = data.workflows.find((w) => w.id === "wf_chat")!;
  const at = (hours: number) => new Date(Date.UTC(2026, 11, 24, 9 + hours)).toISOString();
  data.versions = [
    {
      id: "wf_chat_v1",
      workflow_id: "wf_chat",
      number: 1,
      name: "First release",
      description: "Initial chat workflow.",
      created_at: at(0),
      definition: structuredClone(workflowV1),
    },
    {
      id: "wf_chat_v2",
      workflow_id: "wf_chat",
      number: 2,
      name: "Add urgent route",
      description: "Added urgent condition.",
      created_at: at(2),
      definition: structuredClone(workflowV2),
    },
  ];
  chat.published_version_id = "wf_chat_v2";
  chat.draft = structuredClone(workflowV3);
  chat.revision = 4;
  chat.updated_at = at(3);
}

describe("summarizeWorkflowDiff", () => {
  it("detects added, removed, and changed steps while ignoring position-only moves", () => {
    const diff = summarizeWorkflowDiff(workflowV1, workflowV2);

    expect(diff.isEmpty).toBe(false);
    expect(diff.added.map((s) => s.name)).toEqual(["Is it urgent?", "Create ticket"]);
    expect(diff.removed.map((s) => s.name)).toEqual(["Send reply"]);
    expect(diff.changed).toEqual([]);
    expect(diff.connectionsAdded).toBe(2);
    expect(diff.connectionsRemoved).toBe(1);
    expect(formatDiffHeadline(diff)).toBe("2 added, 1 removed");
  });

  it("reports renamed steps, updated parameters, and disabled toggles", () => {
    const modified: Workflow = {
      ...workflowV1,
      nodes: [
        workflowV1.nodes[0]!,
        {
          ...workflowV1.nodes[1]!,
          name: "Post reply",
          disabled: true,
          params: { method: "POST", url: "https://example.com/b" },
        },
      ],
    };

    const diff = summarizeWorkflowDiff(workflowV1, modified);
    expect(diff.changed).toHaveLength(1);
    expect(diff.changed[0]?.changes).toEqual([
      'renamed from "Send reply"',
      "disabled",
      "updated url",
    ]);
  });

  it("treats identical workflows with moved nodes as empty diff", () => {
    const moved: Workflow = {
      ...workflowV1,
      nodes: workflowV1.nodes.map((n) => ({ ...n, position: { x: n.position.x + 100, y: n.position.y + 40 } })),
    };

    const diff = summarizeWorkflowDiff(workflowV1, moved);
    expect(diff.isEmpty).toBe(true);
    expect(formatDiffHeadline(diff)).toBe("No step changes");
  });
});

describe("hasUnpublishedChanges", () => {
  it("returns true when an unpublished workflow has steps", () => {
    expect(hasUnpublishedChanges(makeDetail(workflowV1, null), [])).toBe(true);
  });

  it("compares definitions when version definitions are present", () => {
    const version: Version = {
      id: "wf_1_v1",
      workflow_id: "wf_1",
      number: 1,
      name: "v1",
      description: "",
      created_at: "2026-12-24T12:00:00.000Z",
      definition: workflowV1,
    };

    expect(hasUnpublishedChanges(makeDetail(workflowV1, "wf_1_v1"), [version])).toBe(false);
    expect(hasUnpublishedChanges(makeDetail(workflowV2, "wf_1_v1"), [version])).toBe(true);
  });
});

describe("PublishDialog", () => {
  it("displays validation errors and blocks publishing", async () => {
    const wf = makeDetail(workflowV1);
    wf.problems = {
      errors: [{ path: "nodes[1].params.url", node_id: "reply", message: "Enter a URL." }],
      warnings: [{ path: "nodes[0]", node_id: "chat", message: "No rate limit set." }],
    };

    render(
      <Providers>
        <PublishDialog
          workflowId={wf.id}
          workflowName={wf.draft.name}
          open
          onOpenChange={() => {}}
          workflow={wf}
        />
      </Providers>,
    );

    expect(await screen.findByText(/1 problem blocks publishing/i)).toBeInTheDocument();
    expect(screen.getByText(/Send reply:/)).toBeInTheDocument();
    expect(screen.getByText("Enter a URL.")).toBeInTheDocument();
    expect(screen.getByText(/1 warning/i)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Publish workflow" })).toBeDisabled();
  });

  it("validates version name and publishes successfully", async () => {
    const user = userEvent.setup();
    const onPublished = vi.fn();
    const onOpenChange = vi.fn();
    const wf = data.workflows[0]!;

    render(
      <Providers>
        <PublishDialog
          workflowId={wf.id}
          workflowName={wf.draft.name}
          open
          onOpenChange={onOpenChange}
          onPublished={onPublished}
        />
      </Providers>,
    );

    const nameInput = await screen.findByLabelText("Version name");
    await user.click(screen.getByRole("button", { name: "Publish workflow" }));
    expect(await screen.findByText("Enter a version name.")).toBeInTheDocument();

    await user.type(nameInput, "Urgent routing");
    await user.type(screen.getByLabelText("Description"), "Route urgent chats to tickets.");
    await user.click(screen.getByRole("button", { name: "Publish workflow" }));

    await waitFor(() => expect(onPublished).toHaveBeenCalledTimes(1));
    expect(onPublished).toHaveBeenCalledWith(
      expect.objectContaining({
        name: "Urgent routing",
        description: "Route urgent chats to tickets.",
      }),
    );
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("shows server-side validation issues returned on publish", async () => {
    const user = userEvent.setup();
    const wf = data.workflows[0]!;
    server.use(
      http.post(`/api/workflows/${wf.id}/publish`, () =>
        HttpResponse.json(
          {
            error: {
              code: "validation_failed",
              message: "The workflow has 1 problem.",
              run_id: null,
              issues: [{ path: "nodes[2].params.url", node_id: "ticket", message: "Enter a valid URL." }],
            },
          },
          { status: 422 },
        ),
      ),
    );

    render(
      <Providers>
        <PublishDialog
          workflowId={wf.id}
          workflowName={wf.draft.name}
          open
          onOpenChange={() => {}}
        />
      </Providers>,
    );

    await user.type(await screen.findByLabelText("Version name"), "Broken release");
    await user.click(screen.getByRole("button", { name: "Publish workflow" }));

    expect(await screen.findByText("Enter a valid URL.")).toBeInTheDocument();
  });
});

describe("VersionHistorySheet", () => {
  it("shows an empty state when a workflow has no published versions", async () => {
    render(
      <Providers>
        <VersionHistorySheet
          workflowId="wf_report"
          workflowName="Daily sales report"
          open
          onOpenChange={() => {}}
        />
      </Providers>,
    );

    expect(await screen.findByText("No versions yet")).toBeInTheDocument();
  });

  it("shows readable step changes for the previous version and current draft, and warns before restoring over unpublished changes", async () => {
    const user = userEvent.setup();
    const onRestored = vi.fn();
    seedChatHistory();

    render(
      <Providers>
        <VersionHistorySheet
          workflowId="wf_chat"
          workflowName="Support chatbot"
          open
          onOpenChange={() => {}}
          onRestored={onRestored}
        />
      </Providers>,
    );

    expect(await screen.findByText("Add urgent route")).toBeInTheDocument();
    expect(screen.getByText("First release")).toBeInTheDocument();
    expect(screen.getByText(/This draft has unpublished changes/i)).toBeInTheDocument();
    expect(screen.getByText("Compare each version with")).toBeInTheDocument();

    const list = screen.getByRole("list", { name: "Published versions" });
    const cards = Array.from(list.children) as HTMLElement[];
    expect(cards).toHaveLength(2);

    // Default mode compares each version with the one before it.
    expect(within(cards[0]!).getByText("Changes from v1: 2 added, 1 removed")).toBeInTheDocument();
    expect(within(cards[0]!).getByText("Added Is it urgent?")).toBeInTheDocument();
    expect(within(cards[0]!).getByText("Added Create ticket")).toBeInTheDocument();
    expect(within(cards[0]!).getByText("Removed Send reply")).toBeInTheDocument();
    expect(within(cards[1]!).getByText("Initial release: 2 steps")).toBeInTheDocument();

    // Current draft mode compares every version with the edited draft.
    await user.click(screen.getByRole("button", { name: "Current draft" }));
    expect(
      await within(cards[0]!).findByText("Current draft vs v2: 1 added, 1 removed, 1 changed"),
    ).toBeInTheDocument();
    expect(within(cards[0]!).getByText("Added Notify team")).toBeInTheDocument();
    expect(within(cards[0]!).getByText("Removed Create ticket")).toBeInTheDocument();
    expect(within(cards[0]!).getByText("Changed Urgent check:")).toBeInTheDocument();
    expect(
      within(cards[0]!).getByText('renamed from "Is it urgent?", updated condition'),
    ).toBeInTheDocument();
    expect(within(cards[1]!).getByText("Current draft vs v1: 2 added, 1 removed")).toBeInTheDocument();

    // Switching back restores the previous-version comparison.
    await user.click(screen.getByRole("button", { name: "Previous" }));
    expect(
      await within(cards[0]!).findByText("Changes from v1: 2 added, 1 removed"),
    ).toBeInTheDocument();

    // Restoring over unpublished changes requires confirmation.
    await user.click(within(cards[1]!).getByRole("button", { name: "Restore to draft" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Restore First release?" });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    expect(within(dialog).getByText(/unpublished changes/i)).toBeInTheDocument();
    expect(onRestored).not.toHaveBeenCalled();

    await user.click(within(dialog).getByRole("button", { name: "Restore version" }));
    await waitFor(() => expect(onRestored).toHaveBeenCalledTimes(1));
  });

  it("restores immediately without a warning when there are no unpublished changes", async () => {
    const user = userEvent.setup();
    const onRestored = vi.fn();

    render(
      <Providers>
        <VersionHistorySheet
          workflowId="wf_chat"
          workflowName="Support chatbot"
          open
          onOpenChange={() => {}}
          onRestored={onRestored}
        />
      </Providers>,
    );

    expect(await screen.findByText("First release")).toBeInTheDocument();
    expect(screen.queryByText(/This draft has unpublished changes/i)).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Restore to draft" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    await waitFor(() => expect(onRestored).toHaveBeenCalledTimes(1));
  });

  it("has no axe violations with versions and the compare toggle", async () => {
    seedChatHistory();

    render(
      <Providers>
        <VersionHistorySheet
          workflowId="wf_chat"
          workflowName="Support chatbot"
          open
          onOpenChange={() => {}}
        />
      </Providers>,
    );

    await screen.findByText("Add urgent route");
    expect(screen.getByText("Compare each version with")).toBeInTheDocument();
    const sheet = await screen.findByRole("dialog", { name: "Version history" });
    const result = await axe.run(
      { include: [sheet] },
      { rules: { "color-contrast": { enabled: false } } },
    );
    expect(result.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.html).join(" ")}`)).toEqual([]);
  });
});

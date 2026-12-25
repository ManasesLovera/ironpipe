import type { Workflow, WorkflowSettings } from "@/lib/api/types";
import { browserTimezone } from "@/lib/format";
import { EXAMPLE_TEMPLATES } from "../../../../examples/templates";

export interface WorkflowExample {
  id: string;
  name: string;
  description: string;
  trigger: string;
  stepCount: number;
  requiredCredentials: string[];
  workflow: (timezone?: string) => Workflow;
}

function defaultSettings(timezone?: string): WorkflowSettings {
  return {
    timezone: timezone || browserTimezone(),
    timeout_ms: 300_000,
    error_workflow: null,
    save_runs: "all",
  };
}

export function createBlankWorkflow(name: string, timezone?: string): Workflow {
  return {
    format: 1,
    name: name.trim(),
    settings: defaultSettings(timezone),
    nodes: [
      {
        id: "start",
        type: "trigger.manual",
        type_version: 1,
        name: "Manual start",
        position: { x: 0, y: 0 },
        params: {},
      },
    ],
    edges: [],
  };
}

export const BUNDLED_EXAMPLES: WorkflowExample[] = [
  {
    id: "webhook-to-ticket",
    name: "Webhook to ticket",
    description: "Receive an incoming webhook, check whether it is urgent, and send a POST request to create a ticket.",
    trigger: "Webhook",
    stepCount: 3,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Webhook to ticket",
      settings: defaultSettings(timezone),
      nodes: [
        {
          id: "incoming",
          type: "trigger.webhook",
          type_version: 1,
          name: "Webhook",
          position: { x: 0, y: 0 },
          params: { method: "POST", path: "tickets" },
        },
        {
          id: "check_urgent",
          type: "logic.if",
          type_version: 1,
          name: "Is it urgent?",
          position: { x: 260, y: 0 },
          params: {
            conditions: {
              match: "all",
              conditions: [{ left: "{{ $json.priority }}", operator: "equals", right: "urgent" }],
            },
          },
        },
        {
          id: "create_ticket",
          type: "action.http",
          type_version: 1,
          name: "Create ticket",
          position: { x: 520, y: 0 },
          params: {
            method: "POST",
            url: "https://tickets.example.com/api",
            headers: [{ name: "Accept", value: "application/json" }],
          },
        },
      ],
      edges: [
        { from: "incoming", to: "check_urgent" },
        { from: "check_urgent", output: "true", to: "create_ticket" },
      ],
    }),
  },
  {
    id: "daily-ai-summary",
    name: "Daily AI summary",
    description: "Run on a morning schedule and ask an AI model to summarize incoming notes.",
    trigger: "Schedule",
    stepCount: 2,
    requiredCredentials: ["ai"],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Daily AI summary",
      settings: defaultSettings(timezone),
      nodes: [
        {
          id: "schedule",
          type: "trigger.schedule",
          type_version: 1,
          name: "Every morning",
          position: { x: 0, y: 0 },
          params: { cron: "0 8 * * *" },
        },
        {
          id: "summarize",
          type: "ai.generate",
          type_version: 1,
          name: "Summarize notes",
          position: { x: 260, y: 0 },
          params: {
            prompt: "Write a short summary of today's updates: {{ $json }}",
          },
        },
      ],
      edges: [{ from: "schedule", to: "summarize" }],
    }),
  },
  {
    id: "manual-http-check",
    name: "Service status check",
    description: "Manually call a status endpoint and inspect the response data.",
    trigger: "Manual",
    stepCount: 2,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Service status check",
      settings: defaultSettings(timezone),
      nodes: [
        {
          id: "manual",
          type: "trigger.manual",
          type_version: 1,
          name: "Manual start",
          position: { x: 0, y: 0 },
          params: {},
        },
        {
          id: "check",
          type: "action.http",
          type_version: 1,
          name: "Check status",
          position: { x: 260, y: 0 },
          params: {
            method: "GET",
            url: "https://status.example.com/healthz",
          },
        },
      ],
      edges: [{ from: "manual", to: "check" }],
    }),
  },
  ...EXAMPLE_TEMPLATES,
];

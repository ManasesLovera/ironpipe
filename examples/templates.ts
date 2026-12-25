import type { Workflow } from "../web/src/lib/api/types";

export interface WorkflowTemplate {
  id: string;
  name: string;
  description: string;
  trigger: string;
  stepCount: number;
  requiredCredentials: string[];
  workflow: (timezone?: string) => Workflow;
}

// Keep in sync with examples/*.json. Each entry is the same workflow,
// with settings.timezone taken from the browser when the user has none.
export const EXAMPLE_TEMPLATES: WorkflowTemplate[] = [
  {
    id: "hello",
    name: "Hello",
    description: "Manual trigger and a Set step that adds a greeting from the input.",
    trigger: "Manual",
    stepCount: 2,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Hello",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 30000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "start",
          "type": "trigger.manual",
          "type_version": 1,
          "name": "Manual trigger",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {}
        },
        {
          "id": "greet",
          "type": "logic.set",
          "type_version": 1,
          "name": "Add greeting",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "mode": "add_replace",
            "fields": [
              {
                "path": "greeting",
                "type": "string",
                "value": "Hello, {{ $json.name }}!"
              }
            ]
          }
        }
      ],
      edges: [
        {
          "from": "start",
          "output": "main",
          "to": "greet",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "branching",
    name: "Branching",
    description: "Manual trigger, If step, and two Set steps for urgent and normal items.",
    trigger: "Manual",
    stepCount: 4,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Branching",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 30000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "start",
          "type": "trigger.manual",
          "type_version": 1,
          "name": "Manual trigger",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {}
        },
        {
          "id": "urgent",
          "type": "logic.if",
          "type_version": 1,
          "name": "Is it urgent?",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "mode": "expression",
            "expression": "{{ $json.urgent == true }}"
          }
        },
        {
          "id": "high",
          "type": "logic.set",
          "type_version": 1,
          "name": "Mark urgent",
          "position": {
            "x": 520,
            "y": -80
          },
          "params": {
            "mode": "add_replace",
            "fields": [
              {
                "path": "priority",
                "type": "string",
                "value": "high"
              }
            ]
          }
        },
        {
          "id": "normal",
          "type": "logic.set",
          "type_version": 1,
          "name": "Mark normal",
          "position": {
            "x": 520,
            "y": 80
          },
          "params": {
            "mode": "add_replace",
            "fields": [
              {
                "path": "priority",
                "type": "string",
                "value": "normal"
              }
            ]
          }
        }
      ],
      edges: [
        {
          "from": "start",
          "output": "main",
          "to": "urgent",
          "input": "main"
        },
        {
          "from": "urgent",
          "output": "true",
          "to": "high",
          "input": "main"
        },
        {
          "from": "urgent",
          "output": "false",
          "to": "normal",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "http",
    name: "HTTP Request",
    description: "Manual trigger and HTTP Request against a public test endpoint.",
    trigger: "Manual",
    stepCount: 2,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "HTTP Request",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 30000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "start",
          "type": "trigger.manual",
          "type_version": 1,
          "name": "Manual trigger",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {}
        },
        {
          "id": "fetch",
          "type": "action.http",
          "type_version": 1,
          "name": "Call an API",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "method": "GET",
            "url": "https://httpbin.org/get",
            "auth_type": "none",
            "response_type": "auto"
          }
        }
      ],
      edges: [
        {
          "from": "start",
          "output": "main",
          "to": "fetch",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "support-chatbot",
    name: "Support chatbot",
    description: "Public support chat answered by an AI model that remembers the conversation.",
    trigger: "Chat",
    stepCount: 2,
    requiredCredentials: ["ai"],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Support chatbot",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 120000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "chat",
          "type": "trigger.chat",
          "type_version": 1,
          "name": "Support chat",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {
            "path": "support",
            "welcome_message": "Hi! Ask me anything about your order.",
            "access": "public",
            "allowed_origins": ""
          }
        },
        {
          "id": "reply",
          "type": "ai.generate",
          "type_version": 1,
          "name": "Write reply",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "credential": "00000000-0000-4000-8000-000000000001",
            "model": "gpt-4o-mini",
            "system_prompt": "You are a friendly, concise support assistant. If you do not know an answer, say you will pass the question to a person.",
            "message": "{{ $json.message }}",
            "temperature": 0.4,
            "memory": true,
            "memory_session": "{{ $json.session }}",
            "memory_limit": 20
          }
        }
      ],
      edges: [
        {
          "from": "chat",
          "output": "main",
          "to": "reply",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "contact-form-approval",
    name: "Contact form with approval",
    description: "Contact form that waits for an approval, then posts the reply or marks the contact as rejected.",
    trigger: "Form",
    stepCount: 4,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Contact form with approval",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 300000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "form",
          "type": "trigger.form",
          "type_version": 1,
          "name": "Contact form",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {
            "path": "contact",
            "title": "Contact us",
            "description": "Tell us how we can help and we will reply by email.",
            "fields": [
              {
                "key": "name",
                "label": "Your name",
                "type": "text",
                "required": true,
                "placeholder": "Ada Lovelace",
                "options": []
              },
              {
                "key": "email",
                "label": "Email address",
                "type": "email",
                "required": true,
                "placeholder": "ada@example.com",
                "options": []
              },
              {
                "key": "message",
                "label": "Message",
                "type": "long_text",
                "required": true,
                "placeholder": "How can we help?",
                "options": []
              }
            ],
            "ending": "message",
            "ending_message": "Thanks! Your message is waiting for review.",
            "submit_label": "Send message"
          }
        },
        {
          "id": "approve",
          "type": "logic.approval",
          "type_version": 1,
          "name": "Approve reply",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "message": "Approve the reply to {{ $json.name }}?",
            "details": "From {{ $json.email }}:\n\n{{ $json.message }}",
            "allow_comment": true,
            "approve_label": "Approve",
            "reject_label": "Reject",
            "timeout_ms": 0,
            "notify": "detail"
          }
        },
        {
          "id": "send",
          "type": "action.http",
          "type_version": 1,
          "name": "Send approved reply",
          "position": {
            "x": 520,
            "y": -80
          },
          "params": {
            "method": "POST",
            "url": "https://api.example.com/contact-replies",
            "auth_type": "none",
            "body_type": "json",
            "body_json": {
              "to": "{{ $json.email }}",
              "name": "{{ $json.name }}",
              "message": "{{ $json.message }}",
              "decision": "{{ $json.approval.decision }}"
            },
            "response_type": "json"
          }
        },
        {
          "id": "mark_rejected",
          "type": "logic.set",
          "type_version": 1,
          "name": "Mark rejected",
          "position": {
            "x": 520,
            "y": 80
          },
          "params": {
            "mode": "add_replace",
            "fields": [
              {
                "path": "status",
                "type": "string",
                "value": "rejected"
              }
            ]
          }
        }
      ],
      edges: [
        {
          "from": "form",
          "output": "main",
          "to": "approve",
          "input": "main"
        },
        {
          "from": "approve",
          "output": "approved",
          "to": "send",
          "input": "main"
        },
        {
          "from": "approve",
          "output": "rejected",
          "to": "mark_rejected",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "daily-report",
    name: "Daily report",
    description: "Morning schedule that fetches metrics, formats a report in JavaScript, and posts it.",
    trigger: "Schedule",
    stepCount: 4,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Daily report",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "America/Santo_Domingo",
        timeout_ms: 120000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "schedule",
          "type": "trigger.schedule",
          "type_version": 1,
          "name": "Every morning at 8",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {
            "mode": "cron",
            "cron": "0 8 * * *",
            "missed_run_policy": "skip",
            "skip_if_running": true
          }
        },
        {
          "id": "fetch",
          "type": "action.http",
          "type_version": 1,
          "name": "Fetch metrics",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "method": "GET",
            "url": "https://api.example.com/daily-metrics",
            "auth_type": "none",
            "response_type": "json",
            "include_status": true
          }
        },
        {
          "id": "format",
          "type": "action.script",
          "type_version": 1,
          "name": "Format report",
          "position": {
            "x": 520,
            "y": 0
          },
          "params": {
            "mode": "all",
            "code": "// Build a short text report from the metrics response.\nconst metrics = $items[0]?.body ?? {};\nconst rows = Object.entries(metrics).map(\n  ([name, value]) => `- ${name}: ${value}`\n);\nreturn {\n  summary: rows.length > 0 ? rows.join('\\n') : 'No metrics were returned today.',\n  generated_at: $now,\n};\n"
          }
        },
        {
          "id": "send",
          "type": "action.http",
          "type_version": 1,
          "name": "Send report",
          "position": {
            "x": 780,
            "y": 0
          },
          "params": {
            "method": "POST",
            "url": "https://hooks.example.com/daily-report",
            "auth_type": "none",
            "body_type": "json",
            "body_json": {
              "text": "Daily report ({{ $now }}):\n\n{{ $json.summary }}"
            },
            "response_type": "auto"
          }
        }
      ],
      edges: [
        {
          "from": "schedule",
          "output": "main",
          "to": "fetch",
          "input": "main"
        },
        {
          "from": "fetch",
          "output": "main",
          "to": "format",
          "input": "main"
        },
        {
          "from": "format",
          "output": "main",
          "to": "send",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "webhook-transform",
    name: "Webhook transformation",
    description: "Webhook that normalizes an order payload and answers with a Respond step.",
    trigger: "Webhook",
    stepCount: 3,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Webhook transformation",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 30000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "hook",
          "type": "trigger.webhook",
          "type_version": 1,
          "name": "Order webhook",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {
            "path": "transform",
            "method": "POST",
            "authentication": "none",
            "response_mode": "respond_step"
          }
        },
        {
          "id": "normalize",
          "type": "action.script",
          "type_version": 1,
          "name": "Normalize order",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "mode": "all",
            "code": "// The webhook item stores the parsed request body in body.\nconst body = $json.body ?? {};\nconst total = Number(body.total ?? 0);\nreturn {\n  id: body.id ?? null,\n  customer: body.customer ?? 'unknown',\n  total,\n  needs_review: total > 500,\n};\n"
          }
        },
        {
          "id": "respond",
          "type": "action.respond",
          "type_version": 1,
          "name": "Reply with result",
          "position": {
            "x": 520,
            "y": 0
          },
          "params": {
            "status": 200,
            "headers": [],
            "body_type": "json",
            "body_json": "{{ $json }}"
          }
        }
      ],
      edges: [
        {
          "from": "hook",
          "output": "main",
          "to": "normalize",
          "input": "main"
        },
        {
          "from": "normalize",
          "output": "main",
          "to": "respond",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "telegram-bot",
    name: "Telegram bot",
    description: "Telegram bot answered by an AI model with memory, replying in the same chat.",
    trigger: "Telegram",
    stepCount: 3,
    requiredCredentials: ["ai", "telegram"],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Telegram bot",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 120000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "chat",
          "type": "trigger.telegram",
          "type_version": 1,
          "name": "Telegram message",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {
            "credential": "00000000-0000-4000-8000-000000000010",
            "allowed_chats": "",
            "commands": ""
          }
        },
        {
          "id": "answer",
          "type": "ai.generate",
          "type_version": 1,
          "name": "Write answer",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "credential": "00000000-0000-4000-8000-000000000002",
            "model": "llama3.2",
            "system_prompt": "You are a concise, helpful assistant in a Telegram chat.",
            "message": "{{ $json.text }}",
            "temperature": 0.4,
            "memory": true,
            "memory_session": "{{ $json.session }}",
            "memory_limit": 20
          }
        },
        {
          "id": "send",
          "type": "action.telegram",
          "type_version": 1,
          "name": "Send reply",
          "position": {
            "x": 520,
            "y": 0
          },
          "params": {
            "credential": "00000000-0000-4000-8000-000000000010",
            "chat_id": "{{ $steps.chat.chat_id }}",
            "text": "{{ $json.text }}",
            "reply_to_message_id": "{{ $steps.chat.message_id }}"
          }
        }
      ],
      edges: [
        {
          "from": "chat",
          "output": "main",
          "to": "answer",
          "input": "main"
        },
        {
          "from": "answer",
          "output": "main",
          "to": "send",
          "input": "main"
        }
      ],
    }),
  },
  {
    id: "error-alert",
    name: "Error alert",
    description: "Error trigger that posts workflow failure details to an alert webhook.",
    trigger: "Error",
    stepCount: 2,
    requiredCredentials: [],
    workflow: (timezone): Workflow => ({
      format: 1,
      name: "Error alert",
      settings: {
        timezone: timezone && timezone.trim() !== "" ? timezone : "UTC",
        timeout_ms: 30000,
        error_workflow: null,
        save_runs: "all",
      },
      nodes: [
        {
          "id": "failed",
          "type": "trigger.error",
          "type_version": 1,
          "name": "On error",
          "position": {
            "x": 0,
            "y": 0
          },
          "params": {}
        },
        {
          "id": "alert",
          "type": "action.http",
          "type_version": 1,
          "name": "Post alert",
          "position": {
            "x": 260,
            "y": 0
          },
          "params": {
            "method": "POST",
            "url": "https://hooks.example.com/alerts",
            "auth_type": "none",
            "body_type": "json",
            "body_json": {
              "text": "Workflow {{ $json.workflow.name }} failed: {{ $json.message }}",
              "workflow": "{{ $json.workflow.name }}",
              "failed_step": "{{ $json.failed_step }}",
              "error_code": "{{ $json.error_code }}",
              "run_url": "{{ $json.run_url }}",
              "skipped_failures": "{{ $json.skipped_failures }}"
            },
            "response_type": "auto"
          }
        }
      ],
      edges: [
        {
          "from": "failed",
          "output": "main",
          "to": "alert",
          "input": "main"
        }
      ],
    }),
  },
];

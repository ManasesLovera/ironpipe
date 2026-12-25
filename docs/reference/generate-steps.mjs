#!/usr/bin/env node
// Generates the step reference pages from the step descriptors reported by
// `ironpipe nodes --json`. Run without arguments to write the files, or with
// --check to verify that the committed files are up to date.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, "../..");
const STEPS_DIR = join(HERE, "steps");
const INDEX_PATH = join(HERE, "steps.md");
const WIDTH = 78;

const ORDER = ["trigger", "logic", "action", "ai"];

const GROUP_TITLES = {
  trigger: "Triggers",
  logic: "Logic",
  action: "Actions",
  ai: "AI",
};

const GUIDE_PAGES = {
  "trigger.manual": "triggers/manual.md",
  "trigger.webhook": "triggers/webhook.md",
  "trigger.schedule": "triggers/schedule.md",
  "trigger.form": "triggers/form.md",
  "trigger.chat": "triggers/chat.md",
  "trigger.telegram": "triggers/telegram.md",
  "trigger.workflow_call": "triggers/workflow-call.md",
  "trigger.error": "triggers/error.md",
  "logic.set": "steps/set.md",
  "logic.if": "steps/if.md",
  "logic.switch": "steps/switch.md",
  "logic.filter": "steps/filter.md",
  "logic.merge": "steps/merge.md",
  "logic.wait": "steps/wait.md",
  "logic.approval": "steps/approval.md",
  "logic.stop": "steps/stop-with-error.md",
  "action.script": "steps/javascript.md",
  "action.http": "steps/http-request.md",
  "action.respond": "steps/respond.md",
  "action.run_workflow": "steps/run-workflow.md",
  "action.telegram": "steps/telegram.md",
  "ai.generate": "steps/ai.md",
};

function binaryPath() {
  if (process.env.IRONPIPE_BIN) return process.env.IRONPIPE_BIN;
  for (const candidate of ["target/debug/ironpipe", "target/release/ironpipe"]) {
    const full = join(ROOT, candidate);
    if (existsSync(full)) return full;
  }
  throw new Error(
    "Build ironpipe first with `cargo build -p ironpipe-cli`, or set IRONPIPE_BIN.",
  );
}

function loadDescriptors() {
  const text = execFileSync(binaryPath(), ["nodes", "--json"], {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 8 * 1024 * 1024,
  });
  const parsed = JSON.parse(text);
  if (!Array.isArray(parsed.nodes)) {
    throw new Error("`ironpipe nodes --json` did not return a nodes array.");
  }
  return parsed.nodes;
}

function slugFor(nodeType) {
  return nodeType.replace(/[._]/g, "-");
}

// Wraps text so no line exceeds WIDTH characters. `first` prefixes the first
// line and `next` prefixes continuation lines.
function wrap(text, first, next = first) {
  const words = String(text).split(/\s+/).filter(Boolean);
  if (words.length === 0) return first.trimEnd();
  const lines = [];
  let line = first;
  let prefix = first;
  let empty = true;
  for (const word of words) {
    if (empty) {
      line += word;
      empty = false;
    } else if (line.length + 1 + word.length <= WIDTH) {
      line += ` ${word}`;
    } else {
      lines.push(line);
      prefix = next;
      line = prefix + word;
    }
  }
  lines.push(line);
  return lines.join("\n");
}

function kindLabel(kind) {
  const value = kind.value;
  switch (kind.type) {
    case "text":
      return "text";
    case "long_text":
      return "long text";
    case "number":
      return "number";
    case "boolean":
      return "boolean";
    case "select":
      return "select";
    case "json":
      return "JSON";
    case "code":
      return "code";
    case "key_value":
      return "list of names and values";
    case "list":
      return "list of objects";
    case "conditions":
      return "conditions";
    case "credential":
      return `credential of type \`${value}\``;
    case "workflow":
      return "workflow ID";
    case "cron":
      return "cron expression";
    case "duration":
      return "duration in milliseconds";
    case "form_fields":
      return "form fields";
    default:
      return kind.type;
  }
}

function formatDefault(value) {
  if (value === null || value === undefined) return "none";
  const text = JSON.stringify(value);
  if (text.length > 50) return `${text.slice(0, 49)}…`;
  return `\`${text}\``;
}

function describeField(field, indent) {
  const pad = " ".repeat(indent);
  const lines = [];
  lines.push(`${pad}- Label: ${field.label}`);
  lines.push(`${pad}- Kind: ${kindLabel(field.kind)}`);
  lines.push(`${pad}- Required: ${field.required ? "yes" : "no"}`);
  if (field.kind.type === "code" && field.default !== null) {
    lines.push(`${pad}- Default: starter code shown below`);
  } else {
    lines.push(`${pad}- Default: ${formatDefault(field.default)}`);
  }
  lines.push(`${pad}- Expressions: ${field.expressions ? "yes" : "no"}`);
  if (field.once) lines.push(`${pad}- Resolved once: yes`);
  if (field.show_when) {
    const values = field.show_when.equals
      .map((value) => `\`${JSON.stringify(value)}\``)
      .join(", ");
    lines.push(
      ...wrap(
        `Shown when \`${field.show_when.key}\` is one of ${values}`,
        `${pad}- `,
        `${pad}  `,
      ).split("\n"),
    );
  }
  if (field.help) {
    lines.push(...wrap(`Help: ${field.help}`, `${pad}- `, `${pad}  `).split("\n"));
  }
  if (field.kind.type === "select" && field.kind.value.length > 0) {
    lines.push(`${pad}- Options:`);
    for (const option of field.kind.value) {
      lines.push(
        ...wrap(
          `\`${option.value}\` (${option.label})`,
          `${pad}  - `,
          `${pad}    `,
        ).split("\n"),
      );
    }
  }
  if (field.kind.type === "list" && field.kind.value.length > 0) {
    lines.push(`${pad}- Item fields:`);
    for (const inner of field.kind.value) {
      const summary = `${inner.label} (\`${inner.key}\`): ${kindLabel(inner.kind)}, ${
        inner.required ? "required" : "optional"
      }`;
      const help = inner.help ? ` — ${inner.help}` : "";
      lines.push(
        ...wrap(summary + help, `${pad}  - `, `${pad}    `).split("\n"),
      );
    }
  }
  if (field.kind.type === "code" && typeof field.default === "string") {
    lines.push("");
    lines.push(`${pad}Default code:`);
    lines.push("");
    lines.push(`${pad}\`\`\`javascript`);
    for (const codeLine of field.default.replace(/\n$/, "").split("\n")) {
      lines.push(`${pad}${codeLine}`);
    }
    lines.push(`${pad}\`\`\``);
    lines.push("");
  }
  return lines.join("\n").trimEnd();
}

function renderStepPage(step) {
  const guide = GUIDE_PAGES[step.type];
  if (!guide) {
    throw new Error(`No guide page mapping for step type ${step.type}.`);
  }
  const slug = slugFor(step.type);
  const parts = [];
  parts.push(
    "<!-- Generated by docs/reference/generate-steps.mjs. Do not edit by hand. -->",
  );
  parts.push("");
  parts.push(`# ${step.name} (\`${step.type}\`)`);
  parts.push("");
  parts.push(step.description);
  parts.push("");
  parts.push(`- Group: ${step.group}`);
  parts.push(`- Version: ${step.version}`);
  parts.push(
    `- Inputs: ${step.inputs.length === 0 ? "none" : step.inputs.map((input) => `\`${input}\``).join(", ")}`,
  );
  parts.push(`- Safe to repeat: ${step.safe_to_repeat ? "yes" : "no"}`);
  parts.push(`- Guide: [${step.name}](../../guide/${guide})`);
  parts.push(`- All steps: [Step reference](../steps.md)`);
  if (step.icon) parts.push(`- Icon: \`${step.icon}\``);
  parts.push("");
  parts.push("## Parameters");
  parts.push("");
  if (step.params.length === 0) {
    parts.push("This step has no settings.");
    parts.push("");
  } else {
    for (const field of step.params) {
      parts.push(`### \`${field.key}\``);
      parts.push("");
      parts.push(describeField(field, 0));
      parts.push("");
    }
  }
  return { slug, path: join(STEPS_DIR, `${slug}.md`), content: parts.join("\n").trimEnd() + "\n" };
}

function renderIndex(steps) {
  const parts = [];
  parts.push(
    "<!-- Generated by docs/reference/generate-steps.mjs. Do not edit by hand. -->",
  );
  parts.push("");
  parts.push("# Step reference");
  parts.push("");
  parts.push(
    ...wrap(
      "Every built-in trigger and step, generated from the step descriptors so this reference cannot fall out of date.",
      "",
    ).split("\n"),
  );
  parts.push("");
  parts.push(
    ...wrap(
      "Each page lists the step's inputs, whether it is safe to repeat, and every setting.",
      "",
    ).split("\n"),
  );
  parts.push("");
  parts.push("Run `node docs/reference/generate-steps.mjs` to rebuild these pages.");
  parts.push("");
  for (const group of ORDER) {
    const inGroup = steps
      .filter((step) => step.group === group)
      .sort((a, b) => a.name.localeCompare(b.name));
    if (inGroup.length === 0) continue;
    parts.push(`## ${GROUP_TITLES[group]}`);
    parts.push("");
    for (const step of inGroup) {
      const slug = slugFor(step.type);
      parts.push(`- [${step.name}](steps/${slug}.md)`);
      parts.push(
        ...wrap(step.description, `  \`${step.type}\`: `, "  ").split("\n"),
      );
    }
    parts.push("");
  }
  return parts.join("\n").trimEnd() + "\n";
}

const descriptors = loadDescriptors();
const desired = new Map();
desired.set(INDEX_PATH, renderIndex(descriptors));
for (const step of descriptors) {
  const page = renderStepPage(step);
  desired.set(page.path, page.content);
}

const check = process.argv.includes("--check");
const problems = [];
if (!check && !existsSync(STEPS_DIR)) mkdirSync(STEPS_DIR, { recursive: true });

for (const [path, content] of desired) {
  const relative = path.slice(ROOT.length + 1);
  if (check) {
    const current = existsSync(path) ? readFileSync(path, "utf8") : null;
    if (current !== content) {
      problems.push(relative);
    }
  } else {
    writeFileSync(path, content);
  }
}

if (check && problems.length > 0) {
  console.error(
    `Step reference is out of date. Run \`node docs/reference/generate-steps.mjs\`:\n${problems
      .map((file) => `  ${file}`)
      .join("\n")}`,
  );
  process.exit(1);
}

if (!check) {
  if (existsSync(STEPS_DIR)) {
    const expected = new Set(
      [...desired.keys()].map((path) => path.slice(STEPS_DIR.length + 1)),
    );
    for (const step of descriptors) expected.add(`${slugFor(step.type)}.md`);
    console.log(`Generated ${desired.size} files for ${descriptors.length} step types.`);
  }
}

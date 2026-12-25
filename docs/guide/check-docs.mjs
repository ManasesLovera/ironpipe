#!/usr/bin/env node
// Checks the user documentation: local links and anchors, the generated step
// reference, example workflow validation, and markdownlint when it is installed.
// Run with `node docs/guide/check-docs.mjs`.

import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = resolve(HERE, "../..");

function binaryPath() {
  if (process.env.IRONPIPE_BIN) return process.env.IRONPIPE_BIN;
  for (const candidate of ["target/debug/ironpipe", "target/release/ironpipe"]) {
    const full = join(ROOT, candidate);
    if (existsSync(full)) return full;
  }
  return null;
}

function markdownFiles(dir) {
  const files = [];
  if (!existsSync(dir)) return files;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...markdownFiles(full));
    } else if (entry.isFile() && entry.name.endsWith(".md")) {
      files.push(full);
    }
  }
  return files.sort();
}

const ownedFiles = [
  join(ROOT, "README.md"),
  ...markdownFiles(join(ROOT, "docs/guide")),
  ...markdownFiles(join(ROOT, "docs/reference")),
  ...markdownFiles(join(ROOT, "examples")),
].filter((file) => existsSync(file));

const failures = [];

function headingSlug(text) {
  return text
    .trim()
    .toLowerCase()
    .replace(/<[^>]*>/g, "")
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .replace(/\s+/g, "-");
}

function anchorsOf(file) {
  const anchors = new Set();
  const counts = new Map();
  let fence = null;
  for (const line of readFileSync(file, "utf8").split("\n")) {
    const fenceMatch = /^\s*(`{3,}|~{3,})/.exec(line);
    if (fenceMatch) {
      const marker = fenceMatch[1][0];
      if (fence === null) fence = marker;
      else if (fence === marker) fence = null;
      continue;
    }
    if (fence !== null) continue;
    const heading = /^\s{0,3}#{1,6}\s+(.*?)\s*#*\s*$/.exec(line);
    if (!heading) continue;
    const base = headingSlug(heading[1]);
    const seen = counts.get(base) ?? 0;
    counts.set(base, seen + 1);
    anchors.add(seen === 0 ? base : `${base}-${seen}`);
  }
  return anchors;
}

const anchorCache = new Map();
function getAnchors(file) {
  if (!anchorCache.has(file)) anchorCache.set(file, anchorsOf(file));
  return anchorCache.get(file);
}

function checkLinks() {
  let count = 0;
  const linkPattern = /!?\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g;
  for (const file of ownedFiles) {
    const text = readFileSync(file, "utf8");
    let fence = null;
    const lines = text.split("\n");
    for (let index = 0; index < lines.length; index += 1) {
      const raw = lines[index];
      const fenceMatch = /^\s*(`{3,}|~{3,})/.exec(raw);
      if (fenceMatch) {
        const marker = fenceMatch[1][0];
        if (fence === null) fence = marker;
        else if (fence === marker) fence = null;
        continue;
      }
      if (fence !== null) continue;
      const line = raw.replace(/`[^`]*`/g, "");
      for (const match of line.matchAll(linkPattern)) {
        const target = match[1];
        if (/^(https?:|mailto:|tel:|data:)/i.test(target)) continue;
        count += 1;
        const where = `${relative(ROOT, file)}:${index + 1}`;
        const [pathPart, anchorPart] = target.split("#");
        let destination = file;
        if (pathPart) {
          destination = resolve(dirname(file), decodeURIComponent(pathPart));
          if (!existsSync(destination)) {
            failures.push(`${where}: link target does not exist: ${target}`);
            continue;
          }
        }
        if (anchorPart) {
          if (extname(destination) !== ".md" || !statSync(destination).isFile()) {
            failures.push(`${where}: anchor used on a non-Markdown target: ${target}`);
            continue;
          }
          const anchor = decodeURIComponent(anchorPart).toLowerCase();
          if (!getAnchors(destination).has(anchor)) {
            failures.push(`${where}: heading anchor not found: ${target}`);
          }
        }
      }
    }
  }
  return count;
}

function checkGenerated() {
  const result = spawnSync(
    process.execPath,
    [join(ROOT, "docs/reference/generate-steps.mjs"), "--check"],
    { cwd: ROOT, encoding: "utf8" },
  );
  if (result.status !== 0) {
    const detail = (result.stderr || result.stdout || "").trim();
    failures.push(detail || "generated step reference check failed");
  }
}

function checkExamples() {
  const binary = binaryPath();
  if (!binary) {
    failures.push(
      "No ironpipe binary found. Build it with `cargo build -p ironpipe-cli`, or set IRONPIPE_BIN.",
    );
    return 0;
  }
  const dir = join(ROOT, "examples");
  const files = readdirSync(dir)
    .filter((name) => name.endsWith(".json"))
    .sort();
  if (files.length === 0) {
    failures.push("No example workflow files found in examples/.");
    return 0;
  }
  for (const name of files) {
    const path = join(dir, name);
    const result = spawnSync(binary, ["validate", path, "--json"], {
      cwd: ROOT,
      encoding: "utf8",
    });
    let report;
    try {
      report = JSON.parse(result.stdout);
    } catch {
      failures.push(`examples/${name}: validate did not print JSON: ${result.stderr.trim()}`);
      continue;
    }
    if (result.status !== 0 || report.ok !== true) {
      const issues = Array.isArray(report.errors)
        ? report.errors.map((issue) => `${issue.path}: ${issue.message}`).join("; ")
        : result.stderr.trim();
      failures.push(`examples/${name}: validation failed: ${issues}`);
    }
  }
  return files.length;
}

function checkTemplates() {
  const templates = join(ROOT, "examples/templates.ts");
  if (!existsSync(templates)) {
    failures.push("examples/templates.ts is missing; the app templates cannot be loaded.");
    return 0;
  }
  const code = `
    const { EXAMPLE_TEMPLATES } = await import(process.env.TEMPLATES_URL);
    const entries = EXAMPLE_TEMPLATES.map((entry) => {
      const timezone = entry.workflow().settings.timezone;
      return {
        id: entry.id,
        name: entry.name,
        stepCount: entry.stepCount,
        requiredCredentials: entry.requiredCredentials,
        workflow: entry.workflow(timezone),
      };
    });
    console.log(JSON.stringify(entries));
  `;
  const result = spawnSync(process.execPath, ["--no-warnings", "--input-type=module", "-e", code], {
    cwd: ROOT,
    encoding: "utf8",
    env: { ...process.env, TEMPLATES_URL: pathToFileURL(templates).href },
  });
  if (result.status !== 0) {
    failures.push(`examples/templates.ts could not be loaded: ${result.stderr.trim()}`);
    return 0;
  }
  let entries;
  try {
    entries = JSON.parse(result.stdout);
  } catch {
    failures.push("examples/templates.ts did not produce readable entries.");
    return 0;
  }
  const byId = new Map(entries.map((entry) => [entry.id, entry]));
  const seen = new Set();
  let count = 0;
  for (const name of readdirSync(join(ROOT, "examples")).filter((file) => file.endsWith(".json"))) {
    const id = name.slice(0, -".json".length);
    const entry = byId.get(id);
    if (!entry) {
      failures.push(`examples/${name} has no entry in examples/templates.ts`);
      continue;
    }
    seen.add(id);
    count += 1;
    const file = JSON.parse(readFileSync(join(ROOT, "examples", name), "utf8"));
    if (JSON.stringify(entry.workflow) !== JSON.stringify(file)) {
      failures.push(`examples/templates.ts entry ${id} does not match examples/${name}`);
    }
    if (entry.name !== file.name || entry.stepCount !== file.nodes.length) {
      failures.push(`examples/templates.ts entry ${id} has wrong name or step count`);
    }
  }
  for (const id of byId.keys()) {
    if (!seen.has(id)) {
      failures.push(`examples/templates.ts entry ${id} has no examples/${id}.json`);
    }
  }
  return count;
}

function checkMarkdownlint() {
  const result = spawnSync("markdownlint", ["--version"], { encoding: "utf8" });
  if (result.status !== 0) {
    failures.push(
      "markdownlint is not installed. Install markdownlint-cli, for example with `npm install --global markdownlint-cli@0.48.0`.",
    );
    return false;
  }
  const lint = spawnSync(
    "markdownlint",
    ownedFiles.map((file) => relative(ROOT, file)),
    { cwd: ROOT, encoding: "utf8" },
  );
  if (lint.status !== 0) {
    const detail = (lint.stdout + lint.stderr).trim();
    failures.push(`markdownlint failed:\n${detail}`);
  }
  return true;
}

const linkCount = checkLinks();
checkGenerated();
const exampleCount = checkExamples();
const templateCount = checkTemplates();
const linted = checkMarkdownlint();

if (failures.length > 0) {
  console.error(`Documentation checks failed:\n${failures.map((line) => `- ${line}`).join("\n")}`);
  process.exit(1);
}

console.log(
  `Documentation checks passed: ${linkCount} local links in ${ownedFiles.length} files, ${exampleCount} examples validated, ${templateCount} app templates matched, generated step reference current${linted ? ", markdownlint clean" : ""}.`,
);

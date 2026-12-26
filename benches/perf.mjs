#!/usr/bin/env node
// End-to-end performance measurements for ironpipe.
//
// Usage:
//   node benches/perf.mjs all --out results.json
//   node benches/perf.mjs startup|idle|webhook|n8n|runs|items|canvas|bundle
//   node benches/perf.mjs load --duration=3600 --rate=1 --sample=30 --out load.json
//
// Requires the release binary at target/release/ironpipe (or IRONPIPE_BIN).
// The canvas mode uses Playwright from e2e/node_modules; run `bun install` first.

import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..");
const BINARY = process.env.IRONPIPE_BIN ?? path.join(REPO_ROOT, "target/release/ironpipe");
const WEB_DIST = path.join(REPO_ROOT, "web/dist");
const WORK_ROOT =
  process.env.IRONPIPE_BENCH_TMP ?? path.join(os.homedir(), ".cache/ironpipe-orch/32-perf-work");
const PASSWORD = "correct horse battery";
const N8N_BASE = process.env.N8N_BASE ?? "http://127.0.0.1:5678";
const N8N_HOOK = process.env.N8N_HOOK ?? "ironpipe-hook";

const now = () => performance.now();
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function parseArgs(argv) {
  const positional = [];
  const flags = {};
  for (const arg of argv) {
    if (arg.startsWith("--")) {
      const [key, value] = arg.slice(2).split("=", 2);
      flags[key] = value ?? "true";
    } else {
      positional.push(arg);
    }
  }
  return { command: positional[0] ?? "all", flags };
}

function stats(values) {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const sum = sorted.reduce((a, b) => a + b, 0);
  const median =
    sorted.length % 2 === 1
      ? sorted[(sorted.length - 1) / 2]
      : (sorted[sorted.length / 2 - 1] + sorted[sorted.length / 2]) / 2;
  const p95 = sorted[Math.min(sorted.length - 1, Math.ceil(sorted.length * 0.95) - 1)];
  return {
    count: sorted.length,
    min: round(sorted[0]),
    median: round(median),
    mean: round(sum / sorted.length),
    p95: round(p95),
    max: round(sorted[sorted.length - 1]),
    values_ms: sorted.map((value) => round(value)),
  };
}

function round(value, digits = 3) {
  const factor = 10 ** digits;
  return Math.round(value * factor) / factor;
}

function fileSize(file) {
  try {
    return fs.statSync(file).size;
  } catch {
    return null;
  }
}

async function freePort() {
  return await new Promise((resolve, reject) => {
    const probe = net.createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const address = probe.address();
      if (!address || typeof address === "string") {
        probe.close();
        reject(new Error("could not find a free port"));
        return;
      }
      const port = address.port;
      probe.close((error) => (error ? reject(error) : resolve(port)));
    });
  });
}

function cleanEnv() {
  const env = {};
  for (const [key, value] of Object.entries(process.env)) {
    if (value === undefined) continue;
    if (key.startsWith("IRONPIPE_") || key === "RUST_LOG") continue;
    env[key] = value;
  }
  return env;
}

class Api {
  constructor(baseUrl) {
    this.baseUrl = baseUrl;
    this.cookie = null;
    this.sessionToken = null;
  }

  async request(route, { method, body, headers = {} } = {}) {
    const verb = method ?? (body === undefined ? "GET" : "POST");
    const requestHeaders = { ...headers };
    if (body !== undefined) requestHeaders["content-type"] = "application/json";
    if (this.cookie) requestHeaders.cookie = this.cookie;
    if (verb !== "GET" && verb !== "HEAD") requestHeaders.origin = this.baseUrl;
    const response = await fetch(`${this.baseUrl}${route}`, {
      method: verb,
      headers: requestHeaders,
      body: body === undefined ? undefined : JSON.stringify(body),
      redirect: "manual",
    });
    const setCookies =
      typeof response.headers.getSetCookie === "function"
        ? response.headers.getSetCookie()
        : [];
    for (const raw of setCookies) {
      const first = raw.split(";")[0].trim();
      if (first.startsWith("ironpipe_session=")) {
        this.cookie = first;
        this.sessionToken = first.slice("ironpipe_session=".length);
      }
    }
    const text = await response.text();
    let data = null;
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        data = text;
      }
    }
    if (!response.ok) {
      throw new Error(
        `${verb} ${route} failed: ${response.status} ${text.slice(0, 500)}`,
      );
    }
    return data;
  }

  async ensureOwner() {
    const state = await this.request("/api/setup");
    if (state.required) {
      await this.request("/api/setup", {
        method: "POST",
        body: { full_name: "Bench Owner", email: "bench@example.com", password: PASSWORD, timezone: "UTC" },
      });
    } else {
      await this.request("/api/login", { method: "POST", body: { password: PASSWORD } });
    }
  }

  async createWorkflow(draft) {
    const created = await this.request("/api/workflows", { method: "POST", body: { draft } });
    return created.id;
  }

  async publish(id) {
    await this.request(`/api/workflows/${id}/publish`, {
      method: "POST",
      body: { name: "Perf version 1", description: "" },
    });
  }

  async startRun(id, input) {
    const body = input === undefined ? {} : { input };
    return await this.request(`/api/workflows/${id}/run`, { method: "POST", body });
  }

  async runDetail(id) {
    return await this.request(`/api/runs/${id}`);
  }

  async waitRun(id, timeoutMs = 120_000) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    try {
      const headers = { accept: "text/event-stream" };
      if (this.cookie) headers.cookie = this.cookie;
      const response = await fetch(`${this.baseUrl}/api/runs/${id}/events`, {
        headers,
        signal: controller.signal,
      });
      if (!response.ok) {
        throw new Error(`run events returned ${response.status}: ${await response.text()}`);
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      let terminalStatus = null;
      while (terminalStatus === null) {
        const { value, done } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        let separator = buffer.indexOf("\n\n");
        while (separator !== -1) {
          const frame = buffer.slice(0, separator);
          buffer = buffer.slice(separator + 2);
          separator = buffer.indexOf("\n\n");
          const eventLine = /^event: (.+)$/m.exec(frame);
          const dataLine = /^data: (.+)$/m.exec(frame);
          if (!eventLine || !dataLine) continue;
          const eventName = eventLine[1].trim();
          if (eventName !== "snapshot" && eventName !== "run_finished") continue;
          const data = JSON.parse(dataLine[1]);
          const status = data.status;
          if (["success", "failed", "cancelled"].includes(status)) {
            terminalStatus = status;
          }
        }
      }
      await reader.cancel().catch(() => {});
      if (terminalStatus === null) {
        throw new Error(`run ${id} events ended without a terminal status`);
      }
      return terminalStatus;
    } finally {
      clearTimeout(timer);
    }
  }
}

function node(id, type, name, params = {}, position = { x: 0, y: 0 }) {
  return { id, type, type_version: 1, name, position, params };
}

function edge(from, to, output = "main", input = "main") {
  return { from, output, to, input };
}

function workflow(name, nodes, edges) {
  return {
    format: 1,
    name,
    settings: {
      timezone: "UTC",
      timeout_ms: 30_000,
      error_workflow: null,
      save_runs: "all",
    },
    nodes,
    edges,
  };
}

function webhookScriptWorkflow(name, hookPath) {
  const code =
    "return [{ got: $json.body, keys: Object.keys($json) }];";
  return workflow(
    name,
    [
      node("hook", "trigger.webhook", "Hook", {
        path: hookPath,
        method: "POST",
        authentication: "none",
        response_mode: "last_step",
      }),
      node("js", "action.script", "JS", { mode: "all", code }),
    ],
    [edge("hook", "js")],
  );
}

function manualScriptWorkflow(name, code, withSet = false) {
  const nodes = [
    node("start", "trigger.manual", "Start"),
    node("js", "action.script", "JS", { mode: "all", code }),
  ];
  const edges = [edge("start", "js")];
  if (withSet) {
    nodes.push(
      node("done", "logic.set", "Done", {
        mode: "add_replace",
        fields: [{ path: "done", type: "string", value: "yes" }],
      }),
    );
    edges.push(edge("js", "done"));
  }
  return workflow(name, nodes, edges);
}

function largeItemWorkflow(name) {
  const code = `return $items
    .filter((item) => item.active)
    .map((item) => ({
      id: item.id,
      label: item.name.toUpperCase(),
      total: item.amount * 1.1,
    }));`;
  return manualScriptWorkflow(name, code);
}

function readProcStatus(pid) {
  try {
    const status = fs.readFileSync(`/proc/${pid}/status`, "utf8");
    const get = (key) => {
      const match = new RegExp(`^${key}:\\s+(\\d+)`, "m").exec(status);
      return match ? Number(match[1]) : null;
    };
    return {
      vm_rss_kb: get("VmRSS"),
      vm_hwm_kb: get("VmHWM"),
      threads: get("Threads"),
    };
  } catch {
    return null;
  }
}

function fdCount(pid) {
  try {
    return fs.readdirSync(`/proc/${pid}/fd`).length;
  } catch {
    return null;
  }
}

function dbStats(dataDir) {
  const sizes = {};
  for (const suffix of ["ironpipe.db", "ironpipe.db-wal", "ironpipe.db-shm"]) {
    sizes[suffix] = fileSize(path.join(dataDir, suffix));
  }
  const total = Object.values(sizes).reduce((sum, value) => sum + (value ?? 0), 0);
  return { files: sizes, total_bytes: total };
}

let workSequence = 0;
function workDir(label) {
  fs.mkdirSync(WORK_ROOT, { recursive: true });
  const id = `${label}-${process.pid}-${Date.now()}-${++workSequence}`;
  const dir = path.join(WORK_ROOT, id);
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

class Server {
  constructor(options, port, workDir) {
    this.options = options;
    this.port = port;
    this.dir = workDir;
    this.dataDir = path.join(workDir, "data");
    this.logPath = path.join(workDir, "server.log");
    this.publicUrl = `http://127.0.0.1:${port}`;
    this.api = new Api(this.publicUrl);
    this.child = null;
    this.logFd = null;
    this.startupMs = null;
  }

  static async launch(label, { dataDir, env } = {}) {
    if (!fs.existsSync(BINARY)) {
      throw new Error(`missing ${BINARY}; build with \`just build\` first`);
    }
    const work = workDir(label);
    const dir = dataDir ?? path.join(work, "data");
    fs.mkdirSync(dir, { recursive: true });
    const port = await freePort();
    const server = new Server({ env }, port, work);
    server.dataDir = dir;
    await server.spawn();
    return server;
  }

  args() {
    return [
      "serve",
      "--data-dir",
      this.dataDir,
      "--listen",
      `127.0.0.1:${this.port}`,
      "--public-url",
      this.publicUrl,
    ];
  }

  async spawn() {
    this.logFd = fs.openSync(this.logPath, "a");
    fs.writeSync(this.logFd, `\n=== start ${new Date().toISOString()} ===\n`);
    const started = now();
    const child = spawn(BINARY, this.args(), {
      cwd: this.dir,
      env: { ...cleanEnv(), ...(this.options.env ?? {}) },
      stdio: ["ignore", this.logFd, this.logFd],
    });
    this.child = child;
    child.once("exit", () => {
      if (this.child === child) this.child = null;
    });
    await this.waitHealthy(child, 30_000);
    this.startupMs = now() - started;
  }

  async waitHealthy(child, timeoutMs) {
    const deadline = now() + timeoutMs;
    let lastError = null;
    while (now() < deadline) {
      if (child.exitCode !== null) {
        throw new Error(`server exited during startup (code ${child.exitCode})`);
      }
      try {
        const response = await fetch(`${this.publicUrl}/healthz`, {
          signal: AbortSignal.timeout(2000),
        });
        if (response.ok) {
          await response.text();
          return;
        }
        lastError = new Error(`healthz ${response.status}`);
      } catch (error) {
        lastError = error;
      }
      await delay(2);
    }
    throw new Error(`server was not healthy in ${timeoutMs}ms: ${lastError}`);
  }

  get pid() {
    return this.child?.pid ?? null;
  }

  memory() {
    return this.pid ? readProcStatus(this.pid) : null;
  }

  async stop() {
    const child = this.child;
    if (!child) return;
    const exited = new Promise((resolve) => child.once("exit", resolve));
    child.kill("SIGTERM");
    await Promise.race([exited, delay(3000)]);
    if (this.child === child) {
      child.kill("SIGKILL");
      await Promise.race([exited, delay(2000)]);
    }
    this.child = null;
    if (this.logFd !== null) {
      fs.closeSync(this.logFd);
      this.logFd = null;
    }
  }

  cleanup() {
    fs.rmSync(this.dir, { recursive: true, force: true });
  }
}

function cleanWorkRootIfEmpty() {
  try {
    if (fs.existsSync(WORK_ROOT) && fs.readdirSync(WORK_ROOT).length === 0) {
      fs.rmdirSync(WORK_ROOT);
    }
  } catch {
    // Ignore cleanup failures.
  }
}

async function withServer(label, fn, options = {}) {
  const server = await Server.launch(label, options);
  try {
    return await fn(server);
  } finally {
    await server.stop();
    if (!options.keep) server.cleanup();
    cleanWorkRootIfEmpty();
  }
}

async function measureStartup({ coldTrials = 5, warmTrials = 5 } = {}) {
  const cold = [];
  for (let i = 0; i < coldTrials; i += 1) {
    const ms = await withServer("startup-cold", async (server) => server.startupMs);
    cold.push(round(ms));
  }
  const warmDir = workDir("startup-warm");
  let warmDataDir = path.join(warmDir, "data");
  let warm = [];
  try {
    const first = await Server.launch("startup-warm-first", { dataDir: warmDataDir });
    await first.api.ensureOwner();
    await first.stop();
    first.cleanup();
    for (let i = 0; i < warmTrials; i += 1) {
      const ms = await Server.launch("startup-warm", { dataDir: warmDataDir }).then(
        async (server) => {
          const value = server.startupMs;
          await server.stop();
          server.cleanup();
          return value;
        },
      );
      warm.push(round(ms));
    }
  } finally {
    fs.rmSync(warmDir, { recursive: true, force: true });
  }
  cleanWorkRootIfEmpty();
  return {
    binary: BINARY,
    cold: { trials: coldTrials, stats: stats(cold) },
    warm: { trials: warmTrials, stats: stats(warm), note: "restart with existing database" },
  };
}

async function measureIdle({ seconds = 30 } = {}) {
  return await withServer(
    "idle",
    async (server) => {
      await server.api.ensureOwner();
      const samples = [];
      const start = now();
      let next = 0;
      while (now() - start < seconds * 1000) {
        const elapsed = now() - start;
        if (elapsed >= next) {
          samples.push({
            at_s: round(elapsed / 1000, 2),
            ...server.memory(),
            open_fds: fdCount(server.pid),
            db: dbStats(server.dataDir),
          });
          next += 5000;
        }
        await delay(100);
      }
      samples.push({
        at_s: round((now() - start) / 1000, 2),
        ...server.memory(),
        open_fds: fdCount(server.pid),
        db: dbStats(server.dataDir),
      });
      const last = samples[samples.length - 1];
      if (last.vm_rss_kb == null || last.vm_hwm_kb == null) {
        throw new Error("could not read VmRSS/VmHWM from /proc for the idle server");
      }
      return {
        seconds,
        rss_mib: round(last.vm_rss_kb / 1024),
        hwm_mib: round(last.vm_hwm_kb / 1024),
        samples,
      };
    },
    { env: {} },
  );
}

async function measureWebhook({ samples = 20 } = {}) {
  return await withServer("webhook", async (server) => {
    await server.api.ensureOwner();
    const pathName = `perf-hook-${process.pid}`;
    const id = await server.api.createWorkflow(webhookScriptWorkflow("Perf webhook", pathName));
    await server.api.publish(id);
    const url = `${server.publicUrl}/hook/${pathName}`;
    const payload = { name: "Ana", value: 2 };
    const call = async () => {
      const t0 = now();
      const response = await fetch(url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(payload),
      });
      const text = await response.text();
      const ms = now() - t0;
      if (response.status !== 200) {
        throw new Error(`webhook returned ${response.status}: ${text.slice(0, 300)}`);
      }
      const parsed = JSON.parse(text);
      if (parsed.got?.name !== "Ana") {
        throw new Error(`unexpected webhook body: ${text.slice(0, 300)}`);
      }
      return { ms, body: parsed };
    };
    const first = await call();
    const all = [];
    for (let i = 0; i < samples; i += 1) all.push(await call());
    return {
      workflow: "trigger.webhook (response_mode=last_step) -> action.script -> response",
      samples,
      first_call_ms: round(first.ms),
      response: { status: 200, body: first.body },
      stats: stats(all.map((entry) => entry.ms)),
    };
  });
}

async function measureN8n({ samples = 20 } = {}) {
  let healthy = false;
  try {
    const response = await fetch(`${N8N_BASE}/healthz`, {
      signal: AbortSignal.timeout(2000),
    });
    healthy = response.ok;
    await response.text();
  } catch {
    healthy = false;
  }
  if (!healthy) {
    return { available: false, reason: `n8n is not reachable at ${N8N_BASE}` };
  }
  const url = `${N8N_BASE}/webhook/${N8N_HOOK}`;
  const payload = { name: "Ana", value: 2 };
  const call = async () => {
    const t0 = now();
    const response = await fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(payload),
    });
    const text = await response.text();
    const ms = now() - t0;
    if (response.status < 200 || response.status >= 300) {
      throw new Error(`n8n webhook returned ${response.status}: ${text.slice(0, 300)}`);
    }
    let body = null;
    try {
      body = JSON.parse(text);
    } catch {
      body = text;
    }
    return { ms, body };
  };
  const first = await call();
  const all = [];
  for (let i = 0; i < samples; i += 1) all.push(await call());
  return {
    available: true,
    url,
    workflow: "n8n 3.7.6 webhook (responseNode) -> Code -> Respond (201)",
    samples,
    first_call_ms: round(first.ms),
    response: { body: first.body },
    stats: stats(all.map((entry) => entry.ms)),
  };
}

async function measureRunsPerSecond({ sequential = 50, concurrentRuns = 200, concurrency = 20 } = {}) {
  return await withServer("runs", async (server) => {
    await server.api.ensureOwner();
    const code = "return $items.map((item) => ({ ...item, processed: true }));";
    const id = await server.api.createWorkflow(
      manualScriptWorkflow("Perf runs", code, true),
    );
    const input = [{ json: { value: 1 } }];

    const sequentialTimes = [];
    const seqStart = now();
    for (let i = 0; i < sequential; i += 1) {
      const runStart = now();
      const { run_id: runId } = await server.api.startRun(id, input);
      const status = await server.api.waitRun(runId, 30_000);
      if (status !== "success") throw new Error(`run failed: ${status}`);
      sequentialTimes.push(now() - runStart);
    }
    const seqWallMs = now() - seqStart;

    const concStart = now();
    let nextIndex = 0;
    const worker = async () => {
      while (true) {
        const index = nextIndex;
        nextIndex += 1;
        if (index >= concurrentRuns) return;
        const { run_id: runId } = await server.api.startRun(id, input);
        const status = await server.api.waitRun(runId, 60_000);
        if (status !== "success") throw new Error(`run failed: ${status}`);
      }
    };
    await Promise.all(Array.from({ length: concurrency }, () => worker()));
    const concWallMs = now() - concStart;

    return {
      workflow: "trigger.manual -> action.script -> logic.set (3 steps, 1 input item)",
      sequential: {
        runs: sequential,
        wall_ms: round(seqWallMs),
        runs_per_second: round(sequential / (seqWallMs / 1000), 2),
        per_run_ms: stats(sequentialTimes),
      },
      concurrent: {
        runs: concurrentRuns,
        concurrency,
        wall_ms: round(concWallMs),
        runs_per_second: round(concurrentRuns / (concWallMs / 1000), 2),
      },
    };
  });
}

async function measureLargeItems({ sizes = [1000, 10000] } = {}) {
  return await withServer("items", async (server) => {
    await server.api.ensureOwner();
    const id = await server.api.createWorkflow(largeItemWorkflow("Perf large items"));
    const results = [];
    for (const size of sizes) {
      const items = Array.from({ length: size }, (_, i) => ({
        json: {
          id: i,
          name: `item-${i}`,
          amount: i * 1.5,
          active: i % 2 === 0,
        },
      }));
      const runStart = now();
      const { run_id: runId } = await server.api.startRun(id, items);
      const started = now();
      const status = await server.api.waitRun(runId, 120_000);
      const wallMs = now() - runStart;
      if (status !== "success") throw new Error(`large item run failed: ${status}`);
      const detailStart = now();
      const detail = await server.api.runDetail(runId);
      const fetchMs = now() - detailStart;
      const step = detail.steps?.find((entry) => entry.node_id === "js");
      const createdMs = Date.parse(detail.created_at);
      const endedMs = detail.ended_at ? Date.parse(detail.ended_at) : null;
      const startedMs = detail.started_at ? Date.parse(detail.started_at) : null;
      results.push({
        items: size,
        submit_ms: round(started - runStart),
        client_wall_ms: round(wallMs),
        server_created_to_end_ms: endedMs === null ? null : endedMs - createdMs,
        server_run_ms: endedMs === null || startedMs === null ? null : endedMs - startedMs,
        step_duration_ms: step?.duration_ms ?? null,
        output_count: step?.item_counts?.main ?? null,
        note: "client_wall_ms is from POST to the run_finished event; detail fetch after it is excluded",
        detail_fetch_ms: round(fetchMs),
      });
    }
    return {
      workflow: "trigger.manual -> action.script (filter+map over all items), last_step",
      sizes,
      results,
    };
  });
}

function measureBundle() {
  const binaryBytes = fileSize(BINARY);
  const files = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else files.push(full);
    }
  };
  if (fs.existsSync(WEB_DIST)) walk(WEB_DIST);
  const webFiles = files
    .map((file) => {
      const data = fs.readFileSync(file);
      return {
        file: path.relative(WEB_DIST, file),
        bytes: data.length,
        gzip_bytes: zlib.gzipSync(data, { level: 9 }).length,
      };
    })
    .sort((a, b) => b.bytes - a.bytes);
  const totalRaw = webFiles.reduce((sum, entry) => sum + entry.bytes, 0);
  const totalGzip = webFiles.reduce((sum, entry) => sum + entry.gzip_bytes, 0);
  const binaryInfo = {};
  if (binaryBytes !== null) {
    try {
      const mode = fs.statSync(BINARY).mode;
      binaryInfo.file = spawnSync("file", [BINARY], { encoding: "utf8" }).stdout?.trim() ?? "";
      binaryInfo.mode = `0${(mode & 0o777).toString(8)}`;
    } catch {
      // `file` is optional.
    }
  }
  return {
    binary: {
      path: BINARY,
      bytes: binaryBytes,
      mib: binaryBytes === null ? null : round(binaryBytes / (1024 * 1024), 2),
      ...binaryInfo,
    },
    web: {
      dist: WEB_DIST,
      files: webFiles.length,
      total_bytes: totalRaw,
      total_mib: round(totalRaw / (1024 * 1024), 3),
      gzip_bytes: totalGzip,
      gzip_mib: round(totalGzip / (1024 * 1024), 3),
      largest: webFiles.slice(0, 12),
    },
  };
}

function findChromium(chromium) {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE) {
    return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE;
  }
  try {
    const expected = chromium.executablePath();
    if (expected && fs.existsSync(expected)) return undefined;
  } catch {
    // Fall through to the cache search.
  }
  const cache = path.join(os.homedir(), ".cache/ms-playwright");
  let entries = [];
  try {
    entries = fs
      .readdirSync(cache)
      .filter((name) => /^chromium-\d+$/.test(name))
      .sort((a, b) => Number(b.split("-")[1]) - Number(a.split("-")[1]));
  } catch {
    return undefined;
  }
  for (const entry of entries) {
    for (const relative of ["chrome-linux64/chrome", "chrome-linux/chrome"]) {
      const candidate = path.join(cache, entry, relative);
      if (fs.existsSync(candidate)) return candidate;
    }
  }
  return undefined;
}

function loadPlaywright() {
  const require = createRequire(path.join(REPO_ROOT, "e2e/package.json"));
  return require("@playwright/test");
}

function canvasWorkflow(name, count) {
  const columns = 10;
  const nodes = [];
  const edges = [];
  for (let i = 0; i < count; i += 1) {
    const col = i % columns;
    const row = Math.floor(i / columns);
    nodes.push(
      node(
        `step_${i}`,
        "logic.set",
        `Step ${i}`,
        {
          mode: "add_replace",
          fields: [{ path: "value", type: "string", value: `value ${i}` }],
        },
        { x: col * 280, y: row * 150 },
      ),
    );
    if (i > 0) edges.push(edge(`step_${i - 1}`, `step_${i}`));
  }
  return workflow(name, nodes, edges);
}

async function measureCanvas({ sizes = [100, 250] } = {}) {
  const { chromium } = loadPlaywright();
  const executablePath = findChromium(chromium);
  return await withServer("canvas", async (server) => {
    await server.api.ensureOwner();
    const browser = await chromium.launch({
      headless: true,
      ...(executablePath ? { executablePath } : {}),
      args: ["--disable-dev-shm-usage"],
    });
    try {
      const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
      if (server.api.sessionToken) {
        await context.addCookies([
          {
            name: "ironpipe_session",
            value: server.api.sessionToken,
            url: server.publicUrl,
          },
        ]);
      }
      // Warm the HTTP cache and JavaScript engine with the editor shell before
      // timing workflow pages, so the first size is not penalized for loading the
      // bundle and fonts.
      const warmPage = await context.newPage();
      await warmPage.goto(server.publicUrl, { waitUntil: "networkidle", timeout: 30_000 });
      await warmPage.close();
      const results = [];
      for (const size of sizes) {
        const id = await server.api.createWorkflow(canvasWorkflow(`Canvas ${size}`, size));
        const page = await context.newPage();
        page.on("pageerror", (error) => {
          console.error(`canvas page error: ${error.message}`);
        });
        const t0 = now();
        await page.goto(`${server.publicUrl}/workflows/${id}`, {
          waitUntil: "domcontentloaded",
          timeout: 30_000,
        });
        await page.waitForFunction(
          (expected) => document.querySelectorAll(".react-flow__node").length === expected,
          size,
          { timeout: 30_000 },
        );
        const loadMs = now() - t0;
        await page.waitForTimeout(250);

        const selectStart = now();
        await page.locator(".react-flow__node").first().click();
        await page.getByRole("complementary").first().waitFor({ timeout: 5000 });
        const selectMs = now() - selectStart;

        await page.evaluate(() => {
          window.__perf = { frames: [], done: false };
          let last = performance.now();
          const start = last;
          function frame(time) {
            window.__perf.frames.push(time - last);
            last = time;
            if (time - start < 2000) requestAnimationFrame(frame);
            else window.__perf.done = true;
          }
          requestAnimationFrame(frame);
        });
        const panStart = now();
        let step = 0;
        while (now() - panStart < 1800) {
          await page.mouse.move(720, 450);
          const delta = step % 20 < 10 ? 60 : -60;
          await page.mouse.wheel(0, delta);
          await page.mouse.move(720 + (step % 2 === 0 ? 40 : -40), 450);
          step += 1;
          await delay(16);
        }
        await page.waitForFunction(() => window.__perf?.done === true, undefined, {
          timeout: 5000,
        });
        const frames = await page.evaluate(() => window.__perf.frames);
        await page.close();
        const frameMs = frames.slice(1);
        const totalFrameMs = frameMs.reduce((sum, value) => sum + value, 0);
        results.push({
          nodes: size,
          edges: size - 1,
          load_ms: round(loadMs),
          select_ms: round(selectMs),
          pan_zoom_frames: frameMs.length,
          pan_zoom_avg_fps: round(frameMs.length / (totalFrameMs / 1000), 1),
          pan_zoom_frame_ms_p95: stats(frameMs)?.p95 ?? null,
          pan_zoom_frame_ms_max: stats(frameMs)?.max ?? null,
        });
      }
      return {
        browser: browser.version(),
        executable: executablePath ?? "playwright default",
        viewport: "1440x900",
        results,
      };
    } finally {
      await browser.close();
    }
  });
}

async function measureLoad({
  durationSec = 3600,
  rate = 1,
  sampleSec = 30,
  out,
} = {}) {
  return await withServer(
    "load",
    async (server) => {
      await server.api.ensureOwner();
      const paths = [`perf-load-a-${process.pid}`, `perf-load-b-${process.pid}`];
      for (const hookPath of paths) {
        const id = await server.api.createWorkflow(webhookScriptWorkflow("Perf load", hookPath));
        await server.api.publish(id);
      }
      const URLs = paths.map((hookPath) => `${server.publicUrl}/hook/${hookPath}`);
      const payload = JSON.stringify({ name: "Ana", value: 2 });
      const samples = [];
      const latencies = [];
      let requests = 0;
      let errors = 0;
      let lastSampleAt = null;
      const startedAt = Date.now();
      const intervalMs = 1000 / rate;
      const nextSampleMs = sampleSec * 1000;
      let nextSample = 0;
      let nextRequestAt = now();
      const recordSample = (final) => {
        const memory = server.memory();
        const db = dbStats(server.dataDir);
        const sample = {
          at_s: round((Date.now() - startedAt) / 1000, 1),
          requests,
          errors,
          rss_kb: memory?.vm_rss_kb ?? null,
          hwm_kb: memory?.vm_hwm_kb ?? null,
          threads: memory?.threads ?? null,
          open_fds: fdCount(server.pid),
          db_bytes: db.total_bytes,
          db_wal_bytes: db.files["ironpipe.db-wal"],
          final,
        };
        samples.push(sample);
        lastSampleAt = now();
        if (out) {
          fs.mkdirSync(path.dirname(out), { recursive: true });
          fs.writeFileSync(
            out,
            JSON.stringify(
              { partial: !final, started_at: new Date(startedAt).toISOString(), samples },
              null,
              2,
            ),
          );
        }
        return sample;
      };

      recordSample(false);
      nextSample = nextSampleMs;
      let responseIndex = 0;
      while (Date.now() - startedAt < durationSec * 1000) {
        const waitMs = nextRequestAt - now();
        if (waitMs > 0) await delay(Math.min(waitMs, 100));
        if (now() < nextRequestAt) continue;
        nextRequestAt += intervalMs;
        const url = URLs[responseIndex % URLs.length];
        responseIndex += 1;
        const t0 = now();
        try {
          const response = await fetch(url, {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: payload,
            signal: AbortSignal.timeout(30_000),
          });
          const text = await response.text();
          latencies.push(now() - t0);
          requests += 1;
          if (response.status !== 200 || !text.includes('"Ana"')) {
            errors += 1;
          }
        } catch {
          errors += 1;
        }
        const elapsedMs = Date.now() - startedAt;
        if (elapsedMs >= nextSample) {
          recordSample(false);
          nextSample += nextSampleMs;
        }
        if (nextRequestAt < now() - intervalMs) {
          // Server is slower than the requested rate; do not burst to catch up.
          nextRequestAt = now();
        }
      }
      const finalSample = recordSample(true);
      const rssValues = samples.map((sample) => sample.rss_kb).filter((v) => v !== null);
      const fdValues = samples.map((sample) => sample.open_fds).filter((v) => v !== null);
      const latencySummary = stats(latencies);
      if (latencySummary) delete latencySummary.values_ms;
      const summary = {
        duration_s: round((Date.now() - startedAt) / 1000, 1),
        rate_per_s: rate,
        sample_interval_s: sampleSec,
        requests,
        errors,
        latency_ms: latencySummary,
        rss_kb: { first: rssValues[0], min: Math.min(...rssValues), max: Math.max(...rssValues), last: rssValues[rssValues.length - 1] },
        rss_mib: {
          first: round(rssValues[0] / 1024),
          min: round(Math.min(...rssValues) / 1024),
          max: round(Math.max(...rssValues) / 1024),
          last: round(rssValues[rssValues.length - 1] / 1024),
        },
        open_fds: { first: fdValues[0], min: Math.min(...fdValues), max: Math.max(...fdValues), last: fdValues[fdValues.length - 1] },
        db_bytes: { first: samples[0].db_bytes, last: finalSample.db_bytes },
        samples,
      };
      return summary;
    },
    { keep: Boolean(process.env.IRONPIPE_BENCH_KEEP) },
  );
}

async function measureAll(flags) {
  const results = {
    timestamp: new Date().toISOString(),
    host: `${os.platform()} ${os.release()} ${os.arch()}`,
    cpu: os.cpus()[0]?.model ?? "unknown",
    cpu_count: os.cpus().length,
    total_memory_mib: round(os.totalmem() / (1024 * 1024)),
  };
  results.bundle = measureBundle();
  results.startup = await measureStartup();
  results.idle = await measureIdle({ seconds: Number(flags.idle ?? 30) });
  results.webhook = await measureWebhook({ samples: Number(flags.samples ?? 20) });
  results.n8n = await measureN8n({ samples: Number(flags.samples ?? 20) });
  results.runs = await measureRunsPerSecond();
  results.large_items = await measureLargeItems();
  if (flags.canvas !== "false") {
    results.canvas = await measureCanvas();
  }
  return results;
}

async function main() {
  const { command, flags } = parseArgs(process.argv.slice(2));
  let result;
  if (command === "startup") result = await measureStartup();
  else if (command === "idle") result = await measureIdle({ seconds: Number(flags.seconds ?? 30) });
  else if (command === "webhook") result = await measureWebhook({ samples: Number(flags.samples ?? 20) });
  else if (command === "n8n") result = await measureN8n({ samples: Number(flags.samples ?? 20) });
  else if (command === "runs")
    result = await measureRunsPerSecond({
      sequential: Number(flags.sequential ?? 50),
      concurrentRuns: Number(flags.concurrent ?? 200),
      concurrency: Number(flags.concurrency ?? 20),
    });
  else if (command === "items")
    result = await measureLargeItems({
      sizes: (flags.sizes ?? "1000,10000").split(",").map(Number),
    });
  else if (command === "canvas")
    result = await measureCanvas({
      sizes: (flags.sizes ?? "100,250").split(",").map(Number),
    });
  else if (command === "bundle") result = measureBundle();
  else if (command === "load")
    result = await measureLoad({
      durationSec: Number(flags.duration ?? 3600),
      rate: Number(flags.rate ?? 1),
      sampleSec: Number(flags.sample ?? 30),
      out: flags.out,
    });
  else if (command === "all") result = await measureAll(flags);
  else throw new Error(`unknown command: ${command}`);

  const text = JSON.stringify(result, null, 2);
  if (flags.out) {
    fs.mkdirSync(path.dirname(flags.out), { recursive: true });
    fs.writeFileSync(flags.out, text);
  }
  console.log(text);
}

main().catch((error) => {
  console.error(error.stack ?? String(error));
  process.exitCode = 1;
});

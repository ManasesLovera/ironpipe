import { spawn, type ChildProcess } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(HERE, "../../..");
export const BINARY_PATH =
  process.env.IRONPIPE_BIN ?? path.join(REPO_ROOT, "target/release/ironpipe");
const TMP_ROOT =
  process.env.IRONPIPE_E2E_TMP ?? path.join(os.homedir(), ".cache/ironpipe-orch/e2e");

let serverSequence = 0;

export const DEFAULT_PASSWORD = "correct horse battery";
export const DEFAULT_TIMEZONE = "UTC";

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly body: unknown,
  ) {
    super(`${status} ${code}: ${message}`);
    this.name = "ApiError";
  }
}

export async function freePort(): Promise<number> {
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

export async function poll<T>(
  what: string,
  read: () => Promise<T> | T,
  done: (value: T) => boolean,
  { timeout = 10_000, interval = 50 }: { timeout?: number; interval?: number } = {},
): Promise<T> {
  const deadline = Date.now() + timeout;
  let last: T | undefined;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      last = await read();
      if (done(last)) return last;
    } catch (error) {
      lastError = error;
    }
    await delay(interval);
  }
  const suffix = lastError
    ? `\nlast error: ${lastError instanceof Error ? lastError.message : String(lastError)}`
    : `\nlast value: ${JSON.stringify(last)}`;
  throw new Error(`Timed out after ${timeout}ms waiting for ${what}.${suffix}`);
}

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

/** A small HTTP client that keeps the session cookie and sends an Origin header. */
export class ApiClient {
  private cookie: string | null = null;

  /** `origin` differs from `baseUrl` when the public URL is another address, such as Vite's. */
  constructor(
    readonly baseUrl: string,
    private readonly origin = baseUrl,
  ) {}

  sessionToken(): string | null {
    if (!this.cookie) return null;
    const match = /ironpipe_session=([^;]+)/.exec(this.cookie);
    return match ? match[1]! : null;
  }

  setSessionToken(token: string) {
    this.cookie = `ironpipe_session=${token}`;
  }

  async request<T = any>(
    route: string,
    options: { method?: string; body?: unknown; headers?: Record<string, string> } = {},
  ): Promise<T> {
    const method = options.method ?? (options.body === undefined ? "GET" : "POST");
    const headers: Record<string, string> = { ...options.headers };
    if (options.body !== undefined) headers["content-type"] = "application/json";
    if (this.cookie) headers.cookie = this.cookie;
    if (method !== "GET" && method !== "HEAD") headers.origin = this.origin;
    const response = await fetch(`${this.baseUrl}${route}`, {
      method,
      headers,
      body: options.body === undefined ? undefined : JSON.stringify(options.body),
      redirect: "manual",
    });
    const setCookies =
      typeof (response.headers as any).getSetCookie === "function"
        ? (response.headers as any).getSetCookie()
        : response.headers.get("set-cookie")
          ? [response.headers.get("set-cookie")!]
          : [];
    for (const raw of setCookies as string[]) {
      const first = raw.split(";")[0]!;
      if (first.startsWith("ironpipe_session=")) this.cookie = first;
    }
    const text = await response.text();
    let data: unknown = null;
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        data = text;
      }
    }
    if (!response.ok) {
      const error = (data as any)?.error;
      throw new ApiError(
        response.status,
        error?.code ?? "http_error",
        error?.message ?? text ?? response.statusText,
        data,
      );
    }
    return data as T;
  }

  async setupState() {
    return this.request<{ required: boolean; code_required: boolean }>("/api/setup");
  }

  async setup(
    password: string,
    timezone = DEFAULT_TIMEZONE,
    setupCode?: string,
    fullName = "E2E Owner",
    email = "owner@example.com",
  ) {
    return this.request("/api/setup", {
      method: "POST",
      body: {
        full_name: fullName,
        email,
        password,
        timezone,
        ...(setupCode ? { setup_code: setupCode } : {}),
      },
    });
  }

  async login(password: string) {
    return this.request("/api/login", { method: "POST", body: { password } });
  }

  async me() {
    return this.request("/api/me");
  }

  async ensureSetup(password: string, timezone = DEFAULT_TIMEZONE) {
    const state = await this.setupState();
    if (state.required) {
      await this.setup(password, timezone);
    } else if (!this.cookie) {
      await this.login(password);
    }
    return state;
  }

  async createWorkflow(draft: Json) {
    return this.request<any>("/api/workflows", { method: "POST", body: { draft } });
  }

  async workflow(id: string) {
    return this.request<any>(`/api/workflows/${id}`);
  }

  async saveWorkflow(id: string, revision: number, draft: Json) {
    return this.request<any>(`/api/workflows/${id}`, { method: "PUT", body: { revision, draft } });
  }

  async validateWorkflow(draft: Json) {
    return this.request<any>("/api/workflows/validate", { method: "POST", body: { draft } });
  }

  async publish(id: string, name: string, description = "") {
    return this.request<any>(`/api/workflows/${id}/publish`, {
      method: "POST",
      body: { name, description },
    });
  }

  async unpublish(id: string) {
    await this.request(`/api/workflows/${id}/unpublish`, { method: "POST", body: {} });
  }

  async versions(id: string) {
    return this.request<any[]>(`/api/workflows/${id}/versions`);
  }

  async restore(id: string, versionId: string) {
    return this.request<any>(`/api/workflows/${id}/versions/${versionId}/restore`, {
      method: "POST",
      body: {},
    });
  }

  async archiveWorkflow(id: string) {
    await this.request(`/api/workflows/${id}`, { method: "DELETE" });
  }

  async run(id: string, body: Record<string, unknown> = {}) {
    return this.request<{ run_id: string }>(`/api/workflows/${id}/run`, {
      method: "POST",
      body,
    });
  }

  async runDetail(id: string) {
    return this.request<any>(`/api/runs/${id}`);
  }

  async waitForRun(
    id: string,
    done: (run: any) => boolean,
    what = `run ${id}`,
    timeout = 10_000,
  ) {
    return await poll(what, () => this.runDetail(id), done, { timeout });
  }

  async waitForTerminalRun(id: string, timeout = 10_000) {
    return await this.waitForRun(
      id,
      (run) => !["queued", "running", "waiting"].includes(run.status),
      `run ${id} to finish`,
      timeout,
    );
  }

  async listRuns(query: Record<string, string | number | undefined> = {}) {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const suffix = params.size ? `?${params}` : "";
    return this.request<any>(`/api/runs${suffix}`);
  }

  async stepData(runId: string, nodeId: string) {
    return this.request<any>(`/api/runs/${runId}/steps/${encodeURIComponent(nodeId)}/data`);
  }

  async cancelRun(runId: string) {
    await this.request(`/api/runs/${runId}/cancel`, { method: "POST", body: {} });
  }

  async retryRun(runId: string, version: "original" | "current" = "original") {
    return this.request<{ run_id: string }>(`/api/runs/${runId}/retry`, {
      method: "POST",
      body: { version },
    });
  }

  async credentials() {
    return this.request<any[]>("/api/credentials");
  }

  async credentialTypes() {
    return this.request<any[]>("/api/credential-types");
  }

  async createCredential(name: string, type: string, data: Record<string, string>) {
    return this.request<any>("/api/credentials", { method: "POST", body: { name, type, data } });
  }

  async credentialsOfType(type: string) {
    return (await this.credentials()).filter((credential) => credential.type === type);
  }

  async variables() {
    return this.request<Record<string, string>>("/api/variables");
  }

  async saveVariables(variables: Record<string, string>) {
    return this.request("/api/variables", { method: "PUT", body: variables });
  }

  async settings() {
    return this.request<any>("/api/settings");
  }

  async saveSettings(settings: Record<string, unknown>) {
    return this.request<any>("/api/settings", { method: "PUT", body: settings });
  }

  async nodeTypes() {
    return this.request<any[]>("/api/node-types");
  }

  async listen(workflowId: string, triggerNode?: string) {
    return this.request<{ url: string; expires_at: string }>(
      `/api/workflows/${workflowId}/listen`,
      { method: "POST", body: triggerNode ? { trigger_node: triggerNode } : {} },
    );
  }

  async stopListen(workflowId: string) {
    await this.request(`/api/workflows/${workflowId}/listen`, { method: "DELETE" });
  }

  async previewSchedule(cron: string, timezone: string, count = 3) {
    return this.request<any>("/api/schedules/preview", {
      method: "POST",
      body: { cron, timezone, count },
    });
  }
}

export interface ServerOptions {
  /** Label used in the temporary directory and log file name. */
  group: string;
  /** Address to listen on. Defaults to 127.0.0.1, which does not require a setup code. */
  listenHost?: string;
  /** Extra environment variables for the server process. */
  env?: Record<string, string>;
  /** Public URL the server is started with. Defaults to its own address. */
  publicUrl?: string;
}

export class IronpipeServer {
  readonly workDir: string;
  readonly dataDir: string;
  readonly logPath: string;
  readonly port: number;
  readonly listenHost: string;
  readonly publicUrl: string;
  /** Where the server itself answers, whatever the public URL is. */
  readonly listenUrl: string;
  readonly api: ApiClient;
  private child: ChildProcess | null = null;
  private exit: Promise<void> | null = null;
  private logStream: fs.WriteStream | null = null;
  private readonly env: Record<string, string>;
  private readonly password: string;
  private setupDone = false;

  private constructor(options: ServerOptions, port: number) {
    const id = `${options.group}-${process.pid}-${Date.now()}-${++serverSequence}`;
    this.workDir = path.join(TMP_ROOT, id);
    this.dataDir = path.join(this.workDir, "data");
    this.logPath = path.join(this.workDir, "server.log");
    this.port = port;
    this.listenHost = options.listenHost ?? "127.0.0.1";
    this.listenUrl = `http://127.0.0.1:${port}`;
    this.publicUrl = options.publicUrl ?? this.listenUrl;
    this.api = new ApiClient(this.listenUrl, this.publicUrl);
    const baseEnv: Record<string, string> = {};
    for (const [key, value] of Object.entries(process.env)) {
      if (value === undefined) continue;
      if (key.startsWith("IRONPIPE_") || key === "RUST_LOG") continue;
      baseEnv[key] = value;
    }
    this.env = {
      ...baseEnv,
      IRONPIPE_LOG_LEVEL: "info",
      ...(options.env ?? {}),
    };
    this.password = DEFAULT_PASSWORD;
  }

  static async start(options: ServerOptions): Promise<IronpipeServer> {
    if (!fs.existsSync(BINARY_PATH)) {
      throw new Error(
        `The ironpipe binary is missing at ${BINARY_PATH}. Run \`just build\` or \`just e2e\` first.`,
      );
    }
    fs.mkdirSync(TMP_ROOT, { recursive: true });
    const port = await freePort();
    const server = new IronpipeServer(options, port);
    fs.mkdirSync(server.dataDir, { recursive: true });
    await server.spawnProcess();
    return server;
  }

  get baseUrl() {
    return this.publicUrl;
  }

  private args(): string[] {
    return [
      "serve",
      "--data-dir",
      this.dataDir,
      "--listen",
      `${this.listenHost}:${this.port}`,
      "--public-url",
      this.publicUrl,
    ];
  }

  private async spawnProcess() {
    if (this.child) throw new Error("server is already running");
    this.logStream = fs.createWriteStream(this.logPath, { flags: "a" });
    this.logStream.write(`\n=== starting ${new Date().toISOString()} ===\n`);
    const child = spawn(BINARY_PATH, this.args(), {
      cwd: this.workDir,
      env: this.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    this.child = child;
    const append = (chunk: Buffer) => {
      this.logStream?.write(chunk);
    };
    child.stdout?.on("data", append);
    child.stderr?.on("data", append);
    this.exit = new Promise((resolve) => {
      child.once("exit", (code, signal) => {
        this.logStream?.write(
          `\n=== exited ${new Date().toISOString()} code=${code} signal=${signal} ===\n`,
        );
        if (this.child === child) this.child = null;
        resolve();
      });
      child.once("error", (error) => {
        this.logStream?.write(`\n=== spawn error: ${error.message} ===\n`);
        if (this.child === child) this.child = null;
        resolve();
      });
    });
    await this.waitUntilHealthy();
  }

  private async waitUntilHealthy(timeout = 30_000) {
    const deadline = Date.now() + timeout;
    let lastError: unknown;
    while (Date.now() < deadline) {
      if (!this.child && this.exit) {
        throw new Error(`ironpipe exited during startup.\n${this.logTail()}`);
      }
      try {
        const response = await fetch(`${this.listenUrl}/healthz`);
        if (response.ok) return;
        lastError = new Error(`healthz returned ${response.status}`);
      } catch (error) {
        lastError = error;
      }
      await delay(25);
    }
    throw new Error(
      `ironpipe did not become healthy within ${timeout}ms: ${String(lastError)}\n${this.logTail()}`,
    );
  }

  logText(): string {
    try {
      return fs.readFileSync(this.logPath, "utf8");
    } catch {
      return "";
    }
  }

  logTail(lines = 80): string {
    return this.logText().split("\n").slice(-lines).join("\n");
  }

  setupCode(): string | null {
    const match = /Setup code:\s*([0-9a-fA-F]+)/.exec(this.logText());
    return match ? match[1]! : null;
  }

  async loginAsOwner(password = this.password) {
    this.setupDone = true;
    await this.api.login(password);
  }

  /** Sets up the owner account on first use, or signs in when already set up. */
  async ensureSetup(password = this.password) {
    if (this.setupDone) return;
    const state = await this.api.setupState();
    if (state.required) {
      let code: string | undefined;
      if (state.code_required) {
        await poll("setup code in server log", () => this.setupCode(), (value) => Boolean(value), {
          timeout: 5_000,
        });
        code = this.setupCode() ?? undefined;
      }
      await this.api.setup(password, DEFAULT_TIMEZONE, code);
    } else {
      await this.api.login(password);
    }
    this.setupDone = true;
  }

  async stop(signal: NodeJS.Signals = "SIGTERM") {
    const child = this.child;
    if (!child) {
      await this.exit;
      this.closeLog();
      return;
    }
    const exited = this.exit;
    child.kill(signal);
    await Promise.race([exited, delay(3_000).then(() => undefined)]);
    if (this.child === child) {
      child.kill("SIGKILL");
      await Promise.race([exited, delay(2_000).then(() => undefined)]);
    }
    await exited;
    this.child = null;
    this.closeLog();
  }

  async kill() {
    await this.stop("SIGKILL");
  }

  async restart() {
    if (this.child) throw new Error("server is still running");
    await this.spawnProcess();
  }

  private closeLog() {
    this.logStream?.end();
    this.logStream = null;
  }

  async cleanup() {
    await this.stop("SIGKILL");
    fs.rmSync(this.workDir, { recursive: true, force: true });
  }
}

/** Copies the server log next to a failed test's artifacts. */
export function attachServerLog(server: IronpipeServer, outputDir: string, label = "server") {
  try {
    fs.mkdirSync(outputDir, { recursive: true });
    const destination = path.join(outputDir, `${label}.log`);
    fs.copyFileSync(server.logPath, destination);
    return destination;
  } catch {
    return null;
  }
}

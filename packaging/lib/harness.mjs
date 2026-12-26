// Shared helpers for the packaging smoke tests.

import net from "node:net";
import { setTimeout as delay } from "node:timers/promises";

export const PASSWORD = "correct horse battery";

export function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        server.close(() => reject(new Error("could not find a free port")));
        return;
      }
      const { port } = address;
      server.close((error) => (error ? reject(error) : resolve(port)));
    });
  });
}

export async function poll(what, read, done, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    try {
      last = await read();
      if (done(last)) return last;
    } catch (error) {
      last = error;
    }
    await delay(100);
  }
  const detail = last instanceof Error ? last.message : JSON.stringify(last);
  throw new Error(`timed out waiting for ${what}: ${detail}`);
}

/** Minimal HTTP client that keeps the session cookie and sends an Origin header. */
export class Api {
  constructor(baseUrl) {
    this.baseUrl = baseUrl;
    this.cookie = null;
  }

  async request(route, { method, body } = {}) {
    const verb = method ?? (body === undefined ? "GET" : "POST");
    const headers = { origin: this.baseUrl };
    if (this.cookie) headers.cookie = this.cookie;
    if (body !== undefined) headers["content-type"] = "application/json";
    const response = await fetch(`${this.baseUrl}${route}`, {
      method: verb,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const setCookie = response.headers.getSetCookie?.() ?? [];
    for (const raw of setCookie) {
      const first = raw.split(";")[0];
      if (first.startsWith("ironpipe_session=")) this.cookie = first;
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
      const error = data?.error;
      throw new Error(
        `${verb} ${route} -> ${response.status} ${error?.code ?? ""}: ${error?.message ?? text}`,
      );
    }
    return data;
  }
}

export async function waitHealthy(baseUrl, what = baseUrl) {
  return poll(
    `health of ${what}`,
    async () => {
      const response = await fetch(`${baseUrl}/healthz`);
      return response.ok ? await response.json() : null;
    },
    (value) => value?.status === "ok",
  );
}

export async function completeSetup(api, setupCode) {
  const before = await api.request("/api/setup");
  if (!before.required) throw new Error("expected a fresh server to require setup");
  await api.request("/api/setup", {
    method: "POST",
    body: {
      full_name: "Smoke Owner",
      email: "smoke@example.com",
      password: PASSWORD,
      timezone: "UTC",
      ...(setupCode ? { setup_code: setupCode } : {}),
    },
  });
  return api.request("/api/me");
}

export async function createAndRunHello(api, hello, name) {
  const created = await api.request("/api/workflows", { method: "POST", body: { draft: hello } });
  const { run_id: runId } = await api.request(`/api/workflows/${created.id}/run`, {
    method: "POST",
    body: { trigger_node: "start", input: [{ json: { name } }] },
  });
  const run = await poll(
    `run ${runId}`,
    () => api.request(`/api/runs/${runId}`),
    (detail) => detail.status === "success" || detail.status === "failed",
  );
  if (run.status !== "success") throw new Error(`run failed: ${JSON.stringify(run)}`);
  const data = await api.request(`/api/runs/${runId}/steps/greet/data`);
  const greeting = data.output?.main?.[0]?.json?.greeting;
  if (greeting !== `Hello, ${name}!`) {
    throw new Error(`unexpected run output: ${JSON.stringify(data)}`);
  }
  return { workflowId: created.id, runId };
}

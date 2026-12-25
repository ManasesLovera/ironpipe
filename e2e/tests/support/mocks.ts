import http from "node:http";
import net from "node:net";

export interface RecordedRequest {
  method: string;
  path: string;
  url: string;
  headers: http.IncomingHttpHeaders;
  bodyText: string;
  body: any;
  at: number;
}

export interface MockResponse {
  status?: number;
  headers?: Record<string, string>;
  body?: unknown;
  raw?: string | Buffer;
}

export type MockHandler = (
  request: RecordedRequest,
  context: { requestCount: number; raw: http.IncomingMessage },
) => Promise<MockResponse | undefined> | MockResponse | undefined;

export class MockServer {
  readonly requests: RecordedRequest[] = [];
  private server: http.Server | null = null;
  private counters = new Map<string, number>();
  url = "";

  constructor(private readonly handler: MockHandler) {}

  async start(): Promise<this> {
    const server = http.createServer(async (req, res) => {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(Buffer.from(chunk));
      const bodyText = Buffer.concat(chunks).toString("utf8");
      let body: any = undefined;
      if (bodyText) {
        try {
          body = JSON.parse(bodyText);
        } catch {
          body = bodyText;
        }
      }
      const url = new URL(req.url ?? "/", "http://127.0.0.1");
      const record: RecordedRequest = {
        method: req.method ?? "GET",
        path: url.pathname,
        url: req.url ?? "/",
        headers: req.headers,
        bodyText,
        body,
        at: Date.now(),
      };
      this.requests.push(record);
      const key = `${record.method} ${record.path}`;
      const requestCount = (this.counters.get(key) ?? 0) + 1;
      this.counters.set(key, requestCount);
      try {
        const response = (await this.handler(record, { requestCount, raw: req })) ?? {
          status: 404,
          body: { error: "not found" },
        };
        if (res.writableEnded || res.destroyed) return;
        const status = response.status ?? 200;
        const headers: Record<string, string> = { ...(response.headers ?? {}) };
        let payload: Buffer;
        if (response.raw !== undefined) {
          payload = Buffer.isBuffer(response.raw) ? response.raw : Buffer.from(response.raw);
        } else if (typeof response.body === "string") {
          payload = Buffer.from(response.body);
          headers["content-type"] ??= "text/plain; charset=utf-8";
        } else {
          payload = Buffer.from(JSON.stringify(response.body ?? null));
          headers["content-type"] ??= "application/json";
        }
        headers["content-length"] = String(payload.length);
        res.writeHead(status, headers);
        res.end(payload);
      } catch (error) {
        if (!res.writableEnded && !res.destroyed) {
          res.writeHead(500, { "content-type": "application/json" });
          res.end(JSON.stringify({ error: String(error) }));
        }
      }
    });
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => resolve());
    });
    this.server = server;
    const address = server.address();
    if (!address || typeof address === "string") throw new Error("mock server has no port");
    this.url = `http://127.0.0.1:${address.port}`;
    return this;
  }

  async close() {
    const server = this.server;
    this.server = null;
    if (!server) return;
    await new Promise<void>((resolve) => {
      server.close(() => resolve());
      server.closeAllConnections?.();
    });
  }

  requestsTo(path: string, method?: string) {
    return this.requests.filter(
      (request) => request.path === path && (!method || request.method === method),
    );
  }

  async waitForRequest(
    path: string,
    predicate: (request: RecordedRequest) => boolean = () => true,
    timeout = 10_000,
  ): Promise<RecordedRequest> {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      const found = this.requests.find((request) => request.path === path && predicate(request));
      if (found) return found;
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    throw new Error(
      `Timed out waiting for ${path}. Seen: ${JSON.stringify(this.requests.map((r) => `${r.method} ${r.path}`))}`,
    );
  }
}

export async function startMock(handler: MockHandler): Promise<MockServer> {
  return await new MockServer(handler).start();
}

/** Local HTTP API used by HTTP steps, notifications, and recovery tests. */
export async function startHttpMock(): Promise<MockServer> {
  const mock = await startMock((request, { raw }): MockResponse | Promise<MockResponse | undefined> | undefined => {
    const url = new URL(request.url, "http://127.0.0.1");
    if (request.path === "/echo") {
      return {
        status: 200,
        body: {
          method: request.method,
          path: request.path,
          query: Object.fromEntries(url.searchParams),
          headers: request.headers,
          body: request.body ?? null,
        },
      };
    }
    if (request.path === "/json") {
      return { status: 200, body: { ok: true, message: "hello from mock", body: request.body ?? null } };
    }
    if (request.path === "/text") {
      return { status: 200, headers: { "content-type": "text/plain" }, body: "plain text reply" };
    }
    if (request.path === "/fail") {
      return {
        status: 503,
        body: { error: { message: "mock service is down" } },
      };
    }
    if (request.path === "/flaky") {
      const failures = Number(url.searchParams.get("fail") ?? "1");
      if (requestCount(request.path, mock) <= failures) {
        return { status: 502, body: { error: "temporary failure" } };
      }
      return { status: 200, body: { ok: true, attempt: requestCount(request.path, mock) } };
    }
    if (request.path === "/status") {
      const status = Number(url.searchParams.get("code") ?? "200");
      return { status, body: { status } };
    }
    if (request.path === "/slow") {
      const ms = Number(url.searchParams.get("ms") ?? "5000");
      return new Promise((resolve) => {
        let settled = false;
        const finish = (response: MockResponse | undefined) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          resolve(response);
        };
        const timer = setTimeout(() => {
          finish({ status: 200, body: { ok: true, slow: true } });
        }, ms);
        raw.once("close", () => finish(undefined));
      });
    }
    if (request.path === "/notify") {
      return {
        status: 200,
        body: { received: true, resume_url: request.body?.resume_url ?? null },
      };
    }
    if (request.path === "/redirect") {
      const to = url.searchParams.get("to") ?? "/json";
      return { status: 302, headers: { location: to }, raw: "" };
    }
    return undefined;
  });
  return mock;
}

function requestCount(path: string, mock: MockServer) {
  return mock.requestsTo(path).length;
}

export interface AiMockOptions {
  reply?: string;
  jsonReply?: string;
  models?: string[];
  /** When set, returns this status for the next N completion requests. */
  failures?: number;
}

export class AiMock extends MockServer {
  constructor(private readonly options: AiMockOptions = {}) {
    super((request) => {
      if (request.path.endsWith("/models") && request.method === "GET") {
        return {
          status: 200,
          body: {
            object: "list",
            data: (this.options.models ?? ["mock-model", "mock-model-mini"]).map((id) => ({
              id,
              object: "model",
            })),
          },
        };
      }
      if (request.path.endsWith("/chat/completions") && request.method === "POST") {
        const failures = this.options.failures ?? 0;
        const attempts = this.requestsTo(request.path, "POST").length;
        if (attempts <= failures) {
          return {
            status: 500,
            body: { error: { message: "mock provider failure", type: "server_error" } },
          };
        }
        const wantsSchema =
          Boolean(request.body?.response_format) ||
          String(request.body?.messages?.at(-1)?.content ?? "").includes("JSON Schema");
        let content: string;
        if (wantsSchema) {
          content =
            this.options.jsonReply ??
            JSON.stringify({ summary: "mock summary", urgent: false, items: ["a", "b"] });
        } else {
          const lastUser = [...(request.body?.messages ?? [])]
            .reverse()
            .find((message: any) => message.role === "user");
          content =
            this.options.reply ??
            `Mock reply to: ${String(lastUser?.content ?? "nothing").slice(0, 80)}`;
        }
        return {
          status: 200,
          headers: { "content-type": "application/json" },
          body: {
            id: `chatcmpl-${Date.now()}`,
            object: "chat.completion",
            created: Math.floor(Date.now() / 1000),
            model: request.body?.model ?? "mock-model",
            choices: [
              {
                index: 0,
                message: { role: "assistant", content },
                finish_reason: "stop",
              },
            ],
            usage: { prompt_tokens: 5, completion_tokens: 7, total_tokens: 12 },
          },
        };
      }
      return undefined;
    });
  }
}

export async function startAiMock(options: AiMockOptions = {}): Promise<AiMock> {
  const mock = new AiMock(options);
  await mock.start();
  return mock;
}

export interface TelegramMockOptions {
  token?: string;
  botId?: number;
  username?: string;
}

/** Local Telegram Bot API mock with controllable getUpdates and recorded sendMessage. */
export class TelegramMock extends MockServer {
  private updates: any[] = [];
  private nextUpdateId = 1;
  private waiters: (() => void)[] = [];

  constructor(readonly options: TelegramMockOptions = {}) {
    super((request) => {
      const method = request.path.split("/").pop() ?? "";
      if (method === "getMe") {
        return {
          status: 200,
          body: {
            ok: true,
            result: {
              id: this.options.botId ?? 123456,
              is_bot: true,
              first_name: "Ironpipe Test",
              username: this.options.username ?? "ironpipe_test_bot",
              can_join_groups: false,
              can_read_all_group_messages: false,
              supports_inline_queries: false,
            },
          },
        };
      }
      if (method === "getUpdates") {
        const offset = Number(request.body?.offset ?? 0);
        this.updates = this.updates.filter((update) => update.update_id >= offset);
        return { status: 200, body: { ok: true, result: [...this.updates] } };
      }
      if (method === "sendMessage") {
        return {
          status: 200,
          body: {
            ok: true,
            result: {
              message_id: this.requestsTo(request.path, "POST").length,
              date: Math.floor(Date.now() / 1000),
              chat: { id: Number(request.body?.chat_id ?? 0), type: "private" },
              text: request.body?.text ?? "",
            },
          },
        };
      }
      if (method === "deleteWebhook") {
        return { status: 200, body: { ok: true, result: true } };
      }
      return { status: 404, body: { ok: false, error_code: 404, description: "Not Found" } };
    });
  }

  get token(): string {
    return this.options.token ?? "123456:TEST_TOKEN_abc123";
  }

  pushTextMessage(text: string, chatId = 4242, fromId = 4242) {
    const update = {
      update_id: this.nextUpdateId++,
      message: {
        message_id: 100 + this.nextUpdateId,
        from: { id: fromId, is_bot: false, first_name: "Visitor", username: "visitor" },
        chat: { id: chatId, type: "private", first_name: "Visitor" },
        date: Math.floor(Date.now() / 1000),
        text,
      },
    };
    this.updates.push(update);
    const waiters = this.waiters;
    this.waiters = [];
    for (const wake of waiters) wake();
    return update;
  }

  sentMessages() {
    return this.requests
      .filter((request) => request.method === "POST" && request.path.endsWith("/sendMessage"))
      .map((request) => request.body);
  }

  getUpdatesRequests() {
    return this.requests.filter(
      (request) => request.method === "POST" && request.path.endsWith("/getUpdates"),
    );
  }
}

export async function startTelegramMock(options: TelegramMockOptions = {}): Promise<TelegramMock> {
  const mock = new TelegramMock(options);
  await mock.start();
  return mock;
}

/** Gets a free port (also re-exported from server.ts for convenience). */
export async function freePort(): Promise<number> {
  return await new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        server.close();
        reject(new Error("no port"));
        return;
      }
      const port = address.port;
      server.close(() => resolve(port));
    });
  });
}

import { connectionLost, sessionExpired } from "@/lib/status";

import type { ErrorBody, Issue } from "./types";

/** A failed request. `status` is 0 when the server could not be reached. */
export class ApiError extends Error {
  override name = "ApiError";
  readonly status: number;
  readonly code: string;
  readonly runId: string | null;
  readonly issues: Issue[];

  constructor(status: number, body: ErrorBody["error"]) {
    super(body.message);
    this.status = status;
    this.code = body.code;
    this.runId = body.run_id;
    this.issues = body.issues;
  }
}

export interface RequestOptions {
  method?: "GET" | "POST" | "PUT" | "DELETE";
  body?: unknown;
  query?: object;
  signal?: AbortSignal;
  /** For sign-in and setup, where 401 means wrong input, not a lost session. */
  anonymous?: boolean;
}

function failure(status: number, code: string, message: string) {
  return new ApiError(status, { code, message, run_id: null, issues: [] });
}

const unreachable = () =>
  failure(0, "network_error", "The server can't be reached. Check your connection and try again.");

function isErrorBody(value: unknown): value is ErrorBody {
  const error = (value as Partial<ErrorBody> | null)?.error;
  return typeof error?.code === "string" && typeof error.message === "string";
}

function withQuery(path: string, query: object = {}) {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined && value !== "") params.set(key, String(value));
  }
  return params.size ? `${path}?${params}` : path;
}

/** Sends a same-origin JSON request and returns the parsed body. */
export async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const { method = "GET", body, query, signal, anonymous } = options;
  let response: Response;
  let text: string;
  try {
    response = await fetch(withQuery(path, query), {
      method,
      signal,
      headers: body === undefined ? undefined : { "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    text = await response.text();
  } catch (error) {
    if (signal?.aborted) throw error;
    connectionLost.set(true);
    throw unreachable();
  }

  let data: unknown;
  try {
    data = text ? JSON.parse(text) : undefined;
  } catch {
    data = null;
  }

  // A gateway error without our error shape comes from a proxy in front of a stopped server.
  if ([502, 503, 504].includes(response.status) && !isErrorBody(data)) {
    connectionLost.set(true);
    throw unreachable();
  }
  connectionLost.set(false);

  if (!response.ok) {
    if (response.status === 401 && !anonymous) sessionExpired.set(true);
    throw isErrorBody(data)
      ? new ApiError(response.status, { ...data.error, run_id: data.error.run_id ?? null, issues: data.error.issues ?? [] })
      : failure(response.status, "unexpected_response", `The server returned ${response.status}. Try again.`);
  }
  if (data === null && text !== "null") {
    throw failure(response.status, "unexpected_response", "The server sent a reply that could not be read.");
  }
  return data as T;
}

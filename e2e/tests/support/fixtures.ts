import { test as base, expect, type APIRequestContext, type BrowserContext, type Page } from "@playwright/test";

import { AiMock, MockServer, TelegramMock, startAiMock, startHttpMock, startTelegramMock } from "./mocks";
import {
  DEFAULT_PASSWORD,
  IronpipeServer,
  attachServerLog,
} from "./server";

type Fixtures = {
  /** A fresh, initialized server (owner created, API signed in), isolated per test. */
  server: IronpipeServer;
  /** A fresh server before setup has run. */
  blankServer: IronpipeServer;
  /** A fresh server bound to 0.0.0.0, which requires the setup code. */
  codeServer: IronpipeServer;
  httpMock: MockServer;
  aiMock: AiMock;
  telegramMock: TelegramMock;
  /** A fresh server whose Telegram Bot API base points at the local mock. */
  telegramServer: IronpipeServer;
  /** Signs the page's browser context in as the owner using the server's API session. */
  signIn: (page: Page) => Promise<void>;
};

async function withFailureLog(server: IronpipeServer, testInfo: any, body: () => Promise<void>) {
  await body();
  if (testInfo.status !== testInfo.expectedStatus) {
    const destination = attachServerLog(server, testInfo.outputDir, "server");
    if (destination) {
      await testInfo.attach("server-log", { path: destination, contentType: "text/plain" });
    }
  }
}

export const test = base.extend<Fixtures>({
  server: async ({}, use, testInfo) => {
    const server = await IronpipeServer.start({ group: "suite" });
    try {
      await server.ensureSetup();
      await withFailureLog(server, testInfo, async () => {
        await use(server);
      });
    } finally {
      await server.cleanup();
    }
  },

  blankServer: async ({}, use, testInfo) => {
    const server = await IronpipeServer.start({ group: "blank" });
    try {
      await withFailureLog(server, testInfo, async () => {
        await use(server);
      });
    } finally {
      await server.cleanup();
    }
  },

  codeServer: async ({}, use, testInfo) => {
    const server = await IronpipeServer.start({ group: "code", listenHost: "0.0.0.0" });
    try {
      await withFailureLog(server, testInfo, async () => {
        await use(server);
      });
    } finally {
      await server.cleanup();
    }
  },

  httpMock: async ({}, use) => {
    const mock = await startHttpMock();
    try {
      await use(mock);
    } finally {
      await mock.close();
    }
  },

  aiMock: async ({}, use) => {
    const mock = await startAiMock();
    try {
      await use(mock);
    } finally {
      await mock.close();
    }
  },

  telegramMock: async ({}, use) => {
    const mock = await startTelegramMock();
    try {
      await use(mock);
    } finally {
      await mock.close();
    }
  },

  telegramServer: async ({ telegramMock }, use, testInfo) => {
    const server = await IronpipeServer.start({
      group: "telegram",
      env: { IRONPIPE_TELEGRAM_API_BASE: telegramMock.url },
    });
    try {
      await server.ensureSetup();
      await withFailureLog(server, testInfo, async () => {
        await use(server);
      });
    } finally {
      await server.cleanup();
    }
  },

  signIn: async ({ server }, use) => {
    await use(async (page: Page) => {
      const token = server.api.sessionToken();
      if (!token) {
        await server.loginAsOwner();
      }
      const value = server.api.sessionToken();
      if (!value) throw new Error("no session cookie after signing in");
      await page.context().addCookies([
        { name: "ironpipe_session", value, url: server.baseUrl },
      ]);
    });
  },
});

/** Sets the session cookie on a context without navigating. */
export async function signInContext(
  context: BrowserContext,
  server: IronpipeServer,
  password = DEFAULT_PASSWORD,
) {
  const token = server.api.sessionToken();
  if (!token) await server.loginAsOwner(password);
  const value = server.api.sessionToken();
  if (!value) throw new Error("no session cookie after login");
  await context.addCookies([{ name: "ironpipe_session", value, url: server.baseUrl }]);
}

export { expect };

/** Helper to get a run's step by node ID. */
export function stepOf(run: any, nodeId: string) {
  const step = run.steps.find((candidate: any) => candidate.node_id === nodeId);
  if (!step) throw new Error(`step ${nodeId} not found in run ${run.id}: ${JSON.stringify(run.steps?.map((s: any) => s.node_id))}`);
  return step;
}

/** Reads the first item JSON of a step's output port. */
export async function outputItem(api: any, runId: string, nodeId: string, port = "main") {
  const data = await api.stepData(runId, nodeId);
  const items = data.output?.[port];
  if (!items || items.length === 0) {
    throw new Error(`no items on ${port} of ${nodeId}: ${JSON.stringify(data.output)}`);
  }
  return items[0].json;
}

/** Waits for a page heading with the given name. */
export async function expectHeading(page: Page, name: string | RegExp) {
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
}

export type { APIRequestContext };

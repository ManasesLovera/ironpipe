import { spawn } from "node:child_process";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

import { REPO_ROOT, poll } from "./server";

export interface ViteServer {
  url: string;
  log: () => string;
  stop: () => Promise<void>;
}

/** Starts the editor's dev server as `just dev` does, proxying to `serverUrl`. */
export async function startVite(port: number, serverUrl: string): Promise<ViteServer> {
  // Vite runs as a single process, so stopping it, or interrupting the test run, leaves nothing
  // behind. `bun run dev` would put a wrapper process in between.
  // Vite allows one dev server per project. The bypass lets this run next to `just dev`.
  const args = ["--bun", "node_modules/vite/bin/vite.js", "--port", String(port), "--bypass-lock"];
  const child = spawn("bun", args, {
    cwd: path.join(REPO_ROOT, "web"),
    env: { ...process.env, IRONPIPE_DEV_SERVER: serverUrl },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let output = "";
  const append = (chunk: Buffer) => {
    output += chunk.toString();
  };
  child.stdout.on("data", append);
  child.stderr.on("data", append);
  let exited = false;
  const closed = new Promise<void>((resolve) => {
    const done = () => {
      exited = true;
      resolve();
    };
    child.once("close", done);
    child.once("error", (error) => {
      output += `spawn error: ${error.message}\n`;
      done();
    });
  });

  const stop = async () => {
    child.kill("SIGTERM");
    await Promise.race([closed, delay(3_000, undefined, { ref: false })]);
    child.kill("SIGKILL");
    await closed;
  };

  const url = `http://localhost:${port}`;
  try {
    await poll(
      "the Vite dev server",
      async () => exited || (await fetch(url, { signal: AbortSignal.timeout(5_000) })).ok,
      Boolean,
      { timeout: 30_000 },
    );
    if (exited) throw new Error("Vite exited during startup.");
  } catch (error) {
    await stop();
    throw new Error(`${error instanceof Error ? error.message : String(error)}\n${output}`);
  }
  return { url, log: () => output, stop };
}

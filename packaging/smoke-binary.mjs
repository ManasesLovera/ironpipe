#!/usr/bin/env node
// Tests a built Linux binary: start from nothing, complete setup, run a
// workflow, and optionally upgrade a data directory created by an earlier build.
//
// Usage:
//   node packaging/smoke-binary.mjs --binary target/release/ironpipe
//   node packaging/smoke-binary.mjs --binary target/release/ironpipe \
//       --upgrade-from /path/to/earlier/ironpipe

import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import {
  Api,
  completeSetup,
  createAndRunHello,
  freePort,
  PASSWORD,
  poll,
  waitHealthy,
} from "./lib/harness.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function parseArgs(argv) {
  const args = { binary: null, upgradeFrom: null, workdir: null };
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] === "--binary") args.binary = path.resolve(argv[++index]);
    else if (argv[index] === "--upgrade-from") args.upgradeFrom = path.resolve(argv[++index]);
    else if (argv[index] === "--workdir") args.workdir = path.resolve(argv[++index]);
    else throw new Error(`unknown argument: ${argv[index]}`);
  }
  if (!args.binary) throw new Error("--binary PATH is required");
  return args;
}

async function startServer(binary, dataDir, port, log) {
  const baseUrl = `http://127.0.0.1:${port}`;
  const child = spawn(
    binary,
    [
      "serve",
      "--data-dir", dataDir,
      "--listen", `127.0.0.1:${port}`,
      "--public-url", baseUrl,
    ],
    { stdio: ["ignore", "pipe", "pipe"] },
  );
  let output = "";
  const capture = (chunk) => {
    output += chunk.toString();
    if (output.length > 1_000_000) output = output.slice(-500_000);
  };
  child.stdout.on("data", capture);
  child.stderr.on("data", capture);
  let exited = null;
  child.on("exit", (code, signal) => {
    exited = { code, signal };
  });
  try {
    await waitHealthy(baseUrl, `${path.basename(binary)} on ${baseUrl}`);
  } catch (error) {
    child.kill("SIGKILL");
    throw new Error(`${error.message}\nserver output:\n${output}`);
  }
  return {
    baseUrl,
    child,
    output: () => output,
    exited: () => exited,
    async stop() {
      if (exited) return exited;
      child.kill("SIGTERM");
      await poll("server exit", () => exited, (value) => value !== null, 10_000);
      return exited;
    },
  };
}

function checkNoEditorWarning(html) {
  if (!/<div id="root"/.test(html) || html.includes("has not been built")) {
    throw new Error("embedded editor is missing from the binary");
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (!fs.existsSync(args.binary)) throw new Error(`binary not found: ${args.binary}`);
  if (args.upgradeFrom && !fs.existsSync(args.upgradeFrom)) {
    throw new Error(`upgrade binary not found: ${args.upgradeFrom}`);
  }
  const workdir = args.workdir ?? fs.mkdtempSync(path.join(os.tmpdir(), "ironpipe-smoke-"));
  fs.mkdirSync(workdir, { recursive: true });
  const dataDir = path.join(workdir, "data");
  const hello = JSON.parse(fs.readFileSync(path.join(ROOT, "examples/hello.json"), "utf8"));

  let current = null;
  try {
    // Create the database with the earlier build when one is given, otherwise
    // with the binary under test.
    const creator = args.upgradeFrom ?? args.binary;
    const creatorPort = await freePort();
    current = await startServer(creator, dataDir, creatorPort);
    const creatorApi = new Api(current.baseUrl);
    const html = await fetch(`${current.baseUrl}/`).then((response) => response.text());
    checkNoEditorWarning(html);
    await completeSetup(creatorApi);
    const firstRun = await createAndRunHello(creatorApi, hello, "Ada");
    const stopCreator = await current.stop();
    current = null;
    if (args.upgradeFrom && stopCreator.code !== 0) {
      throw new Error(`creator exited with ${JSON.stringify(stopCreator)}`);
    }
    console.log(
      `ok ${args.upgradeFrom ? "earlier build" : "binary"} started from nothing, completed setup, and ran a workflow`,
    );

    if (args.upgradeFrom) {
      const port = await freePort();
      current = await startServer(args.binary, dataDir, port);
      const api = new Api(current.baseUrl);
      const setupState = await api.request("/api/setup");
      if (setupState.required) throw new Error("setup was required again after upgrading");
      await api.request("/api/login", { method: "POST", body: { password: PASSWORD } });
      await api.request("/api/me");
      const workflow = await api.request(`/api/workflows/${firstRun.workflowId}`);
      if (workflow.id !== firstRun.workflowId) {
        throw new Error("workflow created by the earlier build is missing after upgrade");
      }
      const oldRun = await api.request(`/api/runs/${firstRun.runId}`);
      if (oldRun.status !== "success") throw new Error("earlier run history is missing after upgrade");
      await createAndRunHello(api, hello, "Grace");
      const dataFiles = fs.readdirSync(dataDir);
      if (!dataFiles.includes("ironpipe.db") || !dataFiles.includes("key")) {
        throw new Error(`data directory is missing database or key: ${dataFiles.join(", ")}`);
      }
      const backups = fs.existsSync(path.join(dataDir, "backups"))
        ? fs.readdirSync(path.join(dataDir, "backups"))
        : [];
      console.log(
        `ok upgraded data created by the earlier build (pre-migration backups: ${backups.length === 0 ? "none pending" : backups.join(", ")})`,
      );
      const stopped = await current.stop();
      current = null;
      if (stopped.code !== 0) throw new Error(`server exited with ${JSON.stringify(stopped)}`);
    }

    console.log(`binary smoke test passed for ${args.binary}`);
  } finally {
    if (current) {
      try {
        await current.stop();
      } catch {
        current.child.kill("SIGKILL");
      }
    }
    if (!args.workdir) fs.rmSync(workdir, { recursive: true, force: true });
  }
}

main().catch((error) => {
  console.error(`binary smoke test failed: ${error.message}`);
  process.exitCode = 1;
});

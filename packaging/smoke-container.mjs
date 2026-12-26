#!/usr/bin/env node
// Tests the built container image: start from nothing, complete setup, create
// and run a workflow, then replace the container and check the data survives.
//
// Usage: node packaging/smoke-container.mjs --image ironpipe:test

import { spawnSync } from "node:child_process";
import fs from "node:fs";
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
  let image = "ironpipe:test";
  for (let index = 0; index < argv.length; index += 1) {
    if (argv[index] === "--image") image = argv[++index];
    else throw new Error(`unknown argument: ${argv[index]}`);
  }
  return { image };
}

function dockerResult(...args) {
  const result = spawnSync("docker", args, { encoding: "utf8" });
  if (result.status !== 0) {
    throw new Error(`docker ${args.join(" ")} failed: ${result.stderr.trim()}`);
  }
  return { stdout: result.stdout.trim(), stderr: result.stderr.trim() };
}

function docker(...args) {
  return dockerResult(...args).stdout;
}

function setupCode(container) {
  const { stdout, stderr } = dockerResult("logs", container);
  const logs = `${stdout}\n${stderr}`;
  const match = /Setup code: ([0-9a-f]+)/.exec(logs);
  if (!match) throw new Error(`no setup code in logs of ${container}:\n${logs}`);
  return match[1];
}

async function startContainer({ name, image, volume, port }) {
  docker(
    "run", "-d", "--name", name,
    "-p", `127.0.0.1:${port}:7878`,
    "-e", `IRONPIPE_PUBLIC_URL=http://127.0.0.1:${port}`,
    "-v", `${volume}:/var/lib/ironpipe`,
    image,
  );
  const baseUrl = `http://127.0.0.1:${port}`;
  await waitHealthy(baseUrl, name);
  return baseUrl;
}

async function main() {
  const { image } = parseArgs(process.argv.slice(2));
  const suffix = `${process.pid}`;
  const volume = `ironpipe-smoke-${suffix}`;
  const first = `ironpipe-smoke-${suffix}-a`;
  const second = `ironpipe-smoke-${suffix}-b`;
  const hello = JSON.parse(fs.readFileSync(path.join(ROOT, "examples/hello.json"), "utf8"));

  const cleanup = () => {
    for (const name of [first, second]) {
      try {
        docker("rm", "-f", name);
      } catch {
        // Already gone.
      }
    }
    try {
      docker("volume", "rm", "-f", volume);
    } catch {
      // Already gone.
    }
  };

  try {
    docker("volume", "create", volume);

    // Image metadata: non-root user, health check, declared data volume.
    const config = JSON.parse(docker("image", "inspect", image))[0].Config;
    if (!config.User || config.User === "root" || config.User === "0") {
      throw new Error(`image runs as ${config.User || "root"}, expected a non-root user`);
    }
    if (!config.Healthcheck?.Test?.length) throw new Error("image has no HEALTHCHECK");
    if (!Object.hasOwn(config.Volumes ?? {}, "/var/lib/ironpipe")) {
      throw new Error("image declares no /var/lib/ironpipe volume");
    }
    console.log(`ok image: user=${config.User} healthcheck=${config.Healthcheck.Test.join(" ")}`);

    // Start from nothing on an empty volume.
    const port = await freePort();
    const baseUrl = await startContainer({ name: first, image, volume, port });
    const uid = docker("exec", first, "id", "-u");
    if (uid === "0") throw new Error("container process runs as root");
    console.log(`ok process uid=${uid} gid=${docker("exec", first, "id", "-g")}`);
    docker("exec", first, "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:7878/healthz");
    console.log("ok healthcheck command succeeds inside the container");

    const api = new Api(baseUrl);
    const beforeSetup = await api.request("/api/setup");
    if (!beforeSetup.required || !beforeSetup.code_required) {
      throw new Error(`expected setup to be required with a code: ${JSON.stringify(beforeSetup)}`);
    }
    const html = await fetch(`${baseUrl}/`).then((response) => response.text());
    if (!/<div id="root"/.test(html) || html.includes("has not been built")) {
      throw new Error("embedded editor is missing from the container image");
    }
    console.log("ok fresh container serves the embedded editor");

    await completeSetup(api, setupCode(first));
    console.log("ok setup completed with the code printed in the container log");

    const firstRun = await createAndRunHello(api, hello, "Ada");
    console.log(`ok workflow ${firstRun.workflowId} ran inside the container`);

    // Replace the container with a fresh one on the same volume.
    docker("rm", "-f", first);
    const port2 = await freePort();
    const baseUrl2 = await startContainer({ name: second, image, volume, port: port2 });
    const api2 = new Api(baseUrl2);
    const afterRestart = await api2.request("/api/setup");
    if (afterRestart.required) throw new Error("setup was required again after replacing the container");
    await api2.request("/api/login", { method: "POST", body: { password: PASSWORD } });
    await api2.request("/api/me");
    const workflow = await api2.request(`/api/workflows/${firstRun.workflowId}`);
    if (workflow.id !== firstRun.workflowId) throw new Error("workflow did not survive container replacement");
    const oldRun = await api2.request(`/api/runs/${firstRun.runId}`);
    if (oldRun.status !== "success") throw new Error("run history did not survive container replacement");
    const { run_id: secondRunId } = await api2.request(
      `/api/workflows/${firstRun.workflowId}/run`,
      { method: "POST", body: { trigger_node: "start", input: [{ json: { name: "Grace" } }] } },
    );
    const secondRun = await poll(
      `run ${secondRunId}`,
      () => api2.request(`/api/runs/${secondRunId}`),
      (detail) => detail.status === "success" || detail.status === "failed",
    );
    if (secondRun.status !== "success") throw new Error(`run after replacement failed: ${JSON.stringify(secondRun)}`);
    const secondData = await api2.request(`/api/runs/${secondRunId}/steps/greet/data`);
    if (secondData.output?.main?.[0]?.json?.greeting !== "Hello, Grace!") {
      throw new Error(`unexpected output after replacement: ${JSON.stringify(secondData)}`);
    }
    console.log("ok owner, workflow, and runs survived replacing the container");

    const files = docker("exec", second, "ls", "-l", "/var/lib/ironpipe");
    if (!files.includes("ironpipe.db") || !files.includes("key")) {
      throw new Error(`data volume is missing database or key:\n${files}`);
    }
    console.log("ok data volume holds the database and key");
    console.log(`container smoke test passed for ${image}`);
  } finally {
    cleanup();
  }
}

main().catch((error) => {
  console.error(`container smoke test failed: ${error.message}`);
  process.exitCode = 1;
});

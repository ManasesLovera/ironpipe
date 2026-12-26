#!/usr/bin/env node
// Generates the release materials: a CycloneDX 1.5 software bill of materials
// (Rust crates and runtime web packages) and a third-party license notices file.
//
// Usage: node packaging/generate-materials.mjs --out DIR [--version X] [--no-npm]
// Run from the repository root after `cargo fetch --locked` and `bun install`.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function parseArgs(argv) {
  const args = { out: null, version: null, npm: true };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--out") args.out = argv[++index];
    else if (arg === "--version") args.version = argv[++index];
    else if (arg === "--no-npm") args.npm = false;
    else throw new Error(`unknown argument: ${arg}`);
  }
  if (!args.out) throw new Error("--out DIR is required");
  return args;
}

const args = parseArgs(process.argv.slice(2));
const warnings = [];

function sha256(text) {
  return createHash("sha256").update(text).digest("hex");
}

/** SPDX expression or null when the declared value is not usable as one. */
function spdxExpression(raw) {
  if (typeof raw !== "string") return null;
  const normalized = raw
    .trim()
    .replace(/\s*\/\s*/g, " OR ")
    .replace(/\s+/g, " ");
  if (!normalized) return null;
  const token = /^(?:\(|\)|[A-Za-z0-9][A-Za-z0-9.+-]*)$/;
  const tokens = normalized.match(/\(|\)|[^\s()]+/g) ?? [];
  let depth = 0;
  for (let index = 0; index < tokens.length; index += 1) {
    const part = tokens[index];
    if (!token.test(part)) return null;
    if (part === "(") depth += 1;
    if (part === ")") {
      depth -= 1;
      if (depth < 0) return null;
    }
    if (["AND", "OR", "WITH"].includes(part)) {
      const next = tokens[index + 1];
      if (!next || next === ")" || ["AND", "OR", "WITH"].includes(next)) return null;
    }
  }
  if (depth !== 0) return null;
  return normalized;
}

function licenseObject(declared, fallbackName) {
  const expression = spdxExpression(declared);
  if (expression) return { expression };
  const name = typeof declared === "string" && declared.trim() ? declared.trim() : fallbackName;
  if (name) return { license: { name } };
  return { license: { name: "NOASSERTION" } };
}

function purlCargo(name, version) {
  return `pkg:cargo/${encodeURIComponent(name)}@${encodeURIComponent(version)}`;
}

function purlNpm(name, version) {
  const encoded = name.startsWith("@")
    ? `%40${name.slice(1).split("/").map(encodeURIComponent).join("/")}`
    : encodeURIComponent(name);
  return `pkg:npm/${encoded}@${encodeURIComponent(version)}`;
}

function httpUrl(raw) {
  if (typeof raw !== "string") return null;
  const value = raw.trim();
  if (!/^https?:\/\//i.test(value)) return null;
  try {
    return new URL(value).toString();
  } catch {
    return null;
  }
}

/** Reads the checksum of every registry crate from Cargo.lock. */
function cargoLockChecksums() {
  const text = fs.readFileSync(path.join(ROOT, "Cargo.lock"), "utf8");
  const checksums = new Map();
  for (const block of text.split(/^\[\[package\]\]\s*$/m).slice(1)) {
    const name = /^name = "([^"]+)"$/m.exec(block)?.[1];
    const version = /^version = "([^"]+)"$/m.exec(block)?.[1];
    const checksum = /^checksum = "([0-9a-f]{64})"$/m.exec(block)?.[1];
    if (name && version && checksum) checksums.set(`${name}@${version}`, checksum);
  }
  return checksums;
}

function cargoPackages() {
  const output = execFileSync(
    "cargo",
    ["metadata", "--locked", "--format-version", "1"],
    { cwd: ROOT, maxBuffer: 64 * 1024 * 1024, encoding: "utf8" },
  );
  return JSON.parse(output);
}

/** Splits a bun.lock package key into its nested package-name segments. */
function packageKeySegments(key) {
  const segments = [];
  let index = 0;
  while (index < key.length) {
    let end;
    if (key[index] === "@") {
      const scopeSlash = key.indexOf("/", index);
      if (scopeSlash < 0) throw new Error(`bad package key: ${key}`);
      const nameSlash = key.indexOf("/", scopeSlash + 1);
      end = nameSlash < 0 ? key.length : nameSlash;
    } else {
      const slash = key.indexOf("/", index);
      end = slash < 0 ? key.length : slash;
    }
    segments.push(key.slice(index, end));
    index = end + 1;
  }
  return segments;
}

function parentKey(key) {
  const segments = packageKeySegments(key);
  return segments.length > 1 ? segments.slice(0, -1).join("/") : "";
}

function resolvePackage(packages, fromKey, name) {
  let base = fromKey;
  for (;;) {
    const candidate = base ? `${base}/${name}` : name;
    if (Object.hasOwn(packages, candidate)) return candidate;
    if (!base) return null;
    base = parentKey(base);
  }
}

function stripTrailingCommas(text) {
  let output = "";
  let inString = false;
  let escaped = false;
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (inString) {
      output += char;
      if (escaped) escaped = false;
      else if (char === "\\") escaped = true;
      else if (char === '"') inString = false;
      continue;
    }
    if (char === '"') {
      inString = true;
      output += char;
      continue;
    }
    if (char === ",") {
      let next = index + 1;
      while (next < text.length && /[\s]/.test(text[next])) next += 1;
      if (text[next] === "}" || text[next] === "]") continue;
    }
    output += char;
  }
  return output;
}

function parseBunLock() {
  const text = fs
    .readFileSync(path.join(ROOT, "bun.lock"), "utf8")
    .replace(/^\s*\/\/.*$/gm, "");
  return JSON.parse(stripTrailingCommas(text));
}

function splitIdent(ident) {
  const at = ident.lastIndexOf("@");
  if (at <= 0) throw new Error(`bad package identifier: ${ident}`);
  return { name: ident.slice(0, at), version: ident.slice(at + 1) };
}

/** Maps `name@version` to an installed package directory under node_modules. */
function installedPackages() {
  const installed = new Map();
  const record = (dir) => {
    const manifestPath = path.join(dir, "package.json");
    if (!fs.existsSync(manifestPath)) return;
    try {
      const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
      if (!manifest.name || !manifest.version) return;
      const id = `${manifest.name}@${manifest.version}`;
      if (!installed.has(id)) installed.set(id, { dir, manifest });
    } catch {
      // Ignore malformed or partial package manifests.
    }
  };
  const scanScope = (nodeModules) => {
    let entries;
    try {
      entries = fs.readdirSync(nodeModules, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (entry.name.startsWith(".")) continue;
      if (entry.name.startsWith("@")) {
        let scoped = [];
        try {
          scoped = fs.readdirSync(path.join(nodeModules, entry.name));
        } catch {
          continue;
        }
        for (const name of scoped) record(path.join(nodeModules, entry.name, name));
      } else {
        record(path.join(nodeModules, entry.name));
      }
    }
  };
  // Bun's isolated linker stores packages under node_modules/.bun/<id>/node_modules.
  const bunStore = path.join(ROOT, "node_modules", ".bun");
  let storeEntries = [];
  try {
    storeEntries = fs.readdirSync(bunStore);
  } catch {
    // Not using the isolated linker.
  }
  for (const entry of storeEntries) scanScope(path.join(bunStore, entry, "node_modules"));
  for (const dir of [
    path.join(ROOT, "node_modules"),
    path.join(ROOT, "web", "node_modules"),
    path.join(ROOT, "e2e", "node_modules"),
  ]) {
    scanScope(dir);
  }
  return installed;
}

/** Runtime web dependencies reachable from the `web` workspace dependencies. */
function npmPackages() {
  const lock = parseBunLock();
  const packages = lock.packages ?? {};
  const webDeps = lock.workspaces?.web?.dependencies ?? {};
  const selected = new Map();
  const queue = [];
  for (const name of Object.keys(webDeps)) {
    const key = resolvePackage(packages, "", name);
    if (!key) {
      warnings.push(`web dependency ${name} is not in bun.lock`);
      continue;
    }
    queue.push(key);
  }
  while (queue.length > 0) {
    const key = queue.pop();
    if (selected.has(key)) continue;
    const entry = packages[key];
    if (!Array.isArray(entry)) {
      warnings.push(`bun.lock entry ${key} is not a package array`);
      continue;
    }
    selected.set(key, entry);
    const meta = entry[2] ?? {};
    const deps = meta.dependencies ?? {};
    const optional = meta.optionalDependencies ?? {};
    for (const dep of [...Object.keys(deps), ...Object.keys(optional)]) {
      const child = resolvePackage(packages, key, dep);
      if (child) queue.push(child);
      else if (Object.hasOwn(deps, dep)) {
        warnings.push(`dependency ${dep} of ${key} is not in bun.lock`);
      }
    }
  }

  const installed = installedPackages();
  const result = [];
  for (const [key, entry] of selected) {
    const ident = String(entry[0]);
    const { name, version } = splitIdent(ident);
    const found = installed.get(ident);
    const manifest = found?.manifest ?? null;
    const dir = found?.dir ?? null;
    if (!manifest) {
      warnings.push(`package.json for ${ident} is missing; run bun install first`);
    }
    const declared = manifest?.license ?? manifest?.licenses;
    let rawLicense = declared;
    if (Array.isArray(declared)) {
      const values = declared
        .map((item) => (typeof item === "string" ? item : item?.type))
        .filter(Boolean);
      rawLicense = values.length > 0 ? values.join(" OR ") : undefined;
    }
    const integrity = entry.length > 3 ? String(entry[3] ?? "") : "";
    let hash = null;
    const match = /^sha512-(.+)$/.exec(integrity);
    if (match) {
      const hex = Buffer.from(match[1], "base64").toString("hex");
      hash = { alg: "SHA-512", content: hex };
    }
    result.push({
      key,
      name,
      version,
      dir,
      rawLicense,
      hasManifest: Boolean(manifest),
      hash,
      repository: manifest?.repository,
      homepage: manifest?.homepage,
    });
  }
  return { result, webDeps, lock, packages };
}

function hashText(text) {
  return sha256(text.replace(/\r\n/g, "\n").trimEnd());
}

function licenseFileTexts(dir) {
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return [];
  }
  const files = entries
    .filter((entry) => entry.isFile())
    .map((entry) => entry.name)
    .filter((name) => /^(licen[cs]e|copying|notice|unlicense)/i.test(name))
    .filter((name) => !/\.(rs|toml|json|md)$/i.test(name) || /^licen[cs]e/i.test(name))
    .sort();
  return files.map((name) => {
    const text = fs.readFileSync(path.join(dir, name), "utf8");
    return { name, text: text.replace(/\r\n/g, "\n").trimEnd() };
  });
}

function main() {
  fs.mkdirSync(args.out, { recursive: true });
  const metadata = cargoPackages();
  const checksums = cargoLockChecksums();
  const workspaceIds = new Set(metadata.workspace_members);
  const rootPackage = metadata.packages.find((pkg) => pkg.name === "ironpipe-cli");
  if (!rootPackage) throw new Error("ironpipe-cli package not found in cargo metadata");
  const version = args.version ?? rootPackage.version;
  const rootRef = `ironpipe@${version}`;

  const rustPackages = metadata.packages
    .filter((pkg) => !workspaceIds.has(pkg.id))
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

  const npm = args.npm ? npmPackages() : { result: [], webDeps: {} };

  // --- CycloneDX SBOM ---
  const components = [];
  for (const pkg of metadata.packages
    .filter((candidate) => workspaceIds.has(candidate.id) && candidate.name !== "ironpipe-cli")
    .sort((a, b) => a.name.localeCompare(b.name))) {
    components.push({
      type: "library",
      "bom-ref": purlCargo(pkg.name, pkg.version),
      name: pkg.name,
      version: pkg.version,
      purl: purlCargo(pkg.name, pkg.version),
      licenses: [licenseObject(pkg.license)],
      properties: [{ name: "ironpipe:ecosystem", value: "cargo-internal" }],
    });
  }
  for (const pkg of rustPackages) {
    const purl = purlCargo(pkg.name, pkg.version);
    const component = {
      type: "library",
      "bom-ref": purl,
      name: pkg.name,
      version: pkg.version,
      purl,
      licenses: [licenseObject(pkg.license, pkg.license_file)],
      externalReferences: [],
      properties: [{ name: "ironpipe:ecosystem", value: "cargo" }],
    };
    const checksum = checksums.get(`${pkg.name}@${pkg.version}`);
    if (checksum) component.hashes = [{ alg: "SHA-256", content: checksum }];
    const repository = httpUrl(pkg.repository);
    if (repository) component.externalReferences.push({ type: "vcs", url: repository });
    const homepage = httpUrl(pkg.homepage);
    if (homepage) component.externalReferences.push({ type: "website", url: homepage });
    if (component.externalReferences.length === 0) delete component.externalReferences;
    components.push(component);
  }
  for (const pkg of npm.result) {
    const purl = purlNpm(pkg.name, pkg.version);
    const component = {
      type: "library",
      "bom-ref": purl,
      name: pkg.name,
      version: pkg.version,
      purl,
      licenses: [licenseObject(pkg.rawLicense, pkg.hasManifest ? null : "NOASSERTION")],
      properties: [{ name: "ironpipe:ecosystem", value: "npm" }],
    };
    if (pkg.hash) component.hashes = [pkg.hash];
    const references = [];
    const repo = typeof pkg.repository === "string" ? pkg.repository : pkg.repository?.url;
    const repoUrl = httpUrl(repo);
    if (repoUrl) references.push({ type: "vcs", url: repoUrl });
    const homepage = httpUrl(pkg.homepage);
    if (homepage) references.push({ type: "website", url: homepage });
    if (references.length > 0) component.externalReferences = references;
    components.push(component);
  }

  // Dependency graph from cargo metadata, with npm packages hanging off the root.
  const nodeRefs = new Map();
  for (const node of metadata.resolve?.nodes ?? []) {
    const pkg = metadata.packages.find((candidate) => candidate.id === node.id);
    if (!pkg) continue;
    nodeRefs.set(
      node.id,
      pkg.name === "ironpipe-cli" ? rootRef : purlCargo(pkg.name, pkg.version),
    );
  }
  const dependencies = [];
  const rootDependsOn = new Set();
  for (const node of metadata.resolve?.nodes ?? []) {
    const self = nodeRefs.get(node.id);
    if (!self) continue;
    const dependsOn = [];
    for (const depId of node.dependencies ?? []) {
      const target = nodeRefs.get(depId);
      if (!target) continue;
      if (self === rootRef) rootDependsOn.add(target);
      else dependsOn.push(target);
    }
    if (self !== rootRef) {
      dependencies.push({ ref: self, dependsOn: [...new Set(dependsOn)].sort() });
    }
  }
  for (const pkg of npm.result) rootDependsOn.add(purlNpm(pkg.name, pkg.version));
  dependencies.unshift({ ref: rootRef, dependsOn: [...rootDependsOn].sort() });

  const timestamp = process.env.SOURCE_DATE_EPOCH
    ? new Date(Number(process.env.SOURCE_DATE_EPOCH) * 1000).toISOString()
    : new Date().toISOString();
  const sbom = {
    bomFormat: "CycloneDX",
    specVersion: "1.5",
    serialNumber: `urn:uuid:${crypto.randomUUID()}`,
    version: 1,
    metadata: {
      timestamp,
      tools: { components: [{ type: "application", name: "ironpipe-packaging" }] },
      component: {
        type: "application",
        "bom-ref": rootRef,
        name: "ironpipe",
        version,
        purl: rootRef,
        licenses: [{ expression: "MIT OR Apache-2.0" }],
        externalReferences: [
          { type: "vcs", url: "https://github.com/ManasesLovera/ironpipe" },
        ],
      },
      properties: [
        { name: "ironpipe:web-runtime-packages", value: String(npm.result.length) },
        { name: "ironpipe:cargo-packages", value: String(rustPackages.length) },
      ],
    },
    components: components.sort((a, b) => a["bom-ref"].localeCompare(b["bom-ref"])),
    dependencies,
  };
  const sbomPath = path.join(args.out, `ironpipe-${version}-sbom.cdx.json`);
  fs.writeFileSync(sbomPath, `${JSON.stringify(sbom, null, 2)}\n`);

  // --- Third-party license notices ---
  const lines = [];
  const write = (line = "") => lines.push(line);
  write("ironpipe third-party license notices");
  write("======================================");
  write();
  write(`ironpipe ${version} is licensed under MIT OR Apache-2.0.`);
  write("See LICENSE-MIT and LICENSE-APACHE in the distribution for its license text.");
  write();
  write(`Generated ${timestamp} from Cargo.lock, bun.lock, and bundled assets.`);
  write(`Third-party Rust crates: ${rustPackages.length}`);
  write(`Third-party runtime web packages: ${npm.result.length}`);
  write();
  write("This file lists the third-party components included in the ironpipe binary");
  write("and embedded web editor, followed by the license texts shipped with them.");
  write();

  write("Third-party Rust crates");
  write("-----------------------");
  write();
  for (const pkg of rustPackages) {
    const license = pkg.license ?? pkg.license_file ?? "UNKNOWN";
    write(`${pkg.name} ${pkg.version} -- ${license}`);
  }
  write();

  write("Third-party runtime web packages");
  write("--------------------------------");
  write();
  for (const pkg of npm.result) {
    write(`${pkg.name} ${pkg.version} -- ${pkg.rawLicense ?? "UNKNOWN"}`);
  }
  write();

  write("Bundled fonts");
  write("-------------");
  write();
  write("The editor bundles Inter and JetBrains Mono under the SIL Open Font License 1.1.");
  write("The license texts follow below under Bundled font license texts.");
  write();

  const texts = new Map();
  const missingRust = [];
  for (const pkg of rustPackages) {
    const dir = path.dirname(pkg.manifest_path);
    const files = licenseFileTexts(dir);
    if (files.length === 0) {
      missingRust.push(`${pkg.name} ${pkg.version} (${pkg.license ?? "UNKNOWN"})`);
      continue;
    }
    for (const file of files) {
      const key = hashText(file.text);
      if (!texts.has(key)) texts.set(key, { text: file.text, usedBy: [] });
      texts.get(key).usedBy.push(`${pkg.name} ${pkg.version} (${file.name})`);
    }
  }
  const missingNpm = [];
  for (const pkg of npm.result) {
    const files = pkg.dir ? licenseFileTexts(pkg.dir) : [];
    if (files.length === 0) {
      missingNpm.push(`${pkg.name} ${pkg.version} (${pkg.rawLicense ?? "UNKNOWN"})`);
      continue;
    }
    for (const file of files) {
      const key = hashText(file.text);
      if (!texts.has(key)) texts.set(key, { text: file.text, usedBy: [] });
      texts.get(key).usedBy.push(`${pkg.name} ${pkg.version} (${file.name})`);
    }
  }

  write("Bundled font license texts");
  write("--------------------------");
  write();
  const fontDir = path.join(ROOT, "web/public/licenses");
  if (fs.existsSync(fontDir)) {
    for (const name of fs.readdirSync(fontDir).sort()) {
      const text = fs.readFileSync(path.join(fontDir, name), "utf8").replace(/\r\n/g, "\n").trimEnd();
      write(`--- web/public/licenses/${name} ---`);
      write(text);
      write();
    }
  } else {
    warnings.push("web/public/licenses directory is missing");
  }

  write("Third-party license texts");
  write("-------------------------");
  write();
  const sortedTexts = [...texts.values()].sort((a, b) =>
    a.usedBy[0].localeCompare(b.usedBy[0]) || a.text.localeCompare(b.text),
  );
  for (const entry of sortedTexts) {
    write(`--- Used by ${entry.usedBy.sort().join(", ")} ---`);
    write();
    write(entry.text);
    write();
  }

  write("Components whose archives shipped no license file");
  write("-------------------------------------------------");
  write();
  write("These components declare a license in their package metadata but did not");
  write("include a license file in the downloaded archive. Their declared licenses are");
  write("listed above, and their repositories are listed in the SBOM (sbom.cdx.json).");
  write();
  for (const line of [...missingRust, ...missingNpm]) write(line);
  write();

  const noticesPath = path.join(args.out, `ironpipe-${version}-third-party-licenses.txt`);
  fs.writeFileSync(noticesPath, `${lines.join("\n")}\n`);

  for (const warning of warnings) console.error(`warning: ${warning}`);
  console.log(
    `wrote ${sbomPath} (${components.length} components) and ${noticesPath} ` +
      `(${sortedTexts.length} distinct license texts, ${missingRust.length + missingNpm.length} without files)`,
  );
}

main();

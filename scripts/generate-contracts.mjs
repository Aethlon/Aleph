#!/usr/bin/env node
// Generate (or check) the TypeScript contracts from haru-protocol.
//
//   node scripts/generate-contracts.mjs
//   node scripts/generate-contracts.mjs --check
//
// The root `npm run contracts` alias is intentionally not added in this slice;
// once it is wired it forwards to this script.

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const manifest = path.join(root, "Cargo.toml");

const cargoArgs = [
  "run",
  "--quiet",
  "--manifest-path",
  manifest,
  "-p",
  "haru-protocol",
  "--bin",
  "generate-contracts",
  "--",
  ...process.argv.slice(2),
];

const result = spawnSync("cargo", cargoArgs, {
  cwd: root,
  stdio: "inherit",
  shell: process.platform === "win32",
});

if (result.error) {
  console.error(`generate-contracts: failed to run cargo: ${result.error.message}`);
  process.exit(1);
}

process.exit(result.status ?? 1);

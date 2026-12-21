// Baseline-aware `cargo fmt --check`.
//
// The repository has a large amount of pre-existing rustfmt debt, so a plain
// `cargo fmt --all -- --check` fails on almost any PR even when the PR itself
// is formatted. This script runs the real check and fails only when a file
// changed by the PR (committed, working tree, or untracked) has a diff.
// Everything else is printed as advisory output.
//
// BASE_SHA is set by CI (pull_request.base.sha or push before). Locally it
// falls back to the merge-base with origin/main or origin/master, then HEAD~1.

import { execFileSync } from "node:child_process";
import path from "node:path";
import process from "node:process";

function git(args) {
  try {
    return execFileSync("git", args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    return "";
  }
}

function splitLines(value) {
  return value
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

function normalize(file) {
  let value = file.trim().replace(/^\\\\\?\\/, "").replace(/\\/g, "/");
  if (path.isAbsolute(value) || /^[A-Za-z]:\//.test(value)) {
    value = path.relative(process.cwd(), value).replace(/\\/g, "/");
  }
  return value.replace(/^\.\//, "");
}

const root = git(["rev-parse", "--show-toplevel"]) || process.cwd();
process.chdir(root);

let base = (process.env.BASE_SHA || "").trim();
if (!base || /^0+$/.test(base)) {
  base =
    git(["merge-base", "HEAD", "origin/main"]) ||
    git(["merge-base", "HEAD", "origin/master"]) ||
    git(["rev-parse", "HEAD~1"]);
}

const changed = new Set();
if (base) {
  for (const file of splitLines(
    git(["diff", "--name-only", "--diff-filter=d", `${base}...HEAD`]),
  )) {
    changed.add(file);
  }
}
for (const file of splitLines(
  git(["diff", "--name-only", "--diff-filter=d", "HEAD"]),
)) {
  changed.add(file);
}
for (const file of splitLines(git(["ls-files", "--others", "--exclude-standard"]))) {
  changed.add(file);
}

let output = "";
try {
  output = execFileSync("cargo", ["fmt", "--all", "--", "--check"], {
    cwd: root,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    // The repo pins a host-specific toolchain; CI sets RUSTUP_TOOLCHAIN.
  });
} catch (error) {
  output = `${error.stdout || ""}${error.stderr || ""}`;
}

const diffs = [];
for (const match of output.matchAll(/^Diff in (.+):\d+:$/gm)) {
  diffs.push(normalize(match[1]));
}
const uniqueDiffs = [...new Set(diffs)];

if (diffs.length === 0) {
  console.log("rustfmt: clean");
  process.exit(0);
}

const strictAll = changed.size === 0;
const blocking = uniqueDiffs.filter((file) => strictAll || changed.has(file));
const advisory = uniqueDiffs.filter((file) => !blocking.includes(file));

if (advisory.length > 0) {
  console.warn(
    `rustfmt: ${advisory.length} pre-existing diff(s) in files not changed by this PR (advisory):`,
  );
  for (const file of advisory.slice(0, 20)) console.warn(`  ${file}`);
  if (advisory.length > 20) console.warn(`  ... and ${advisory.length - 20} more`);
}

if (blocking.length > 0) {
  console.error(`rustfmt: ${blocking.length} changed file(s) need formatting:`);
  for (const file of blocking) console.error(`  ${file}`);
  console.error("Run `cargo fmt --all` at the repo root (or fix the listed files).");
  process.exit(1);
}

console.log("rustfmt: changed files are formatted");

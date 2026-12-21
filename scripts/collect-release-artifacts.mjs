#!/usr/bin/env node
/**
 * Collect Tauri installer bundles into release-assets/<platform>/ and write
 * SHA256SUMS.txt for each platform. Used by .github/workflows/release-desktop.yml.
 *
 * Usage: node scripts/collect-release-artifacts.mjs <repo-root> <platform-label>
 */
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join, relative, resolve } from "node:path";

const root = resolve(process.argv[2] ?? ".");
const platform = (process.argv[3] ?? `${process.platform}-${process.arch}`).replace(/[^a-z0-9._-]+/gi, "-");
const outRoot = join(root, "release-assets");
const outDir = join(outRoot, platform);

const bundleCandidates = [
  join(root, "target", "release", "bundle"),
  join(root, "apps", "desktop", "src-tauri", "target", "release", "bundle"),
];
const bundleDir = bundleCandidates.find((dir) => existsSync(dir));
if (!bundleDir) {
  console.error(`No Tauri bundle directory found. Looked in:\n  ${bundleCandidates.join("\n  ")}`);
  process.exit(1);
}

const allowed = /\.(exe|msi|dmg|deb|rpm|appimage|sig|zip|tar\.gz)$/i;
const files = [];
function walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      // .app is a macOS bundle directory; the .dmg is the installer we ship.
      if (entry.name.endsWith(".app")) continue;
      walk(full);
    } else if (allowed.test(entry.name)) {
      files.push(full);
    }
  }
}
walk(bundleDir);
if (files.length === 0) {
  console.error(`No installer files matched in ${bundleDir}`);
  process.exit(1);
}

rmSync(outDir, { recursive: true, force: true });
mkdirSync(outDir, { recursive: true });

const lines = [];
let total = 0;
for (const file of files.sort()) {
  const rel = relative(bundleDir, file).replace(/\\/g, "/");
  const target = join(outDir, rel);
  mkdirSync(join(target, ".."), { recursive: true });
  cpSync(file, target);
  const bytes = readFileSync(target);
  const sha = createHash("sha256").update(bytes).digest("hex");
  lines.push(`${sha}  ${rel}`);
  total += statSync(target).size;
  console.log(`collected ${platform}/${rel} (${(statSync(target).size / 1024 / 1024).toFixed(1)} MB)`);
}
writeFileSync(join(outDir, "SHA256SUMS.txt"), `${lines.join("\n")}\n`, "utf8");
console.log(`\n${files.length} installer artifact(s), ${(total / 1024 / 1024).toFixed(1)} MB total -> ${outDir}`);

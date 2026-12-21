// Typed wrappers for the project tasks system (backend `task_defs.rs`).
//
// Tasks are PROJECT-scoped and stored at `<projectRoot>/.haru/tasks.json`.
// The backend mirrors the user-level `~/.haru/lsp.json` registry style, but
// rooted in the workspace so tasks travel with the repo.

import { invoke } from '../transport';
import { sandboxRoot } from './files';

export interface TaskDef {
  label: string;
  command: string;
  /** Working directory relative to the project root. */
  cwd?: string | null;
  /** Shell override (honored when spawning fresh terminals). */
  shell?: string | null;
  /** Loose grouping hint: 'build' | 'test' | 'run'. */
  group?: string | null;
}

export async function tasksLoad(projectRoot: string): Promise<TaskDef[]> {
  return invoke<TaskDef[]>('tasks_load', { projectRoot });
}

export async function tasksSave(projectRoot: string, tasks: TaskDef[]): Promise<void> {
  return invoke('tasks_save', { projectRoot, tasks });
}

/**
 * Run a task by label. When `sessionId` is given the command is typed into
 * that PTY (accepts both legacy session ids and visible-tab zed_terminal
 * ids); when omitted the backend spawns a managed headless session and
 * returns its id.
 */
export async function tasksRun(
  projectRoot: string,
  label: string,
  sessionId?: string,
): Promise<string> {
  return invoke<string>('tasks_run', { projectRoot, label, sessionId });
}

async function pathExists(path: string): Promise<boolean> {
  try {
    return await invoke<boolean>('fs_exists', { path, sandboxRoot: sandboxRoot() });
  } catch {
    return false;
  }
}

/** Best-effort text read; `null` when the file is missing/unreadable/oversize. */
async function readTextFile(path: string): Promise<string | null> {
  try {
    return await invoke<string>('read_file', { path });
  } catch {
    return null;
  }
}

function joinPath(root: string, rel: string): string {
  return `${root.replace(/[\\/]+$/, '')}/${rel}`;
}

export const TASKS_FILE_REL = '.haru/tasks.json';

export function tasksFilePath(projectRoot: string): string {
  return joinPath(projectRoot, TASKS_FILE_REL);
}

export type ProjectKind = 'rust' | 'node' | 'go' | 'python' | 'generic';

/** Crude project-kind sniff used to decide which detectors are worth running. */
export async function detectProjectKind(projectRoot: string): Promise<ProjectKind> {
  if (await pathExists(joinPath(projectRoot, 'Cargo.toml'))) return 'rust';
  if (await pathExists(joinPath(projectRoot, 'package.json'))) return 'node';
  if (await pathExists(joinPath(projectRoot, 'go.mod'))) return 'go';
  if (
    (await pathExists(joinPath(projectRoot, 'pyproject.toml'))) ||
    (await pathExists(joinPath(projectRoot, 'requirements.txt')))
  ) {
    return 'python';
  }
  return 'generic';
}

// -- Genuine task detection ---------------------------------------------------
// Everything below reads the project's own manifest/build files. Nothing is
// invented: a task is only emitted when the file that implies it exists.

/** Script names that map to a task group; everything else is left ungrouped. */
const SCRIPT_GROUP: Record<string, string> = {
  build: 'build',
  dev: 'run',
  start: 'run',
  serve: 'run',
  watch: 'run',
  test: 'test',
  'test:unit': 'test',
  'test:watch': 'test',
  lint: 'test',
  typecheck: 'build',
  check: 'build',
  compile: 'build',
  bundle: 'build',
};

/** CMake / Makefile / Gradle targets that are always safe to seed. */
const CMAKE_TARGET_GROUP: Record<string, string> = {
  all: 'build',
  build: 'build',
  test: 'test',
  install: 'build',
  package: 'build',
  clean: 'build',
};

/** `[project.scripts]` keys in pyproject.toml worth surfacing. */
const PY_SCRIPT_GROUP: Record<string, string> = {
  test: 'test',
  lint: 'test',
  build: 'build',
  dev: 'run',
  run: 'run',
  start: 'run',
  serve: 'run',
};

/** `composer.json` scripts worth surfacing. */
const COMPOSER_SCRIPT_GROUP: Record<string, string> = {
  test: 'test',
  lint: 'test',
  build: 'build',
  start: 'run',
  serve: 'run',
};

/** Parse a JSON manifest, returning `null` on any syntax error. */
function parseJson(text: string | null): Record<string, unknown> | null {
  if (!text) return null;
  try {
    const parsed = JSON.parse(text);
    return parsed && typeof parsed === 'object' ? (parsed as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

/** Every script name from package.json, in declaration order. */
export function detectNodeScripts(
  packageJsonText: string | null,
  packageManager: string,
): TaskDef[] {
  const pkg = parseJson(packageJsonText);
  const scripts = pkg?.scripts;
  if (!scripts || typeof scripts !== 'object') return [];
  const run = packageManager === 'yarn' ? 'yarn' : packageManager === 'pnpm' ? 'pnpm' : 'npm';
  const out: TaskDef[] = [];
  for (const [name, value] of Object.entries(scripts as Record<string, unknown>)) {
    if (typeof value !== 'string' || !value.trim()) continue;
    out.push({
      label: `${name}`,
      command: `${run} run ${name}`,
      group: SCRIPT_GROUP[name] ?? null,
    });
  }
  return out;
}

/** Cargo targets from `[[bin]]` / `[lib]` / `[package] name`. */
export function detectCargoTargets(cargoTomlText: string | null): TaskDef[] {
  if (!cargoTomlText) return [];
  const out: TaskDef[] = [];
  const hasLib = /^\s*\[lib\]\s*$/m.test(cargoTomlText);
  const pkgName = /^\s*name\s*=\s*"([^"]+)"/m.exec(cargoTomlText)?.[1];
  const binNames: string[] = [];
  for (const m of cargoTomlText.matchAll(/\[\[bin\]\]([\s\S]*?)(?=\n\[|$)/g)) {
    const name = /^\s*name\s*=\s*"([^"]+)"/m.exec(m[1] ?? '')?.[1];
    if (name) binNames.push(name);
  }
  // `cargo run` needs a single unambiguous target; only seed it when there is
  // exactly one (or none, in which case Cargo picks the sole one itself).
  if (binNames.length === 1 || (binNames.length === 0 && hasLib)) {
    out.push({
      label: 'run',
      command: pkgName ? `cargo run --bin ${pkgName}` : 'cargo run',
      group: 'run',
    });
  } else if (binNames.length > 1) {
    for (const name of binNames) {
      out.push({ label: `run: ${name}`, command: `cargo run --bin ${name}`, group: 'run' });
    }
  }
  return out;
}

/** Go: a run target only when the module actually has a `main.go`. */
export function detectGoTargets(hasMainGo: boolean): TaskDef[] {
  return hasMainGo ? [{ label: 'run', command: 'go run .', group: 'run' }] : [];
}

/** Python: a pytest target plus `[project.scripts]` entries. */
export function detectPythonTasks(
  pyprojectText: string | null,
  hasPytestConfig: boolean,
): TaskDef[] {
  const out: TaskDef[] = [];
  if (hasPytestConfig) {
    out.push({ label: 'test', command: 'python -m pytest', group: 'test' });
  }
  for (const [name, command] of parseTomlStringTable(pyprojectText, 'project.scripts')) {
    out.push({ label: name, command, group: PY_SCRIPT_GROUP[name] ?? null });
  }
  return out;
}

/** Composer scripts, plus a test target when phpunit.xml* exists. */
export function detectComposerTasks(
  composerText: string | null,
  hasPhpUnit: boolean,
): TaskDef[] {
  const composer = parseJson(composerText);
  const scripts = composer?.scripts;
  const out: TaskDef[] = [];
  if (scripts && typeof scripts === 'object') {
    for (const [name, value] of Object.entries(scripts as Record<string, unknown>)) {
      if (typeof value !== 'string' || !value.trim()) continue;
      out.push({ label: name, command: `composer run-script ${name}`, group: COMPOSER_SCRIPT_GROUP[name] ?? null });
    }
  }
  if (hasPhpUnit) {
    out.push({ label: 'test', command: 'vendor/bin/phpunit', group: 'test' });
  }
  return out;
}

/** Maven: emit one task per declared module (or the root project). */
export function detectMavenModules(pomText: string | null): TaskDef[] {
  if (!pomText) return [];
  const modules: string[] = [];
  for (const m of pomText.matchAll(/<module>\s*([^<]+?)\s*<\/module>/g)) {
    modules.push(m[1]);
  }
  const out: TaskDef[] = [];
  if (modules.length === 0) {
    out.push({ label: 'maven: package', command: 'mvn package', group: 'build' });
    out.push({ label: 'maven: test', command: 'mvn test', group: 'test' });
    return out;
  }
  for (const mod of modules) {
    out.push({
      label: `maven: package (${mod})`,
      command: 'mvn package',
      cwd: mod,
      group: 'build',
    });
  }
  out.push({ label: 'maven: test', command: 'mvn test', group: 'test' });
  return out;
}

/** Gradle: one task per project in `settings.gradle`. */
export function detectGradleTasks(settingsText: string | null): TaskDef[] {
  if (!settingsText) return [];
  const projects: string[] = [];
  for (const m of settingsText.matchAll(/include\s+['"]([^'"]+)['"]/g)) {
    projects.push(m[1]);
  }
  if (projects.length === 0) {
    return [
      { label: 'gradle: build', command: 'gradle build', group: 'build' },
      { label: 'gradle: test', command: 'gradle test', group: 'test' },
    ];
  }
  const out: TaskDef[] = projects.map((p) => ({
    label: `gradle: ${p}:build`,
    command: p === ':' ? 'gradle build' : `gradle -p ${p.replace(/^:/, '')} build`,
    group: 'build',
  }));
  out.push({ label: 'gradle: test', command: 'gradle test', group: 'test' });
  return out;
}

/** Makefile targets: a real parse of `target:` lines, not a guess. */
export function detectMakeTargets(makefileText: string | null): TaskDef[] {
  if (!makefileText) return [];
  const out: TaskDef[] = [];
  for (const line of makefileText.split(/\r?\n/)) {
    // Skip recipes, variable assignments and `.PHONY` bookkeeping.
    if (/^\s/.test(line) || line.startsWith('\t')) continue;
    if (line.trim().startsWith('#')) continue;
    const m = /^([A-Za-z0-9][A-Za-z0-9_.-]*)\s*::?(?!=)\s*(.*)$/.exec(line);
    if (!m) continue;
    const target = m[1];
    if (target.startsWith('.')) continue;
    out.push({ label: `make ${target}`, command: `make ${target}`, group: CMAKE_TARGET_GROUP[target] ?? null });
  }
  return out;
}

/** `add_executable` / `add_library` names from CMakeLists.txt. */
export function detectCMakeTargets(cmakeText: string | null): TaskDef[] {
  if (!cmakeText) return [];
  const names: string[] = [];
  for (const m of cmakeText.matchAll(/add_executable\s*\(\s*([A-Za-z0-9_.-]+)/g)) {
    names.push(m[1]);
  }
  for (const m of cmakeText.matchAll(/add_library\s*\(\s*([A-Za-z0-9_.-]+)/g)) {
    names.push(m[1]);
  }
  return names.map((name) => ({
    label: `cmake: ${name}`,
    command: `cmake --build build --target ${name}`,
    cwd: 'build',
    group: 'build',
  }));
}

/**
 * Minimal reader for a `[table.sub]` block of `key = "value"` pairs inside a
 * TOML file. Only used for pyproject's `scripts` table, so it deliberately
 * ignores every other TOML construct rather than pretending to be a parser.
 */
function parseTomlStringTable(text: string | null, dottedKey: string): [string, string][] {
  if (!text) return [];
  const out: [string, string][] = [];
  let active = false;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (line.startsWith('[')) {
      const header = line.replace(/^\[+\s*/, '').replace(/\s*\]+$/, '');
      active = header === dottedKey;
      continue;
    }
    if (!active) continue;
    const m = /^([A-Za-z0-9_.-]+)\s*=\s*"(.*)"\s*$/.exec(line);
    if (m) out.push([m[1], m[2]]);
  }
  return out;
}

/** Detect genuine run/debug configurations for a project by reading the
 *  manifests that actually exist. Sources are merged by label (first writer
 *  wins for `command`, later ones only fill in a missing `cwd`/`group`), so a
 *  project with both `Cargo.toml` and a `Makefile` never lists `test` twice. */
export async function detectTasks(projectRoot: string): Promise<TaskDef[]> {
  const root = projectRoot.replace(/[\\/]+$/, '');
  const read = (rel: string) => readTextFile(joinPath(root, rel));
  const has = (rel: string) => pathExists(joinPath(root, rel));

  const [cargoToml, packageJson, goMod, pyproject, makefile, cmake, pom, gradleSettings, composer] =
    await Promise.all([
      read('Cargo.toml'),
      read('package.json'),
      read('go.mod'),
      read('pyproject.toml'),
      read('Makefile'),
      read('CMakeLists.txt'),
      read('pom.xml'),
      read('settings.gradle'),
      read('composer.json'),
    ]);

  // A manifest that could not be READ (missing) must not seed tasks: only a
  // file we actually parsed may contribute commands.
  const detected: TaskDef[] = [];

  if (packageJson !== null) {
    const lockfiles = await Promise.all([
      has('pnpm-lock.yaml'),
      has('yarn.lock'),
      has('package-lock.json'),
    ]);
    const packageManager = lockfiles[0] ? 'pnpm' : lockfiles[1] ? 'yarn' : 'npm';
    detected.push(...detectNodeScripts(packageJson, packageManager));
  }

  if (cargoToml !== null) {
    detected.push(
      { label: 'build', command: 'cargo build', group: 'build' },
      { label: 'test', command: 'cargo test', group: 'test' },
      { label: 'check', command: 'cargo check', group: 'build' },
      ...detectCargoTargets(cargoToml),
    );
  }

  if (goMod !== null) {
    detected.push(
      { label: 'build: go', command: 'go build ./...', group: 'build' },
      { label: 'test: go', command: 'go test ./...', group: 'test' },
      ...detectGoTargets(await has('main.go')),
    );
  }

  if (pyproject !== null || (await has('requirements.txt'))) {
    const pytestish =
      pyproject !== null ||
      (await has('pytest.ini')) ||
      (await has('conftest.py')) ||
      (await has('requirements.txt'));
    detected.push(...detectPythonTasks(pyproject, pytestish));
  }

  if (pom !== null) detected.push(...detectMavenModules(pom));

  if ((await has('build.gradle')) || (await has('build.gradle.kts'))) {
    detected.push(...detectGradleTasks(gradleSettings));
  }

  if (composer !== null) {
    detected.push(
      ...detectComposerTasks(
        composer,
        (await has('phpunit.xml')) || (await has('phpunit.xml.dist')),
      ),
    );
  }

  if (makefile !== null) detected.push(...detectMakeTargets(makefile));
  if (cmake !== null) detected.push(...detectCMakeTargets(cmake));

  return mergeTasks(detected);
}

/**
 * Merge by label: identical task names from different sources collapse into
 * one entry instead of stacking duplicates in the picker.
 */
export function mergeTasks(tasks: TaskDef[]): TaskDef[] {
  const byLabel = new Map<string, TaskDef>();
  for (const task of tasks) {
    const label = task.label.trim();
    if (!label || !task.command.trim()) continue;
    const existing = byLabel.get(label);
    if (!existing) {
      byLabel.set(label, { ...task, label });
      continue;
    }
    byLabel.set(label, {
      ...existing,
      command: existing.command || task.command,
      cwd: existing.cwd ?? task.cwd ?? null,
      shell: existing.shell ?? task.shell ?? null,
      group: existing.group ?? task.group ?? null,
    });
  }
  return [...byLabel.values()];
}

/**
 * Ensure `.haru/tasks.json` exists, seeding it from configurations genuinely
 * detected in the project when missing. Returns the file path either way.
 */
export async function ensureTasksFile(projectRoot: string): Promise<string> {
  const file = tasksFilePath(projectRoot);
  if (await pathExists(file)) return file;
  const tasks = await detectTasks(projectRoot);
  // Never write a placeholder: an empty list is honest and the user edits the
  // file (or the command palette tells them it is empty).
  await tasksSave(projectRoot, tasks);
  return file;
}

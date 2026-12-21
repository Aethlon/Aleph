// `.vscode/launch.json` - read, merge, write.
//
// The file is JSONC in every real project (`//` comments and trailing commas
// are legal in VS Code and are how every tutorial writes it), so
// `JSON.parse` on the raw text is wrong roughly half the time. `stripJsonc`
// below is a proper scanner - it tracks string state, so a `//` inside
// `"https://x"` is preserved - and only then is the result handed to
// `JSON.parse`.
//
// Clobbering policy. `launch.json` is a source file the user edits and often
// commits. Haru writes it in exactly one situation: the user asked to save a
// launch configuration from the debug view. Even then:
//   - an ABSENT file is created from the default, no prompt needed;
//   - an existing file is NEVER written without a backup of its exact bytes
//     beside it first, and never without the caller passing `force`.
//
// The IO layer is injected rather than imported so the whole read/merge/write
// path is testable without a Tauri backend, and so this module stays free of
// store imports (it must not drag `haruStore` into a test).

import type { DapLaunchConfig } from '../api/dap';

/** Where the file lives, relative to the project root. */
export const LAUNCH_JSON_RELATIVE = '.vscode/launch.json';

/**
 * HARU-specific alternative to {@link LAUNCH_JSON_RELATIVE}, matching the
 * `.haru/tasks.json` convention already used for project-scoped settings
 * (`backend/src/task_defs.rs:54`, `lib/api/tasks.ts:64`). It is the FALLBACK,
 * not a replacement: `.vscode/launch.json` is read first because it is what
 * every existing project already ships and what a user coming from VS Code
 * expects Haru to honour. A project that has neither gets one created at the
 * `.vscode` path, which is the path other tools also read.
 */
export const HARU_LAUNCH_JSON_RELATIVE = '.haru/launch.json';

/** Read order. First hit wins; the write path uses the file that was read. */
export const LAUNCH_JSON_RELATIVES: readonly string[] = [
  LAUNCH_JSON_RELATIVE,
  HARU_LAUNCH_JSON_RELATIVE,
];

/** Suffix for the byte-exact copy taken before an overwrite. */
export const LAUNCH_BACKUP_SUFFIX = '.haru-backup';

/** Top-level `version` VS Code expects. */
export const LAUNCH_JSON_VERSION = 0;

/** The IO surface this module needs. Implemented by the caller. */
export interface LaunchFileSystem {
  exists(path: string): Promise<boolean>;
  read(path: string): Promise<string>;
  write(path: string, content: string): Promise<void>;
  mkdir(path: string): Promise<void>;
  /** Optional: used only to pick a backup name that does not overwrite one. */
  readIfExists?(path: string): Promise<string | null>;
}

export interface LaunchConfigFile {
  /** Absolute path of the file. */
  path: string;
  exists: boolean;
  /** False when the file exists but is not parseable as a launch document. */
  valid: boolean;
  version: number;
  configs: DapLaunchConfig[];
  /** Human-readable reason, present only when `valid` is false. */
  error?: string;
  /** True when there is no file yet and `configs` is the synthesised default. */
  synthesized: boolean;
}

export type LaunchWriteRefusal =
  /** The file exists and the caller did not pass `force`. */
  | 'exists'
  /** The file exists, `force` was given, but its bytes could not be read. */
  | 'unreadable';

export interface LaunchWriteResult {
  ok: boolean;
  path: string;
  refusal?: LaunchWriteRefusal;
  /** What the UI should say, ready to display. */
  message?: string;
  /** Where the previous bytes were copied. Present on every overwrite. */
  backupPath?: string;
  /** True when the file was newly created rather than replaced. */
  created: boolean;
}

// -- Path helpers -------------------------------------------------------------

/** Join a project root with `.vscode/launch.json` using the host separator. */
export function launchJsonPath(projectRoot: string): string {
  return launchJsonPathFor(projectRoot, LAUNCH_JSON_RELATIVE);
}

/** Join a project root with any `dir/file` relative path, host separator. */
export function launchJsonPathFor(projectRoot: string, relative: string): string {
  const root = projectRoot.replace(/[\\/]+$/, '');
  return joinPath(root, relative.split('/').join(detectSep()));
}

export function launchJsonDir(projectRoot: string): string {
  return launchJsonDirFor(projectRoot, LAUNCH_JSON_RELATIVE);
}

/** The directory portion of `relative`, relative to the project root. */
export function launchJsonDirFor(projectRoot: string, relative: string): string {
  const root = projectRoot.replace(/[\\/]+$/, '');
  return joinPath(root, relative.split('/').slice(0, -1).join(detectSep()));
}

/**
 * Which of the known relative paths `path` is, or null when it is some other
 * file. Lets a caller that read a launch document write back into the same one
 * instead of creating a sibling at the default location.
 */
export function launchRelativeFor(projectRoot: string, path: string): string | null {
  const norm = path.replace(/\\/g, '/').toLowerCase();
  const root = projectRoot.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
  for (const relative of LAUNCH_JSON_RELATIVES) {
    if (norm === `${root}/${relative}`.toLowerCase()) return relative;
  }
  return null;
}

/** Paths are built with the host separator so `fs_*` scope checks match. */
function detectSep(): string {
  if (typeof navigator !== 'undefined' && navigator.userAgent.includes('Windows')) return '\\';
  return '/';
}

function joinPath(dir: string, name: string): string {
  return `${dir.replace(/[\\/]+$/, '')}${detectSep()}${name}`;
}

// -- JSONC -------------------------------------------------------------------

/**
 * Remove `//` and block comments and trailing commas from JSONC, without
 * touching string contents. Scanning is required: a regex replace would eat
 * the `//` in `"path": "https://example.com"`.
 */
export function stripJsonc(text: string): string {
  const src = text ?? '';
  let out = '';
  let i = 0;
  let inString = false;
  let inLine = false;
  let inBlock = false;

  while (i < src.length) {
    const ch = src[i];
    const next = src[i + 1];

    if (inLine) {
      if (ch === '\n') {
        inLine = false;
        out += ch;
      }
      i += 1;
      continue;
    }
    if (inBlock) {
      if (ch === '*' && next === '/') {
        inBlock = false;
        i += 2;
        continue;
      }
      if (ch === '\n') out += ch;
      i += 1;
      continue;
    }
    if (inString) {
      out += ch;
      if (ch === '\\') {
        out += next ?? '';
        i += 2;
        continue;
      }
      if (ch === '"') inString = false;
      i += 1;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      i += 1;
      continue;
    }
    if (ch === '/' && next === '/') {
      inLine = true;
      i += 2;
      continue;
    }
    if (ch === '/' && next === '*') {
      inBlock = true;
      i += 2;
      continue;
    }
    out += ch;
    i += 1;
  }

  return stripTrailingCommas(out);
}

/** `,` before `}` or `]` is legal JSONC and illegal JSON. */
export function stripTrailingCommas(text: string): string {
  const src = text ?? '';
  let out = '';
  let inString = false;
  for (let i = 0; i < src.length; i += 1) {
    const ch = src[i];
    if (inString) {
      out += ch;
      if (ch === '\\') {
        out += src[i + 1] ?? '';
        i += 1;
        continue;
      }
      if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') {
      inString = true;
      out += ch;
      continue;
    }
    if (ch === ',') {
      let j = i + 1;
      while (j < src.length && /\s/.test(src[j])) j += 1;
      if (src[j] === '}' || src[j] === ']') continue; // drop the comma
    }
    out += ch;
  }
  return out;
}

// -- Parse / serialise -------------------------------------------------------

export interface ParsedLaunch {
  ok: boolean;
  version: number;
  configs: DapLaunchConfig[];
  error?: string;
  /**
   * Every top-level key that is neither `version` nor `configurations`:
   * VS Code's `compounds`, `inputs`, `presentation`, hand-written notes.
   *
   * This exists because dropping them is silent data loss. A writer that emits
   * only the two keys it knows about takes `compounds` (and every
   * `inputs.x` prompt a preLaunchTask depends on) with it, and nothing in the
   * file says so.
   */
  rest: Record<string, unknown>;
}

function isConfigObject(v: unknown): v is DapLaunchConfig {
  return (
    typeof v === 'object' &&
    v !== null &&
    !Array.isArray(v) &&
    typeof (v as { type?: unknown }).type === 'string'
  );
}

/**
 * Parse launch.json text (JSONC). A missing `configurations` array is NOT an
 * error - `{ "version": 0 }` is a legal, if empty, launch file.
 */
export function parseLaunchConfigText(text: string): ParsedLaunch {
  const trimmed = (text ?? '').trim();
  if (!trimmed) return { ok: true, version: LAUNCH_JSON_VERSION, configs: [], rest: {} };
  let raw: unknown;
  try {
    raw = JSON.parse(stripJsonc(trimmed));
  } catch (e) {
    return {
      ok: false,
      version: LAUNCH_JSON_VERSION,
      configs: [],
      error: e instanceof Error ? e.message : String(e),
      rest: {},
    };
  }
  return parseLaunchValue(raw);
}

/** Same as {@link parseLaunchConfigText} for an already-parsed value. */
export function parseLaunchValue(raw: unknown): ParsedLaunch {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) {
    return {
      ok: false,
      version: LAUNCH_JSON_VERSION,
      configs: [],
      error: 'launch.json must be an object',
      rest: {},
    };
  }
  const obj = raw as Record<string, unknown>;
  const version = typeof obj.version === 'number' ? obj.version : LAUNCH_JSON_VERSION;
  const arr = obj.configurations;
  if (arr !== undefined && !Array.isArray(arr)) {
    return { ok: false, version, configs: [], error: '"configurations" must be an array', rest: {} };
  }
  const configs = (Array.isArray(arr) ? arr : []).filter(isConfigObject);
  // Everything we do not own, captured so a write can hand it straight back.
  const rest: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(obj)) {
    if (key === 'version' || key === 'configurations') continue;
    rest[key] = value;
  }
  // Note the split: `version` is normalized to a number (a string
  // `"0.2.0"` is legal in the wild and every tool accepts it), while every
  // other key is carried across byte-for-byte in value and type. Only the keys
  // we actually interpret are the ones we are allowed to reinterpret.
  return { ok: true, version, configs, rest };
}

/**
 * Re-emit a launch document. Unknown top-level keys (VS Code's `compounds`,
 * `inputs`, `presentation`, hand-rolled notes) are round-tripped when the
 * caller passes them as `rest`, and the two keys we own are written first so
 * the file reads the way people expect.
 */
export function serializeLaunchConfig(
  configs: DapLaunchConfig[],
  version: number = LAUNCH_JSON_VERSION,
  rest: Record<string, unknown> = {},
): string {
  const doc = { version, configurations: configs, ...rest } as Record<string, unknown>;
  return `${JSON.stringify(doc, null, 2)}\n`;
}

// -- Defaults ----------------------------------------------------------------

/** Extension -> backend adapter id. Mirrors `adapterForFile` in debugStore. */
export function adapterForExtension(path: string): string | null {
  const ext = (/\.([A-Za-z0-9]+)$/.exec(path ?? '')?.[1] ?? '').toLowerCase();
  switch (ext) {
    case 'ts':
    case 'tsx':
    case 'js':
    case 'jsx':
    case 'mjs':
    case 'cjs':
      return 'node';
    case 'py':
      return 'python';
    case 'rs':
      return 'lldb';
    case 'go':
      return 'delve';
    default:
      return null;
  }
}

/** Candidate entry points probed when nothing is open in the editor. */
const DEFAULT_PROGRAMS: { file: string; type: string }[] = [
  { file: 'main.py', type: 'python' },
  { file: 'app.py', type: 'python' },
  { file: 'src/main.py', type: 'python' },
  { file: 'index.js', type: 'node' },
  { file: 'src/index.js', type: 'node' },
  { file: 'index.ts', type: 'node' },
  { file: 'src/index.ts', type: 'node' },
  { file: 'src/main.go', type: 'delve' },
  { file: 'main.go', type: 'delve' },
  { file: 'src/main.rs', type: 'lldb' },
  { file: 'src/main.c', type: 'lldb' },
];

/**
 * The configuration Haru would create for this project when no launch.json
 * exists. `program` is left as a workspace-relative path with `${workspaceFolder}`
 * when the file is not there yet, so the file that gets created is still a
 * valid - merely unverified - launch document.
 *
 * The `${workspaceFolder}` tokens below are the ON-DISK spelling and are
 * expanded by `variables.ts` before anything reaches the adapter; the backend
 * forwards the configuration verbatim, so a literal token would otherwise be
 * the `cwd` the debuggee runs in.
 */
export function defaultLaunchConfig(
  projectRoot: string,
  program?: string,
): DapLaunchConfig {
  const abs = program ? absolutize(projectRoot, program) : null;
  const type = abs ? adapterForExtension(abs) : null;
  if (abs && type) {
    return {
      name: `Debug ${basename(abs)}`,
      type,
      request: 'launch',
      program: relativeToRoot(projectRoot, abs),
      args: [],
      cwd: '${workspaceFolder}',
      stopOnEntry: false,
    };
  }
  const candidate = DEFAULT_PROGRAMS[0];
  return {
    name: `Debug ${candidate.file}`,
    type: candidate.type,
    request: 'launch',
    program: candidate.file,
    args: [],
    cwd: '${workspaceFolder}',
    stopOnEntry: false,
  };
}

/** Probe the project for a real entry point. Returns undefined when none. */
export async function detectEntryPoint(
  projectRoot: string,
  fs: Pick<LaunchFileSystem, 'exists'>,
): Promise<{ file: string; type: string } | undefined> {
  for (const candidate of DEFAULT_PROGRAMS) {
    if (await fs.exists(joinPath(projectRoot, candidate.file))) return candidate;
  }
  return undefined;
}

export function absolutize(projectRoot: string, file: string): string {
  const f = file.replace(/[\\/]+$/, '');
  if (/^[A-Za-z]:[\\/]/.test(f) || f.startsWith('/') || f.startsWith('\\\\')) return f;
  return joinPath(projectRoot, f);
}

export function basename(path: string): string {
  return (path.split(/[\\/]/).pop() ?? path);
}

/** Project-relative, `${workspaceFolder}`-prefixed, forward slashes. */
export function relativeToRoot(projectRoot: string, path: string): string {
  const root = projectRoot.replace(/[\\/]+$/, '');
  const p = absolutize(root, path).replace(/\\/g, '/');
  const r = root.replace(/\\/g, '/');
  if (p.startsWith(`${r}/`)) return `\${workspaceFolder}/${p.slice(r.length + 1)}`;
  return p;
}

// -- Read --------------------------------------------------------------------

/**
 * Read the project launch document.
 *
 * `.vscode/launch.json` is tried first and `.haru/launch.json` second, so a
 * project that ships the VS Code file (nearly all of them, and the only one
 * Haru's users already know) is picked up, and a project that has migrated to
 * the HARU-specific name is picked up too. `path` reports which one answered,
 * so a write can go back to the same file instead of creating a second one.
 *
 * Absent file ? `exists: false`, `synthesized: true`, and `configs` holds the
 * default that a subsequent write would create. Nothing is written here: a
 * read must never mutate the user's project.
 */
export async function readLaunchConfigFile(
  projectRoot: string,
  fs: LaunchFileSystem,
  program?: string,
): Promise<LaunchConfigFile> {
  let path = launchJsonPath(projectRoot);
  let exists = false;
  for (const relative of LAUNCH_JSON_RELATIVES) {
    const candidate = launchJsonPathFor(projectRoot, relative);
    if (await fs.exists(candidate)) {
      path = candidate;
      exists = true;
      break;
    }
  }
  if (!exists) {
    return {
      path,
      exists: false,
      valid: true,
      version: LAUNCH_JSON_VERSION,
      configs: [defaultLaunchConfig(projectRoot, program)],
      synthesized: true,
    };
  }
  let text: string;
  try {
    text = await fs.read(path);
  } catch (e) {
    return {
      path,
      exists: true,
      valid: false,
      version: LAUNCH_JSON_VERSION,
      configs: [],
      error: e instanceof Error ? e.message : String(e),
      synthesized: false,
    };
  }
  const parsed = parseLaunchConfigText(text);
  return {
    path,
    exists: true,
    valid: parsed.ok,
    version: parsed.version,
    configs: parsed.configs,
    error: parsed.error,
    synthesized: false,
  };
}

// -- Merge -------------------------------------------------------------------

/**
 * Upsert by `name`. An existing entry with the same name is REPLACED (that is
 * what "save my edits" means); every other entry keeps its order and its
 * adapter-specific keys. A config with no name is appended.
 */
export function mergeLaunchConfig(
  existing: readonly DapLaunchConfig[],
  next: DapLaunchConfig,
): DapLaunchConfig[] {
  const name = typeof next.name === 'string' ? next.name.trim() : '';
  if (!name) return [...existing, next];
  const idx = existing.findIndex((c) => typeof c.name === 'string' && c.name.trim() === name);
  if (idx === -1) return [...existing, next];
  const out = [...existing];
  out[idx] = next;
  return out;
}

// -- Write -------------------------------------------------------------------

/** First free `<path>.haru-backup[N]`; N=0 is the plain suffix. */
export async function pickBackupPath(path: string, fs: LaunchFileSystem): Promise<string> {
  const plain = `${path}${LAUNCH_BACKUP_SUFFIX}`;
  const taken = async (p: string): Promise<boolean> => {
    if (fs.readIfExists) return (await fs.readIfExists(p)) !== null;
    return fs.exists(p);
  };
  if (!(await taken(plain))) return plain;
  for (let n = 1; n < 100; n += 1) {
    const candidate = `${plain}${n}`;
    if (!(await taken(candidate))) return candidate;
  }
  return `${plain}${Date.now().toString(36)}`;
}

/**
 * Write `config` into the project's launch.json.
 *
 * Refuses (and touches nothing) when the file already exists and `force` was
 * not set - `refusal: 'exists'`. With `force`, the previous bytes are copied
 * to a fresh backup path FIRST and that path is reported back, so the caller
 * can tell the user exactly where the old file went.
 */
export async function writeLaunchConfigFile(
  projectRoot: string,
  config: DapLaunchConfig,
  fs: LaunchFileSystem,
  options: { force?: boolean; program?: string; relative?: string } = {},
): Promise<LaunchWriteResult> {
  // `relative` lets the caller write back into the file the READ actually
  // found (`.haru/launch.json` when that is where the project keeps them)
  // instead of silently creating a second, empty `.vscode/launch.json`.
  const relative = options.relative ?? LAUNCH_JSON_RELATIVE;
  const path = launchJsonPathFor(projectRoot, relative);
  const exists = await fs.exists(path);

  if (exists && !options.force) {
    return {
      ok: false,
      path,
      refusal: 'exists',
      message:
        'launch.json already exists in this project. Saving over it needs an explicit overwrite, which first copies the current file to a .haru-backup beside it.',
      created: false,
    };
  }

  let body = serializeLaunchConfig([config], LAUNCH_JSON_VERSION);
  let backupPath: string | undefined;

  if (exists) {
    let previous: string | null = null;
    try {
      previous = fs.readIfExists ? await fs.readIfExists(path) : await fs.read(path);
    } catch (e) {
      return {
        ok: false,
        path,
        refusal: 'unreadable',
        message: `Refusing to overwrite launch.json: it exists but could not be read (${e instanceof Error ? e.message : String(e)}).`,
        created: false,
      };
    }
    if (previous === null) {
      return {
        ok: false,
        path,
        refusal: 'unreadable',
        message: 'Refusing to overwrite launch.json: it exists but could not be read.',
        created: false,
      };
    }
    const parsed = parseLaunchConfigText(previous);
    if (parsed.ok) {
      // Preserve the user's other configurations AND every top-level key we do
      // not own. `parsed.rest` carries `compounds` / `inputs` / `presentation`;
      // dropping it here used to delete them silently on every save, which is
      // the data loss this file's own doc comment claimed was impossible.
      body = serializeLaunchConfig(
        mergeLaunchConfig(parsed.configs, config),
        parsed.version,
        parsed.rest,
      );
    }
    // `force` was explicit and the file does not parse: the user's bytes are
    // replaced, but they are in `backupPath` and the caller is told so.
    backupPath = await pickBackupPath(path, fs);
    await fs.write(backupPath, previous);
  }

  await fs.mkdir(launchJsonDirFor(projectRoot, relative));
  await fs.write(path, body);
  return { ok: true, path, backupPath, created: !exists };
}

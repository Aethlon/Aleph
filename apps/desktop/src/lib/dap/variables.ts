// `${...}` substitution for launch configurations.
//
// WHY THIS EXISTS: `defaultLaunchConfig` in `launchConfig.ts` emits
// `cwd: "${workspaceFolder}"` and a `${workspaceFolder}`-prefixed `program`.
// That is the correct on-disk spelling — it is what a committed launch.json
// looks like — but the DAP wire wants real paths, and this backend forwards the
// configuration to the adapter verbatim (`backend/src/dap/mod.rs:187-218`,
// `#[serde(flatten)] extra`). So every configuration, wherever it came from, is
// expanded here on the way out. There is no `${...}` resolver elsewhere in the
// repo, which is why the literal token used to reach debugpy.
//
// Rules this implements:
//   - An UNKNOWN token is left exactly as written. Blanking it to an empty
//     string turns `--config ${myFlag}` into `--config ` and silently changes
//     what the debuggee does; leaving it keeps the token visible in whatever
//     the adapter prints, which is diagnosable. Same for a known token whose
//     value is unavailable (no active file -> `${file}`).
//   - Only VALUES are expanded. Object keys are never touched, so an `env` map
//     whose key is a variable name survives.
//   - `name` is never expanded: it is the label the picker shows and the key
//     `mergeLaunchConfig` upserts by, so expanding it would let two rows
//     collapse into one after a reload.

import type { DapLaunchConfig } from '../api/dap';

/** Everything the resolver can see. Every field is optional on purpose. */
export interface LaunchVariableContext {
  /** Absolute project root. */
  workspaceFolder?: string;
  /** Absolute path of the file in the active editor. */
  file?: string;
  /** Working directory, when the configuration or the UI names one. */
  cwd?: string;
  /** Environment for `${env:NAME}`. */
  env?: Record<string, string>;
}

/** A `${name}` or `${name:argument}` reference. */
const TOKEN = /\$\{([A-Za-z_][A-Za-z0-9_]*)(?::([^}]*))?\}/g;

/** Keys whose string value is a label, not a path. */
const LABEL_KEYS = new Set(['name']);

/** Path separator the same way `launchConfig.ts` decides it (host-dependent). */
function pathSeparator(): string {
  if (typeof navigator !== 'undefined' && navigator.userAgent.includes('Windows')) return '\\';
  return '/';
}

/** Last path segment, tolerating either separator and a trailing one. */
function baseName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  return trimmed.split(/[\\/]/).pop() ?? trimmed;
}

/** Everything before the last separator. */
function dirName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  const cut = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'));
  if (cut < 0) return '';
  return trimmed.slice(0, cut);
}

/** Drop a trailing `.py` / `.d.ts` alike extension. */
function stripExtension(name: string): string {
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(0, dot) : name;
}

/**
 * Resolve one token, or `undefined` when this build cannot resolve it. The
 * caller turns `undefined` back into the original text.
 */
function resolveToken(
  name: string,
  arg: string | undefined,
  ctx: LaunchVariableContext,
): string | undefined {
  const root = ctx.workspaceFolder;
  const file = ctx.file;
  switch (name) {
    case 'workspaceFolder':
      return root;
    case 'workspaceFolderBasename':
      return root ? baseName(root) : undefined;
    case 'file':
      return file;
    case 'fileBasename':
      return file ? baseName(file) : undefined;
    case 'fileBasenameNoExtension': {
      const base = file ? baseName(file) : undefined;
      return base === undefined ? undefined : stripExtension(base);
    }
    case 'fileDirname':
      return file ? dirName(file) : undefined;
    case 'fileDirnameBasename': {
      const dir = file ? dirName(file) : undefined;
      return dir === undefined ? undefined : baseName(dir);
    }
    case 'cwd':
      // `${cwd}` with no explicit cwd means the workspace, which is what the
      // synthesized default asks for.
      return ctx.cwd ?? root;
    case 'env': {
      if (arg === undefined) return undefined;
      return ctx.env?.[arg];
    }
    case 'pathSeparator':
      return pathSeparator();
    default:
      return undefined;
  }
}

/**
 * Expand every `${...}` token in `input`. Unknown or unavailable tokens survive
 * verbatim.
 */
export function substituteVariables(input: string, ctx: LaunchVariableContext): string {
  const text = input ?? '';
  if (!text.includes('${')) return text;
  return text.replace(TOKEN, (whole, name: string, arg: string | undefined) => {
    const value = resolveToken(name, arg, ctx);
    return value === undefined ? whole : value;
  });
}

/** True when the string still holds a token this resolver could not expand. */
export function hasUnresolvedVariables(input: string): boolean {
  return /\$[A-Za-z{]/.test(input ?? '');
}

function substituteDeep(value: unknown, ctx: LaunchVariableContext, key?: string): unknown {
  if (typeof value === 'string') {
    if (key && LABEL_KEYS.has(key)) return value;
    return substituteVariables(value, ctx);
  }
  if (Array.isArray(value)) return value.map((v) => substituteDeep(v, ctx));
  if (value && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      out[k] = substituteDeep(v, ctx, k);
    }
    return out;
  }
  return value;
}

/**
 * Expand a whole configuration: `program`, `cwd`, `runtimeExecutable`,
 * `envFile`, every entry of `args` / `runtimeArgs`, every value of `env`, and
 * any adapter-specific key a user's launch.json happens to carry. Returns a new
 * object; the input is not touched, because it is the caller's remembered copy
 * for Restart.
 *
 * Adapter-specific keys are expanded on purpose: `justMyCode` is a boolean and
 * is unaffected, but a `pythonPath` / `module` / `webRoot` written as
 * `${workspaceFolder}/...` is exactly what needs resolving, and a token this
 * resolver does not know is returned untouched either way.
 */
export function resolveLaunchConfig<T extends DapLaunchConfig>(config: T, ctx: LaunchVariableContext): T {
  return substituteDeep(config, ctx) as T;
}

/** Convenience: resolve `cwd` against the workspace when it is itself a token. */
export function resolveCwd(cwd: string | undefined, ctx: LaunchVariableContext): string | undefined {
  if (!cwd) return undefined;
  return substituteVariables(cwd, ctx);
}
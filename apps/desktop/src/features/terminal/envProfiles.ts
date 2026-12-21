// Per-task environment and command profiles.
//
// A "task" here is something a person runs over and over in this project:
// `cargo check --all-targets`, `pytest -q tests/e2e`, `npx vitest run`. It
// always wants the same command, and it very often wants the same environment
// with it - `RUST_LOG=debug`, `NODE_ENV=test`, `PYTHONPATH=src`, a `VENV` the
// repo does not activate by itself. Typing both into a shell every time is the
// thing this removes.
//
// The seeds are the validators the backend ALREADY runs, so a profile here is
// the same check the agent harness performs, in a pane you can watch:
//   backend/src/validator/cargo.rs   ? `cargo check --message-format=json`
//   backend/src/validator/pytest.rs  ? `pytest -q`
//   backend/src/validator/vitest.rs  ? `npx vitest run --reporter=json`
//   backend/src/validator/tsc.rs     ? `npx tsc --noEmit`
//   backend/src/validator/eslint.rs  ? `npx eslint --format=json .`
// The machine-readable flags (`--message-format=json`, `--reporter=json`,
// `--format=json`) are dropped: they exist so the backend can parse output, and
// they replace a human-watched run with a wall of JSON. Everything else is kept
// verbatim, so a profile and the validator are the same command.
//
// Storage is per project, in localStorage under the feature's own `haru:` key
// namespace - the same channel the split layout uses. That is deliberate: a
// profile is IDE configuration, not workspace data, so it does not belong in the
// project database, and adding a table plus four Tauri commands for it would
// put a migration in the path of a feature that has no data worth migrating.

/** The validators `backend/src/validator/` implements. */
export type ValidatorId = 'cargo' | 'pytest' | 'vitest' | 'tsc' | 'eslint';

export interface ValidatorSeed {
  id: ValidatorId;
  label: string;
  /** What the backend runs, without its machine-readable output flags. */
  command: string;
  /** Marker files whose presence means "this project uses that tool". */
  markers: string[];
  /** Environment the tool needs, relative to the project root. */
  env: Record<string, string>;
  /** Subdirectory the command runs in, relative to the project root. */
  subdir: string;
  /** Second command the backend falls back to, when the first is unavailable. */
  fallbackCommand?: string;
}

export const VALIDATORS: readonly ValidatorSeed[] = [
  {
    id: 'cargo',
    label: 'Rust — cargo check',
    command: 'cargo check',
    markers: ['Cargo.toml'],
    env: {},
    subdir: '',
  },
  {
    id: 'vitest',
    label: 'JavaScript — vitest',
    // `vitest.rs` prefers `npx vitest run --reporter=json` and falls back to
    // `npm test -- --watch=false`; the JSON reporter is dropped here.
    command: 'npx vitest run',
    fallbackCommand: 'npm test -- --watch=false',
    markers: ['package.json'],
    env: { NODE_ENV: 'test' },
    subdir: '',
  },
  {
    id: 'tsc',
    label: 'TypeScript — tsc',
    command: 'npx tsc --noEmit',
    markers: ['package.json', 'tsconfig.json'],
    env: {},
    subdir: '',
  },
  {
    id: 'eslint',
    label: 'JavaScript — eslint',
    command: 'npx eslint .',
    markers: ['package.json', '.eslintrc.json', 'eslint.config.js', 'eslint.config.mjs'],
    env: {},
    subdir: '',
  },
  {
    id: 'pytest',
    label: 'Python — pytest',
    command: 'pytest -q',
    markers: ['pyproject.toml', 'pytest.ini', 'setup.cfg', 'requirements.txt'],
    env: { PYTHONPATH: 'src' },
    subdir: '',
  },
];

// -- the profile -------------------------------------------------------------

export interface EnvVar {
  key: string;
  value: string;
}

export interface TaskEnvProfile {
  id: string;
  /** Plain sentence, lowercase unless it is a proper noun. */
  name: string;
  /** The validator this was seeded from; null for a hand-written profile. */
  validator: ValidatorId | null;
  /** The command line, run inside the shell. */
  command: string;
  /** Environment overrides, kept sorted by key. */
  env: EnvVar[];
  /** Working directory relative to the project root. '' is the root. */
  subdir: string;
}

/** A POSIX-portable environment variable name. Windows accepts more, but the
 *  restriction costs nothing and a name that cannot be a variable is a typo. */
const ENV_KEY = /^[A-Za-z_][A-Za-z0-9_]*$/;

export const MAX_PROFILES_PER_PROJECT = 24;

/** Normalise `KEY=VALUE` pairs: valid keys only, last write wins, sorted. */
export function normalizeEnvEntries(raw: unknown): EnvVar[] {
  const map = new Map<string, string>();
  const push = (key: unknown, value: unknown) => {
    if (typeof key !== 'string') return;
    const k = key.trim();
    if (!ENV_KEY.test(k)) return;
    map.set(k, typeof value === 'string' ? value : String(value ?? ''));
  };
  const pushText = (entry: string) => {
    const at = entry.indexOf('=');
    // No `=` is a malformed assignment, not a boolean flag - drop it rather
    // than inventing a value the user never wrote.
    if (at <= 0) return;
    push(entry.slice(0, at), entry.slice(at + 1));
  };

  if (Array.isArray(raw)) {
    for (const entry of raw) {
      if (typeof entry === 'string') pushText(entry);
      else if (entry && typeof entry === 'object') {
        push((entry as EnvVar).key, (entry as EnvVar).value);
      }
    }
  } else if (typeof raw === 'string') {
    for (const line of raw.split(/[\r\n]+/)) pushText(line.trim());
  } else if (raw && typeof raw === 'object') {
    for (const [key, value] of Object.entries(raw as Record<string, unknown>)) push(key, value);
  }

  return [...map.entries()].map(([key, value]) => ({ key, value })).sort((a, b) => a.key.localeCompare(b.key));
}

/** `KEY=VALUE`, the form `terminal_create` takes. */
export function envProfileToArray(profile: TaskEnvProfile): string[] {
  return profile.env.map((entry) => `${entry.key}=${entry.value}`);
}

/** A relative subdirectory, cleaned: no leading slash, no `.` hops above root. */
export function normalizeSubdir(subdir: unknown): string {
  if (typeof subdir !== 'string') return '';
  const cleaned = subdir
    .trim()
    .replace(/\\/g, '/')
    .replace(/^\/+/, '')
    .split('/')
    .filter((part) => part && part !== '.')
    .reduce<string[]>((acc, part) => {
      if (part === '..') acc.pop();
      else acc.push(part);
      return acc;
    }, []);
  return cleaned.join('/');
}

/** The directory a profile runs in, as an absolute path. */
export function profileCwd(profile: TaskEnvProfile, projectPath: string): string {
  const subdir = normalizeSubdir(profile.subdir);
  if (!subdir || !projectPath) return projectPath || '';
  return `${projectPath.replace(/[\\/]+$/, '')}/${subdir}`;
}

/**
 * Validate an arbitrary value into a profile, or null when it is unusable.
 *
 * Strict about the things a bad value would break silently and forgiving about
 * the rest: a profile with no command is dropped (it would open a shell and do
 * nothing), but a profile with a name the user typed as `  check  ` is trimmed
 * and kept.
 */
export function coerceEnvProfile(raw: unknown): TaskEnvProfile | null {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  const command = typeof r.command === 'string' ? r.command.trim() : '';
  if (!command) return null;
  const validator = VALIDATORS.some((v) => v.id === r.validator) ? (r.validator as ValidatorId) : null;
  return {
    id: typeof r.id === 'string' && r.id ? r.id : `env-${Math.random().toString(36).slice(2, 8)}`,
    name: typeof r.name === 'string' && r.name.trim() ? r.name.trim() : command,
    validator,
    command,
    env: normalizeEnvEntries(r.env),
    subdir: normalizeSubdir(r.subdir),
  };
}

/** Turn raw stored rows into profiles, dropping the ones that cannot work. */
export function coerceEnvProfiles(raw: unknown): TaskEnvProfile[] {
  if (!Array.isArray(raw)) return [];
  const out: TaskEnvProfile[] = [];
  const seen = new Set<string>();
  for (const entry of raw) {
    const profile = coerceEnvProfile(entry);
    if (!profile) continue;
    // A duplicated id would make the palette's "update" action edit the wrong
    // row, so the later copy loses.
    if (seen.has(profile.id)) continue;
    seen.add(profile.id);
    out.push(profile);
    if (out.length >= MAX_PROFILES_PER_PROJECT) break;
  }
  return out;
}

// -- seeding -----------------------------------------------------------------

/** Which tools a project root has, from the marker files the seeds declare. */
export interface ProjectMarkers {
  hasFile: (name: string) => boolean;
}

/**
 * The default profile set for a project: one per validator the project actually
 * has. A repository with both `Cargo.toml` and `package.json` gets both, and
 * nothing else - a `pytest` profile in a Rust workspace is noise.
 */
export function defaultEnvProfilesFor(markers: ProjectMarkers): TaskEnvProfile[] {
  const profiles: TaskEnvProfile[] = [];
  for (const seed of VALIDATORS) {
    if (!seed.markers.some((marker) => markers.hasFile(marker))) continue;
    profiles.push({
      id: `validator:${seed.id}`,
      name: seed.label,
      validator: seed.id,
      command: seed.command,
      env: normalizeEnvEntries(seed.env),
      subdir: seed.subdir,
    });
  }
  return profiles;
}

/** The seed a profile came from, for editing its command in place. */
export function validatorSeed(id: ValidatorId | null): ValidatorSeed | null {
  if (!id) return null;
  return VALIDATORS.find((seed) => seed.id === id) ?? null;
}

/**
 * Every marker file any seed declares, de-duplicated. This is the probe set a
 * caller needs to fill in - one existence check per name, not per seed.
 */
export const MARKER_FILES: readonly string[] = [
  ...new Set(VALIDATORS.flatMap((seed) => seed.markers)),
];

/** A blank profile to fill in - the "add" path. */
export function blankEnvProfile(): TaskEnvProfile {
  return {
    id: `env-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
    name: '',
    validator: null,
    command: '',
    env: [],
    subdir: '',
  };
}

// -- per-project persistence -------------------------------------------------

const STORAGE_PREFIX = 'haru:terminal-env-profiles:';

function storageKey(projectPath: string): string {
  return `${STORAGE_PREFIX}${projectPath.replace(/\\/g, '/').toLowerCase()}`;
}

/** Read a project's profiles. A missing, unreadable or corrupt store is empty. */
export function loadEnvProfiles(projectPath: string): TaskEnvProfile[] {
  if (!projectPath) return [];
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(storageKey(projectPath));
  } catch {
    return [];
  }
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    return coerceEnvProfiles(Array.isArray(parsed) ? parsed : (parsed as { profiles?: unknown })?.profiles);
  } catch {
    return [];
  }
}

/**
 * Is a profile list STORED for this project at all?
 *
 * `loadEnvProfiles` answers `[]` for three different situations - nothing stored,
 * a corrupt blob, and a deliberately empty list - and only the first one should
 * seed. Without this, every load of a corrupt store would quietly overwrite it
 * with defaults.
 */
export function hasStoredEnvProfiles(projectPath: string): boolean {
  if (!projectPath) return false;
  try {
    return localStorage.getItem(storageKey(projectPath)) !== null;
  } catch {
    return false;
  }
}

/**
 * The profiles a project should have: whatever is stored, or the seeds for the
 * tools its root actually has - probed, stored, and returned.
 *
 * Storing matters as much as probing. The palette's "Run …" row only carries a
 * profile id, and the terminal panel re-reads the list from storage when it runs
 * one (`TerminalPanel`'s `runEnvProfileById`), so an in-memory-only seed would
 * offer a task the run path then reports as "no longer exists".
 *
 * Seeding happens only when the key is ABSENT (`hasStoredEnvProfiles`), never
 * over a stored list, and never over a stored-but-corrupt one. When the project
 * genuinely has no markers nothing is written, so a later `cargo init` still
 * gets picked up.
 */
export async function seedEnvProfilesIfAbsent(
  projectPath: string,
  probe: (absolutePath: string) => Promise<boolean>,
): Promise<TaskEnvProfile[]> {
  if (!projectPath) return [];
  const stored = loadEnvProfiles(projectPath);
  if (stored.length > 0 || hasStoredEnvProfiles(projectPath)) return stored;

  const root = projectPath.replace(/[\\/]+$/, '');
  const present = new Set<string>();
  await Promise.all(
    MARKER_FILES.map(async (name) => {
      try {
        if (await probe(`${root}/${name}`)) present.add(name);
      } catch {
        // An unreadable root is not "this tool is absent" in a way that should
        // throw; the seed just does not include it.
      }
    }),
  );

  const seeds = defaultEnvProfilesFor({ hasFile: (name) => present.has(name) });
  if (seeds.length === 0) return seeds;
  saveEnvProfiles(projectPath, seeds);
  return seeds;
}

/** Write a project's profiles, clamped to the cap. Throws are swallowed. */
export function saveEnvProfiles(projectPath: string, profiles: TaskEnvProfile[]): void {
  if (!projectPath) return;
  try {
    localStorage.setItem(
      storageKey(projectPath),
      JSON.stringify(coerceEnvProfiles(profiles).slice(0, MAX_PROFILES_PER_PROJECT)),
    );
  } catch {
    // Quota or private mode: the in-memory list is still correct.
  }
}

/** Forget a project's profiles (the "reset to defaults" path). */
export function clearEnvProfiles(projectPath: string): void {
  try {
    localStorage.removeItem(storageKey(projectPath));
  } catch {
    // ignore
  }
}

/** Add or replace one profile, keeping the list unique and ordered. */
export function upsertEnvProfile(
  profiles: TaskEnvProfile[],
  profile: TaskEnvProfile,
): TaskEnvProfile[] {
  const coerced = coerceEnvProfile(profile);
  if (!coerced) return profiles;
  const next = profiles.filter((p) => p.id !== coerced.id);
  next.push(coerced);
  return next.slice(0, MAX_PROFILES_PER_PROJECT);
}

export function removeEnvProfile(profiles: TaskEnvProfile[], id: string): TaskEnvProfile[] {
  return profiles.filter((p) => p.id !== id);
}

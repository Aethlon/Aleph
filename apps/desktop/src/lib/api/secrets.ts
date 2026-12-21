import { invoke } from '../transport';

/**
 * Secrets live in two places: the app-wide store ("global") or one project's
 * store. A project secret is only addressable with that project's root path.
 */
export type SecretScope = 'global' | 'project';

/**
 * A secret as the backend lists it. The plaintext value is never part of this
 * shape - `preview` is already masked by the backend (for example "sk-…9f2a").
 */
export interface SecretEntry {
  id: string;
  key: string;
  scope: SecretScope;
  project_dir?: string | null;
  updated_at_ms: number;
  preview: string;
}

export interface SetSecretInput {
  key: string;
  value: string;
  scope: SecretScope;
  projectDir?: string | null;
}

export interface ImportEnvInput {
  /** Path to the selected .env file. */
  dir: string;
  scope: SecretScope;
  projectDir?: string | null;
}

export interface SecretsImportResult {
  imported: number;
  skipped: number;
  errors: string[];
}

export interface EnvKeyStatus {
  key: string;
  scope: SecretScope;
  has_value: boolean;
}

export interface EnvFileKey {
  key: string;
  has_value: boolean;
}

export interface EnvFileStatus {
  name: string;
  path: string;
  keys: EnvFileKey[];
}

export interface EnvFileEntry {
  key: string;
  value: string;
}

/** Effective keys for a project (global + project), values never included. */
export function secretsEnvKeys(projectDir?: string | null): Promise<EnvKeyStatus[]> {
  return invoke<EnvKeyStatus[]>('secrets_env_keys', { projectDir: projectDir ?? null });
}

/** `.env` / `.env.*` files in a project root, with key presence only. */
export async function secretsEnvFiles(dir: string): Promise<EnvFileStatus[]> {
  return (await invoke<EnvFileStatus[] | null>('secrets_env_files', { dir })) ?? [];
}

export async function secretsEnvFileRead(path: string): Promise<EnvFileEntry[]> {
  return (await invoke<EnvFileEntry[] | null>('secrets_env_file_read', { path })) ?? [];
}

export function secretsEnvFileWrite(path: string, entries: EnvFileEntry[]): Promise<void> {
  return invoke<void>('secrets_env_file_write', { path, entries });
}

/** Global secrets carry no project directory; project secrets require one. */
function projectScopeArg(scope: SecretScope, projectDir?: string | null): string | null {
  return scope === 'project' ? projectDir ?? null : null;
}

/**
 * List stored secrets for one scope. The backend treats an omitted scope as
 * "global"; a project listing must be paired with `projectDir`.
 */
export function secretsList(
  scope?: SecretScope,
  projectDir?: string | null,
): Promise<SecretEntry[]> {
  return invoke<SecretEntry[]>('secrets_list', {
    scope: scope ?? null,
    projectDir: projectScopeArg(scope ?? 'global', projectDir),
  });
}

/** Create or replace a secret. Returns the stored entry (masked preview only). */
export function secretsSet(input: SetSecretInput): Promise<SecretEntry> {
  return invoke<SecretEntry>('secrets_set', {
    key: input.key,
    value: input.value,
    scope: input.scope,
    projectDir: projectScopeArg(input.scope, input.projectDir),
  });
}

export function secretsDelete(id: string): Promise<void> {
  return invoke<void>('secrets_delete', { id });
}

/**
 * Fetch the plaintext value. The UI must gate this behind an explicit,
 * confirmed action and keep it on screen only for a short, bounded time.
 */
export function secretsReveal(id: string): Promise<string> {
  return invoke<string>('secrets_reveal', { id });
}

/**
 * Import KEY=value pairs from a .env file into the encrypted store. The file
 * itself is only read; nothing is written back to it.
 */
export function secretsImportEnv(input: ImportEnvInput): Promise<SecretsImportResult> {
  return invoke<SecretsImportResult>('secrets_import_env', {
    dir: input.dir,
    scope: input.scope,
    projectDir: projectScopeArg(input.scope, input.projectDir),
  });
}

import { invoke } from '@tauri-apps/api/core';

/**
 * The ADE-first half of the LSP automatic-install policy.
 *
 * The setting itself lives in the IDE's `haru-lsp-settings` persisted store
 * (`store/index.ts`). The IDE owns the process-wide fallback and passes an
 * explicit policy on every `lsp_start`. The standalone agent window is the
 * launch window now, so it can be the only window that ever runs — and before
 * this module it never pushed anything. A cold agent `check_diagnostics` then
 * used the backend default (ON) even when the user had turned automatic
 * installs off for the project.
 *
 * This module pushes **per-project** entries through the same policy command.
 * It never writes the process-wide default, because two windows on different
 * projects would then be back to last-writer-wins. Importing `store/index.ts`
 * or `lspStore.ts` here would pull the terminal slice and the LSP client into
 * the ADE boot chunk; the ADE must stay independent of the IDE entry
 * (`scripts/check-haru-chunk-graph.mjs`), and it never needs a frontend LSP
 * client for the agent path.
 */

/** Same key as `LSP_SETTINGS_STORAGE_KEY` in `store/index.ts`. */
export const LSP_SETTINGS_STORAGE_KEY = 'haru-lsp-settings';

/** The persisted shape zustand writes under `state`. */
export interface PersistedLspSettings {
  lspAutoInstall?: boolean;
  lspAutoInstallByProject?: Record<string, boolean>;
}

/** The tiny storage surface needed for a read; keeps tests free of DOM types. */
export interface LspSettingsStorage {
  getItem(key: string): string | null;
}

/**
 * Mirror of `normalizeProjectKey` in `store/index.ts`.
 *
 * Kept byte-for-byte identical because a key that disagrees with the IDE's
 * would apply a different project's override. The parity test in
 * `__tests__/autoInstallPolicy.test.ts` pins the two together.
 */
export function normalizeProjectKey(projectPath: string | null | undefined): string {
  const raw = (projectPath ?? '').trim();
  if (!raw) return '';
  return raw.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

/**
 * Mirror of `lspAutoInstallFor` in `store/index.ts`, over the persisted shape.
 *
 * A project override wins; otherwise the persisted fallback decides, and a
 * missing/`undefined` fallback is ON (the shipped default). The parity test
 * asserts this against the store's own function.
 */
export function resolveLspAutoInstall(
  settings: PersistedLspSettings | null | undefined,
  projectPath: string | null | undefined,
): boolean {
  const key = normalizeProjectKey(projectPath);
  const override = key ? settings?.lspAutoInstallByProject?.[key] : undefined;
  return typeof override === 'boolean' ? override : settings?.lspAutoInstall !== false;
}

/**
 * Read the persisted LSP settings blob, tolerating any malformed value.
 *
 * Zustand `persist` writes `{ state, version }`; a missing key or corrupt blob
 * means "no decision recorded", which resolves to the default (ON).
 */
export function readPersistedLspSettings(
  storage: LspSettingsStorage | null = typeof localStorage === 'undefined' ? null : localStorage,
): PersistedLspSettings | null {
  if (!storage) return null;
  try {
    const raw = storage.getItem(LSP_SETTINGS_STORAGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { state?: PersistedLspSettings } | null;
    return parsed?.state ?? null;
  } catch {
    return null;
  }
}

/**
 * The project the agent window opens first: the last selected project when it
 * still exists, otherwise the first one. Same rule as `pickProjectDir` in
 * `canvas/ProjectChip.tsx`, repeated here so the boot path does not import a
 * React component module.
 */
export function pickInitialProjectPath(
  projects: readonly { path: string }[],
  lastProjectPath: string | null | undefined,
): string | null {
  if (lastProjectPath && projects.some((project) => project.path === lastProjectPath)) {
    return lastProjectPath;
  }
  return projects[0]?.path ?? null;
}

/** Enough of a project to resolve its LSP policy. */
export interface LspPolicyProject {
  path: string;
  /** Base project a worktree checkout belongs to. */
  policyRoot?: string | null;
}

/**
 * Split a project into the path its policy is read from and the root that
 * should receive a per-root registration.
 *
 * A normal project is both. An ephemeral worktree project has `path = checkout`
 * (the editor/server/sandbox root, which must not change) and
 * `policyRoot = base project`; the preference is read from the base, while the
 * worktree root gets its own backend entry so managed starts inside the
 * checkout obey it without overwriting the base project's entry.
 */
export function lspPolicyTarget(
  project: LspPolicyProject | null | undefined,
): { policyPath: string; registerRoot?: string } {
  if (!project?.path) return { policyPath: '' };
  return project.policyRoot
    ? { policyPath: project.policyRoot, registerRoot: project.path }
    : { policyPath: project.path };
}

/**
 * Ephemeral project metadata for an IDE worktree handoff.
 *
 * `path` stays the checkout so every IDE surface (tree, Monaco, LSP server
 * root, terminal, sandbox scope) points at what the agent wrote. `policyRoot`
 * is the base project whose per-project preference the checkout inherits. The
 * object is only ever held in memory as `currentProject`; it is never added to
 * the saved project list.
 */
export function worktreeProjectMetadata(
  project: { name: string; path: string },
  worktree: string,
): { id: string; name: string; path: string; trusted: true; policyRoot: string } {
  return {
    id: `worktree:${worktree}`,
    name: `${project.name} (worktree)`,
    path: worktree,
    trusted: true,
    policyRoot: project.path,
  };
}

/**
 * A signature of every project's resolved policy, for change detection.
 *
 * The agent window re-pushes on boot, project-list changes, a settings storage
 * event, and focus. Hashing the resolved values means a focus that changed
 * nothing costs no commands; any real change re-pushes the list.
 */
export function lspPolicySignature(
  projects: readonly { path: string }[],
  settings: PersistedLspSettings | null = readPersistedLspSettings(),
): string {
  return projects
    .map(
      (project) =>
        `${project.path}\u0000${resolveLspAutoInstall(settings, project.path) ? '1' : '0'}`,
    )
    .join('\n');
}

/**
 * Resolve the persisted setting for one project and push **that project's**
 * entry to the backend.
 *
 * This never writes the process-wide default: two windows on different
 * projects would then be back to last-writer-wins. The IDE keeps ownership of
 * the default (and already passes an explicit policy on `lsp_start`); the agent
 * window only records per-project decisions. A backend without the command is
 * not an error — the setting is still this window's best-known truth.
 */
export async function pushLspAutoInstallPolicy(
  projectPath: string,
  deps: {
    read?: () => PersistedLspSettings | null;
    invoke?: (
      command: string,
      args: { allowed: boolean; root: string },
    ) => Promise<unknown>;
  } = {},
): Promise<boolean> {
  const allowed = resolveLspAutoInstall(
    (deps.read ?? readPersistedLspSettings)(),
    projectPath,
  );
  try {
    await (deps.invoke ?? invoke)('lsp_set_auto_install_allowed', {
      allowed,
      root: projectPath,
    });
  } catch {
    // Older backend or a command boundary that is not ready yet.
  }
  return allowed;
}

/**
 * Push one per-project policy entry for every known project.
 *
 * This is what makes switching the ADE between projects honour each project's
 * setting without a project-switch hook in the UI: the backend already has the
 * entry for every project the window can select. Worktrees are not listed here;
 * the agent tool layer resolves a worktree's policy from the base project, and
 * the viewer passes the base project explicitly.
 */
export async function pushLspAutoInstallPolicies(
  projects: readonly LspPolicyProject[],
  deps: {
    read?: () => PersistedLspSettings | null;
    invoke?: (
      command: string,
      args: { allowed: boolean; root: string },
    ) => Promise<unknown>;
  } = {},
): Promise<number> {
  const settings = (deps.read ?? readPersistedLspSettings)();
  const call = deps.invoke ?? invoke;
  let pushed = 0;
  for (const project of projects) {
    const root = project.path.trim();
    const target = lspPolicyTarget(project);
    if (!root || !target.policyPath) continue;
    try {
      await call('lsp_set_auto_install_allowed', {
        allowed: resolveLspAutoInstall(settings, target.policyPath),
        root,
      });
      pushed += 1;
    } catch {
      // Keep going: one project's command failure must not stop the rest.
    }
  }
  return pushed;
}

import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import { createTerminalSlice, reconcilePanes, pruneTerminalTabsForPersist } from './terminalStore';
import { clearStoredLayout } from '../features/terminal/splitLayout';
import { createUiSlice, LEGACY_APP_FONT_SIZE_FLOOR, APP_FONT_SIZE_MIN, APP_FONT_SIZE_DEFAULT, clampAppFontSize } from './uiStore';
import { createAppSlice } from './appStore';
import { HaruStore, AppSlice, SlidePaneState } from './types';
import { isDarkTheme, coerceCustomTheme } from '../lib/theme/themes';
import {
    adoptPersistedTheme,
    registerThemeStoreSync,
    subscribeToThemeStorage,
    syncThemeStore,
    themeStatesEqual,
} from '../lib/theme/service';
import { DEFAULT_SHORTCUTS } from '../lib/keybindings/defaults';

// Re-export all type declarations for backwards-compatibility
export * from './types';

// -- Language-server settings -------------------------------------------------
//
// `lspAutoInstall` lives in its own small persisted store rather than in the
// main `haru-storage` blob for two reasons. The main blob is versioned with a
// `migrate()` chain, so adding a key to it means a version bump and a migration
// arm in a file three other agents are working in; this slice is additive and
// cannot disturb the hot-exit state. And the setting is genuinely a different
// thing: it is per *project*, so it is a map keyed by project path rather than
// one global boolean, and a project that has never opened it inherits the
// default instead of storing a copy of it.
//
// Default is ON. The managed install path writes only to `~/.haru/lsp/`, which
// is HARU's own directory, so the thing the user asked for — "install it for
// me" — is the default rather than something to opt into.
export const LSP_SETTINGS_STORAGE_KEY = 'haru-lsp-settings';

/**
 * Drop secrets from a profile before it is written to `localStorage`.
 *
 * `aiEditApiKey` is a live provider credential. Persisting it put the key in
 * plaintext next to theme and layout preferences, in a file every other part of
 * the app - and anything else running as this user - can read. The authoritative
 * copy lives in the backend's encrypted credential store, and
 * `rehydrateProfileKey` fetches it back into memory at boot, so dropping it here
 * costs nothing except the copy on disk.
 */
export function stripPersistedSecrets<T extends { aiEditApiKey?: string } | undefined>(profile: T): T {
  if (!profile || profile.aiEditApiKey === undefined) return profile;
  const rest = { ...profile };
  delete rest.aiEditApiKey;
  return rest as T;
}
export const DEFAULT_LSP_AUTO_INSTALL = true;

export interface LspSettingsState {
  /** The fallback for projects with no explicit choice. */
  lspAutoInstall: boolean;
  /** Per-project overrides, keyed by {@link normalizeProjectKey}. */
  lspAutoInstallByProject: Record<string, boolean>;
  setLspAutoInstall: (on: boolean, projectPath?: string | null) => void;
}

/**
 * One key per project, so `C:/p`, `c:\P\` and `C:/p/` are the same project.
 *
 * A toggle that silently applies to a *different* project than the one it was
 * set in is worse than one that does not persist at all, and Windows paths
 * arrive in all three spellings depending on which layer produced them.
 */
export function normalizeProjectKey(projectPath: string | null | undefined): string {
  const raw = (projectPath ?? '').trim();
  if (!raw) return '';
  return raw.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

export const useLspSettings = create<LspSettingsState>()(
    persist(
        (set) => ({
            lspAutoInstall: DEFAULT_LSP_AUTO_INSTALL,
            lspAutoInstallByProject: {},
            setLspAutoInstall: (on, projectPath) => {
                const key = normalizeProjectKey(projectPath);
                set((s) =>
                    // With a project, the choice is that project's alone. The
                    // fallback is only for projects that have never been asked;
                    // if a per-project toggle also moved it, turning the setting
                    // off in one project would silently turn it off everywhere.
                    key
                        ? { lspAutoInstallByProject: { ...s.lspAutoInstallByProject, [key]: on } }
                        : { lspAutoInstall: on },
                );
            },
        }),
        {
            name: LSP_SETTINGS_STORAGE_KEY,
            version: 1,
            partialize: (state) => ({
                lspAutoInstall: state.lspAutoInstall,
                lspAutoInstallByProject: state.lspAutoInstallByProject,
            }),
            merge: (persisted: unknown, current: LspSettingsState) => {
                const saved = (persisted ?? {}) as Partial<LspSettingsState>;
                const byProject =
                    saved.lspAutoInstallByProject && typeof saved.lspAutoInstallByProject === 'object'
                        ? saved.lspAutoInstallByProject
                        : {};
                return {
                    ...current,
                    // A persisted `undefined` is the "no decision recorded" case,
                    // and the default has to win over it or the setting would
                    // read as off for every existing install.
                    lspAutoInstall:
                        typeof saved.lspAutoInstall === 'boolean'
                            ? saved.lspAutoInstall
                            : DEFAULT_LSP_AUTO_INSTALL,
                    lspAutoInstallByProject: byProject,
                };
            },
        }
    )
);

/** The effective value for `projectPath`, defaulting to ON. */
export function lspAutoInstallFor(
    state: Pick<LspSettingsState, 'lspAutoInstall' | 'lspAutoInstallByProject'>,
    projectPath: string | null | undefined,
): boolean {
    const key = normalizeProjectKey(projectPath);
    const override = key ? state.lspAutoInstallByProject?.[key] : undefined;
    return typeof override === 'boolean' ? override : state.lspAutoInstall !== false;
}

// -- Hot exit -----------------------------------------------------------------
// A buffer's text lives in the tab entry, so persisting the tab list IS hot
// exit: unsaved edits survive a reload or a crash instead of evaporating while
// the unsaved-changes guard is still asking the user whether to keep them.
// Both caps are applied while persisting (not while writing) so a localStorage
// quota blow-up can never take the whole app store down with it.
export const HOT_EXIT_MAX_TAB_BYTES = 256 * 1024;
export const HOT_EXIT_MAX_TOTAL_BYTES = 4 * 1024 * 1024;

type PersistableTab = { path: string; name: string; kind: string; content?: string };

/**
 * The persisted blob: a partial {@link HaruStore} plus the v5 split-pane fields
 * the v6 migration reads once and then deletes. Every field is optional because
 * it is only present if some build happened to write it, and because `migrate`
 * only ever fills in the ones it knows about - zustand shallow-merges whatever
 * survives over the current state.
 */
type PersistedHaruState = Partial<Omit<HaruStore, 'profile' | 'slidePanelTabs'>> & {
    profile?: Partial<AppSlice['profile']>;
    slidePanelTabs?: PersistableTab[];
    /** v5 split-pane booleans, replaced by `slidePanes` in v6. */
    slidePanelSplitB?: boolean;
    slidePanelPaneBActive?: string;
};

/**
 * Tab list for the persisted store: `{path, name, kind}` plus `content` for
 * every text tab that fits the caps. Cap admission is decided in path order so
 * restarting repeatedly keeps the same subset hot, but the returned list keeps
 * the live tab-strip order.
 */
export function partializeTabContent(tabs: readonly PersistableTab[], dirtyPaths: readonly string[]): PersistableTab[] {
    const list = (tabs || []).filter((t) => t && typeof t.path === 'string');
    const dirty = new Set(dirtyPaths || []);
    const admitted = new Set<string>();
    let total = 0;
    for (const t of [...list].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))) {
        const text = typeof t.content === 'string' ? t.content : null;
        if (text === null || t.kind !== 'text') continue;
        // A dirty buffer is the one thing hot exit exists for, so it is admitted
        // even when it is over the per-tab cap; the total cap still applies.
        const over = text.length > HOT_EXIT_MAX_TAB_BYTES;
        if (over && !dirty.has(t.path)) continue;
        if (total + text.length > HOT_EXIT_MAX_TOTAL_BYTES) continue;
        total += text.length;
        admitted.add(t.path);
    }
    return list.map((t) => {
        const base: PersistableTab = { path: t.path, name: t.name, kind: t.kind };
        if (admitted.has(t.path) && typeof t.content === 'string') base.content = t.content;
        return base;
    });
}

/**
 * v6 ? v7: tab entries gained `content` and `dirtyFiles` is persisted, so a
 * restart can restore unsaved buffers instead of re-reading them from disk.
 * Legacy entries (no content) stay valid - the restore loader fills them.
 */
function migrateHotExit(persisted: PersistedHaruState): void {
    const storedTabs = persisted.slidePanelTabs;
    const tabs: PersistableTab[] = Array.isArray(storedTabs) ? storedTabs : [];
    const known = new Set(tabs.map((t) => t?.path).filter((p: unknown): p is string => typeof p === 'string'));
    persisted.slidePanelTabs = partializeTabContent(tabs, Array.isArray(persisted.dirtyFiles) ? persisted.dirtyFiles : []);
    persisted.dirtyFiles = (Array.isArray(persisted.dirtyFiles) ? persisted.dirtyFiles : [])
        .filter((p: unknown): p is string => typeof p === 'string' && known.has(p));
}

export const useStore = create<HaruStore>()(
    persist(
        (...a) => ({
            ...createTerminalSlice(...a),
            ...createUiSlice(...a),
            ...createAppSlice(...a),
        }),
        {
            name: 'haru-storage',
            version: 11,
            partialize: (state) => ({
                theme: state.theme,
                themeMode: state.themeMode,
                darkThemeId: state.darkThemeId,
                lightThemeId: state.lightThemeId,
                customDarkTheme: state.customDarkTheme,
                customLightTheme: state.customLightTheme,
                currentDir: state.currentDir,
                // Never the BYOK key: see the v8 migration note above. It is a
                // credential held in the backend's encrypted store, and
                // `rehydrateProfileKey` puts it back in memory at boot.
                profile: stripPersistedSecrets(state.profile),
                shortcuts: state.shortcuts,
                terminalAnimatedBg: state.terminalAnimatedBg,
                terminalBgImage: state.terminalBgImage,
                terminalBgImageOpacity: state.terminalBgImageOpacity,
                terminalColorScheme: state.terminalColorScheme,
                crtEffect: state.crtEffect,
                frameRate: state.frameRate,
                animationsSpeed: state.animationsSpeed,
                sshIdentityKey: state.sshIdentityKey,
                memoryAllocation: state.memoryAllocation,
                terminalFontSize: state.terminalFontSize,
                appFontSize: state.appFontSize,
                // Both were settable from Settings and persisted nowhere, so the
                // font family reverted on every reload and the provider
                // fail-over toggle silently turned itself back on.
                appFontFamily: state.appFontFamily,
                autoProvider: state.autoProvider,
                showCommandDeck: state.showCommandDeck,
                commandDeckTab: state.commandDeckTab,
                inputLocked: state.inputLocked,
                terminalAgentEnabled: state.terminalAgentEnabled,
                pilotExecutionMode: state.pilotExecutionMode,
                // New session persistence:
                activeTab: state.activeTab,
                // Hot exit: text-tab content is persisted (capped), so an
                // already-open tab always has something to show on return and
                // an unsaved buffer survives a reload.
                slidePanelTabs: partializeTabContent(state.slidePanelTabs || [], state.dirtyFiles || []),
                // The unsaved marker itself has to survive too - it is what
                // lights the tab dot and what the window-close guard reads.
                dirtyFiles: (state.dirtyFiles || []).filter((p) =>
                    (state.slidePanelTabs || []).some((t) => t.path === p)
                ),
                slidePanelActiveTab: state.slidePanelActiveTab,
                slidePanelOpen: state.slidePanelOpen,
                // Multi-pane layout (content lives on slidePanelTabs, already
                // shaped above; panes only carry tab ids).
                slidePanes: state.slidePanes,
                focusedPaneId: state.focusedPaneId,
                rightPanelOpen: state.rightPanelOpen,
                leftSidebarCollapsed: state.leftSidebarCollapsed,
                terminalVisible: state.terminalVisible,
                bottomDockTab: state.bottomDockTab,
                activeFile: state.activeFile,
                customCommands: state.customCommands,
                appZoom: state.appZoom,
                speedMode: state.speedMode,
                sessionTotalCost: state.sessionTotalCost,
                sessionTotalTokens: state.sessionTotalTokens,
                dismissedUpdateVersion: state.dismissedUpdateVersion,
                agentReadOnly: state.agentReadOnly,
                agentReplyFirst: state.agentReplyFirst,
                agentStreaming: state.agentStreaming,
                // Only the last active tab is persisted: boot restores at
                // most one terminal (the DB restore path applies the same
                // cap), never a strip of tabs resurrected from storage.
                terminalTabs: pruneTerminalTabsForPersist(state.terminalTabs, state.activeTerminalTabId),
                activeTerminalTabId: state.activeTerminalTabId,
                // Terminal UX prefs (font/cursor/scrollback/copy-on-select):
                terminalSettings: state.terminalSettings,
                // Split-pane count preference (panes themselves are rebuilt
                // fresh on launch - PTYs can't survive a restart).
                terminalSplitPref: state.terminalSplitPref,
            }),
            migrate: (persistedState: unknown, version: number) => {
                const persisted = persistedState as PersistedHaruState;
                // v9: the shipped UI face moved from DM Sans to Inter. Rewrite
                // the old default once; a user-installed family is left alone.
                if (version < 9 && persisted.appFontFamily === 'DM Sans') {
                    persisted.appFontFamily = 'Inter';
                }
                // v10: the readable floor moved up. A saved size below it is an
                // old preference, not a request for unreadably small UI.
                if (
                    typeof persisted.appFontSize === 'number' &&
                    persisted.appFontSize < APP_FONT_SIZE_MIN
                ) {
                    persisted.appFontSize = APP_FONT_SIZE_DEFAULT;
                }
                // v11: terminal state is no longer resurrected wholesale.
                // Legacy blobs can carry dozens of persisted tabs (each one
                // a shell spawned on boot) plus a split layout; clear them
                // once. From here on partialize persists only the last
                // active tab and the DB restore caps at one, so the fan-out
                // cannot accumulate again.
                if (version < 11) {
                    persisted.terminalTabs = [];
                    persisted.activeTerminalTabId = null;
                    persisted.terminalSplitPref = 1;
                    clearStoredLayout();
                }
                if (version < 2 && !persisted.profile) {
                    persisted.profile = { displayName: '', avatarColor: '#10b981', hasOnboarded: false };
                }
                // The BYOK key is a credential, not a preference, so it is not
                // allowed to survive in the persisted blob. It used to: `profile`
                // was persisted wholesale, which put a live provider key in
                // plaintext `localStorage` next to every other UI preference,
                // readable by anything with access to the profile directory. The
                // authoritative copy already lives in the backend's encrypted
                // credential store, which is what the agent harness reads.
                //
                // Purging on load (not just on write) is what clears the key from
                // blobs written by earlier versions - partialize only takes effect
                // the next time something is persisted.
                if (persisted.profile) {
                    delete persisted.profile.aiEditApiKey;
                }
                persisted.profile = {
                    ...(persisted.profile || {}),
                    plan: persisted.profile?.plan || 'free',
                    aiQuotaUsed: persisted.profile?.aiQuotaUsed || 0,
                    aiQuotaLimit: persisted.profile?.aiQuotaLimit || 10000,
                };
                const shortcuts = {
                    ...DEFAULT_SHORTCUTS,
                    ...(persisted.shortcuts || {}),
                };
                // v5: chat-panel toggle moved off ctrl+shift+p (now the command
                // palette) - rewrite the legacy default, keep real customizations.
                if (shortcuts.toggleRightPanel === 'ctrl+shift+p') {
                    shortcuts.toggleRightPanel = 'ctrl+alt+c';
                }
                if (!shortcuts.quickOpen) shortcuts.quickOpen = 'ctrl+p';
                if (!shortcuts.commandPalette) shortcuts.commandPalette = 'ctrl+shift+p';
                if (!shortcuts.search) shortcuts.search = 'ctrl+shift+f';
                if (!shortcuts.problems) shortcuts.problems = 'ctrl+shift+m';
                if (!shortcuts.settings) shortcuts.settings = 'ctrl+,';
                persisted.shortcuts = shortcuts;
                if (persisted.terminalFontSize === undefined) {
                    persisted.terminalFontSize = 14;
                }
                if (persisted.showCommandDeck === undefined) {
                    persisted.showCommandDeck = true;
                }
                if (persisted.commandDeckTab === undefined) {
                    persisted.commandDeckTab = 'git';
                }
                if (persisted.inputLocked === undefined) {
                    persisted.inputLocked = false;
                }
                if (persisted.terminalAgentEnabled === undefined) {
                    persisted.terminalAgentEnabled = false;
                }
                if (persisted.terminalBgImage === undefined) {
                    persisted.terminalBgImage = null;
                }
                if (persisted.terminalBgImageOpacity === undefined) {
                    persisted.terminalBgImageOpacity = 0.15;
                }
                if (persisted.theme === 'jade' || persisted.theme === 'ocean') {
                    persisted.theme = 'dark';
                }
                if (version < 4) {
                    const legacyTheme = persisted.theme;
                    if (legacyTheme && !isDarkTheme(legacyTheme)) {
                        persisted.themeMode = persisted.themeMode ?? 'light';
                        persisted.lightThemeId = persisted.lightThemeId ?? legacyTheme;
                    } else {
                        persisted.themeMode = persisted.themeMode ?? 'dark';
                        persisted.darkThemeId = persisted.darkThemeId ?? legacyTheme ?? 'dark';
                    }
                    if (persisted.darkThemeId === undefined) persisted.darkThemeId = 'dark';
                    if (persisted.lightThemeId === undefined) persisted.lightThemeId = 'light';
                    if (persisted.customDarkTheme === undefined) persisted.customDarkTheme = null;
                    if (persisted.customLightTheme === undefined) persisted.customLightTheme = null;
                }
                persisted.customDarkTheme = coerceCustomTheme(persisted.customDarkTheme);
                persisted.customLightTheme = coerceCustomTheme(persisted.customLightTheme);
                if (persisted.agentReadOnly === undefined) {
                    persisted.agentReadOnly = false;
                }
                if (persisted.agentReplyFirst === undefined) {
                    persisted.agentReplyFirst = true;
                }
                if (persisted.agentStreaming === undefined) {
                    persisted.agentStreaming = true;
                }
                if (persisted.sessionTotalCost === undefined) {
                    persisted.sessionTotalCost = 0;
                }
                if (persisted.sessionTotalTokens === undefined) {
                    persisted.sessionTotalTokens = 0;
                }
                // v6: multi-pane editor model replaces the legacy split-B
                // booleans. Derive the initial pane layout from the persisted
                // flat tab list; when the legacy B pane recorded its own active
                // path, reconstruct two panes accordingly.
                {
                    const paths: string[] = (persisted.slidePanelTabs || [])
                        .filter((t: PersistableTab) => t && typeof t.path === 'string')
                        .map((t: PersistableTab) => t.path as string);
                    const legacyActive = typeof persisted.slidePanelActiveTab === 'string' ? persisted.slidePanelActiveTab : null;
                    const bActive = persisted.slidePanelSplitB === true &&
                        typeof persisted.slidePanelPaneBActive === 'string' &&
                        paths.includes(persisted.slidePanelPaneBActive)
                        ? (persisted.slidePanelPaneBActive as string)
                        : null;
                    if (!Array.isArray(persisted.slidePanes)) {
                        if (bActive) {
                            const mainTabs = paths.filter(p => p !== bActive);
                            const mainActive = legacyActive && legacyActive !== bActive && mainTabs.includes(legacyActive)
                                ? legacyActive
                                : (mainTabs[mainTabs.length - 1] ?? null);
                            persisted.slidePanes = [
                                { id: 'main', tabs: mainTabs, active: mainActive },
                                { id: 'pane-b', tabs: [bActive], active: bActive },
                            ];
                        } else {
                            persisted.slidePanes = [{
                                id: 'main',
                                tabs: paths,
                                active: legacyActive && paths.includes(legacyActive) ? legacyActive : (paths[paths.length - 1] ?? null),
                            }];
                        }
                    }
                    // Defensive shape check for anything already carrying panes.
                    const seen: Set<string> = new Set();
                    persisted.slidePanes = persisted.slidePanes
                        .filter((p: SlidePaneState) => p && typeof p.id === 'string' && Array.isArray(p.tabs))
                        .map((p: SlidePaneState) => {
                            const tabs = p.tabs.filter((t) => {
                                if (typeof t !== 'string' || seen.has(t)) return false;
                                seen.add(t);
                                return true;
                            });
                            return { id: p.id, tabs, active: typeof p.active === 'string' && tabs.includes(p.active) ? p.active : null };
                        });
                    if (persisted.slidePanes.length === 0) {
                        persisted.slidePanes = [{ id: 'main', tabs: paths.filter((p: string) => !seen.has(p)), active: null }];
                    }
                    if (typeof persisted.focusedPaneId !== 'string' || !persisted.slidePanes.some((p: SlidePaneState) => p.id === persisted.focusedPaneId)) {
                        persisted.focusedPaneId = persisted.slidePanes[persisted.slidePanes.length - 1].id;
                    }
                    delete persisted.slidePanelSplitB;
                    delete persisted.slidePanelPaneBActive;
                }
                // Terminal UX prefs: shape-guard the persisted settings so a
                // partial object can never clobber slice defaults (missing
                // top-level keys shallow-merge from initial state already).
                persisted.terminalSettings = {
                    font_size: 14,
                    font_family: "'JetBrains Mono', 'Cascadia Code', monospace",
                    cursor_style: 'bar',
                    scrollback_lines: 5000,
                    shell: null,
                    copy_on_select: false,
                    ...(persisted.terminalSettings || {}),
                };
                if (persisted.terminalSplitPref === undefined) {
                    persisted.terminalSplitPref = 1;
                }
                // v7: hot exit - re-shape the tab list through the same caps
                // partialize uses, and drop dirty markers whose tab is gone.
                migrateHotExit(persisted);
                // v8: the app text scale used to run 18-30px with `--font-3xs`
                // pinned to the base, so 18px was the *floor* - the value the UI
                // showed as "Small" and the only one a user who never touched
                // the slider could be sitting on. The scale is now 9-22px, where
                // 18px sits near the top and everything paints enormous. The
                // exact legacy floor therefore cannot be carried over as a size;
                // what the user actually chose was "as small as this app goes",
                // which is the new 13px Small preset. Anything else in the old
                // range was a deliberate choice and is left alone.
                if (persisted.appFontSize === LEGACY_APP_FONT_SIZE_FLOOR) {
                    persisted.appFontSize = APP_FONT_SIZE_MIN;
                }
                return persisted;
            },
            // Migrations run only once. A blob that already carries the current
            // version can still hold an out-of-range size written before the
            // floor moved, so normalise on every hydration as well.
            merge: (persistedState, currentState) => {
                const persisted = (persistedState ?? {}) as Partial<HaruStore>;
                const merged = { ...currentState, ...persisted } as HaruStore;
                merged.appFontSize = clampAppFontSize(merged.appFontSize);
                return merged;
            },
        }
    )
);

// -- Theme authority ---------------------------------------------------------
// `haru-storage` is shared by every document, and theme is the one slice two
// of them can write. Adopt only the theme keys when the other document
// persists - rehydrating the whole blob would clobber this document's live
// layout/tab state. Storage events never fire in the writing document, and the
// equality guard drops the single echo write, so this cannot ping-pong.
function adoptExternalTheme(theme: Parameters<typeof adoptPersistedTheme>[0]): void {
    if (themeStatesEqual(useStore.getState(), theme)) return;
    useStore.setState(adoptPersistedTheme(theme));
    useStore.getState().applyEffectiveTheme();
}

registerThemeStoreSync(adoptExternalTheme);
if (typeof window !== 'undefined') {
    subscribeToThemeStorage(syncThemeStore);
}

// Reconcile the DOM and the OS-preference listener with the rehydrated mode.
useStore.getState().applyEffectiveTheme();

// -- Per-file editor state (path-keyed) --------------------------------------
// The workbench mounts ONE editor surface per pane and swaps monaco models as
// tabs change, so nothing that belongs to a FILE may live in that surface's
// component state any more: a `useState`/`useRef` there survives a tab switch
// carrying the PREVIOUS file's value, which is exactly how a dirty dot, a
// breadcrumb chain or an agent-write badge ends up on the wrong tab. This slice
// is the per-file home for that state, keyed by absolute path (the same key
// `slidePanelTabs` and `dirtyFiles` use).
//
// It is deliberately NOT part of `partialize`. The durable copy of a file's
// view state is the `haru-monaco-viewstate:` localStorage record written by
// MonacoEditor, and the durable copy of its text is the tab's own `content` in
// the hot-exit blob; persisting a third copy here would only add a stale
// duplicate to the blob and put cursor positions in the same JSON as
// megabytes of unsaved text.
export interface EditorCrumb {
    name: string;
    line: number;
    kind: number;
}

/** The slice of a git blame record the sticky HUD renders. Structurally a
 *  subset of `GitBlameEntry`, declared here so the store does not depend on
 *  the git API module. */
export interface EditorBlameEntry {
    sha: string;
    author?: string | null;
    author_time?: number | null;
    summary?: string | null;
}

/** Where the caret is and how far the surface is scrolled, captured on a
 *  debounce and on every model swap so a swap can put them back. */
export interface EditorTabView {
    line: number;
    column: number;
    scrollTop: number;
}

export interface EditorTabState {
    /**
     * Unsaved-changes marker. DERIVED, not authoritative - see
     * {@link isBufferDirty}. Monaco still writes the edge directly, but every
     * write goes back through the derivation in `patchEditorTab`, so the
     * stored value can never contradict the rules: a read-only buffer, an
     * empty new/deleted buffer, and a buffer with a parked conflict are all
     * decided from the facts rather than from what a caller asked for.
     */
    dirty: boolean;
    /** A write to disk is in flight (disables the save button). */
    saving: boolean;
    /** The copy button is showing its "copied" tick. */
    copied: boolean;
    /** False when the user put this specific file in read-only mode. */
    editMode: boolean;
    /** `runId` of the harness write holding the file, or null. */
    agentRunId: string | null;
    /** Breadcrumb chain for the caret's line. */
    crumbs: EditorCrumb[];
    /** Sticky git-blame HUD. */
    hudEntry: EditorBlameEntry | null;
    /** True while the HUD is suppressed because the user is typing. */
    hudTyping: boolean;
    /** True while the pointer is over the gutter (the dots own their hover). */
    hudGutterHover: boolean;
    /** A harness write landed on a dirty buffer and is waiting for a decision. */
    conflict: boolean;
    /**
     * Whether the buffer's backing file exists on disk. Zed's `DiskState::New`
     * / `DiskState::Deleted` case: a buffer with no file behind it is judged
     * differently, because "empty" is a legitimate state for it and must not
     * raise a save prompt.
     *
     * Defaults to `true` — "assume the file is there" is the conservative
     * choice, since the alternative would drop an unsaved-changes marker for a
     * file the caller simply did not tell us about.
     */
    existsOnDisk: boolean;
    /**
     * Whether the live buffer text is empty. `false` (the default) means
     * "unknown, assume it has content", which is the only safe default: a
     * wrong `true` would silently clear a real unsaved-changes marker.
     */
    bufferEmpty: boolean;
    /**
     * Monotonic counter for this buffer's text, bumped on every content
     * change. This is the `version` the reload guard compares against - the
     * webview equivalent of Zed's `text.version()`.
     */
    version: number;
    /** The `mtime_ms` this buffer was last read from / written to. */
    savedMtimeMs: number | null;
    /** The diff-guarded reload state machine. See {@link reduceReload}. */
    reload: ReloadState;
    view: EditorTabView;
}

// -- Reload guard -------------------------------------------------------------
// A reload must never be a blind overwrite. The rule is Zed's, from
// `Buffer::reload_impl` (`zed/crates/language/src/buffer.rs:1672-1752`): the
// version the diff was computed against (`base_version`) is captured BEFORE the
// read, and the result is applied only if the buffer is still at that version.
// If the user typed while the read was in flight, the diff's base is stale and
// applying it would drop the keystroke - so the incoming text is PARKED and the
// buffer is marked conflicted, exactly as Zed sets `has_conflict` at
// `buffer.rs:1745-1752`.
//
// The state is per-file and lives in `useEditorTabStore`, not in the component
// that mounted the editor, because the write can land on a file that is not on
// screen. `EditorConflictPrompt` already reads `conflict` from here.

/** What a reload is allowed to do. Mirrors `fs_ops::reload::ReloadDecision`. */
export type ReloadState =
    | { status: 'idle' }
    /** A read is in flight. `baseVersion` is the buffer version it started at. */
    | { status: 'loading'; baseVersion: number }
    /** The read landed and the buffer had not moved, so it may be applied. */
    | { status: 'applied'; version: number }
    /** The buffer moved. The incoming text is parked; nothing may be written. */
    | { status: 'conflict'; baseVersion: number; currentVersion: number };

export type ReloadEvent =
    /** Start a read. `baseVersion` MUST be the buffer's version at this instant. */
    | { type: 'begin'; baseVersion: number }
    /**
     * The read returned. `currentVersion` is the buffer version NOW, after
     * anything the user did while it was in flight.
     */
    | { type: 'settle'; currentVersion: number; diskChanged: boolean; hasDiff: boolean }
    /** The user resolved the prompt. */
    | { type: 'resolve'; version: number };

export const IDLE_RELOAD: ReloadState = { status: 'idle' };

/**
 * The guard, as a pure reducer.
 *
 * `settle` on a moved version NEVER answers `applied` — the reducer has no arm
 * that can do so, which is the whole guarantee. The `NoopRebase` case (version
 * moved but neither side has a net change, e.g. the user typed and undid) is
 * deliberately NOT a conflict: nagging about a reload that changed nothing is
 * how a conflict prompt becomes noise, and Zed makes the same distinction.
 */
export function reduceReload(state: ReloadState, event: ReloadEvent): ReloadState {
    switch (event.type) {
        case 'begin':
            return { status: 'loading', baseVersion: event.baseVersion };
        case 'settle': {
            if (state.status !== 'loading') {
                // A settle with no read in flight is a caller bug (a stale
                // response). Refusing to move is the safe reading.
                return state;
            }
            if (event.currentVersion === state.baseVersion) {
                return { status: 'applied', version: event.currentVersion };
            }
            if (event.diskChanged || event.hasDiff) {
                return {
                    status: 'conflict',
                    baseVersion: state.baseVersion,
                    currentVersion: event.currentVersion,
                };
            }
            return IDLE_RELOAD;
        }
        case 'resolve':
            return { status: 'applied', version: event.version };
    }
}

// -- Derived dirty ------------------------------------------------------------
//
// Zed's `Buffer::is_dirty` (`buffer.rs:2518-2527`) is a DERIVED function, not a
// stored flag, and each of its clauses is load-bearing:
//
//   if read-only            -> false
//   if has_conflict         -> true
//   if new or deleted:
//       !is_empty() && has_unsaved_edits()
//   else:
//       has_unsaved_edits()
//
// The two clauses that are not obvious from the name: a buffer with a conflict
// is ALWAYS dirty (there are edits on one side the other has not absorbed), and
// an EMPTY new/deleted buffer is NOT dirty (a blank untitled tab must never
// raise a save prompt).
//
// `has_unsaved_edits` in Zed is memoised per version (`buffer.rs:2511-2514`),
// which is O(1) because "did the text change since the last save" is answered
// by comparing a version against a saved version, not by diffing text. The same
// trick is available here: `unsavedEdits` is a comparison of two numbers, so
// there is nothing to memoise and nothing to keep in sync.

/** The facts {@link isBufferDirty} derives from. One per file. */
export interface DirtyInputs {
    /** `false` = the user put this file in read-only mode. */
    readOnly: boolean;
    /** A write is parked and waiting for the user to pick a side. */
    conflict: boolean;
    /** The buffer has text that has not been written. */
    unsavedEdits: boolean;
    /** The file behind the buffer is present on disk. */
    existsOnDisk: boolean;
    /** The live buffer text is empty. */
    isEmpty: boolean;
}

/** Zed's `is_dirty`, clause for clause. Pure; see the note above. */
export function isBufferDirty(i: DirtyInputs): boolean {
    if (i.readOnly) return false;
    if (i.conflict) return true;
    if (!i.existsOnDisk) {
        return !i.isEmpty && i.unsavedEdits;
    }
    return i.unsavedEdits;
}

/**
 * `is_dirty` for a stored tab record. `unsavedEdits` is the caller's business
 * — the record does not hold the text, so it cannot diff it. Everything else is
 * read off the record, which is what keeps the stored `dirty` field honest.
 */
export function isTabDirty(tab: EditorTabState, unsavedEdits: boolean): boolean {
    return isBufferDirty({
        readOnly: !tab.editMode,
        conflict: tab.conflict,
        unsavedEdits,
        existsOnDisk: tab.existsOnDisk,
        isEmpty: tab.bufferEmpty,
    });
}

/**
 * Has the file moved on disk since this buffer was last read from or written
 * to it? Zed's `has_conflict` mtime half (`buffer.rs:2549-2553`), and the
 * cheap half of the reload guard: comparing two numbers instead of hashing the
 * text.
 *
 * `mtimeMs` of `null` means the filesystem would not say, which is the same as
 * "assume it moved" — a stale mtime is how a silent overwrite happens.
 *
 * Any *difference* counts as movement, including a mtime that went backwards
 * (clock skew, a restored backup, an rsync). Zed compares with
 * `bad_is_greater_than`; here the asymmetry is resolved the other way, because
 * the failure modes are not symmetric: a false "moved" costs one conflict
 * prompt, a false "unchanged" costs the user's edits.
 */
export function diskMovedSince(tab: EditorTabState, mtimeMs: number | null): boolean {
    if (mtimeMs === null) return true;
    if (tab.savedMtimeMs === null) return true;
    return mtimeMs !== tab.savedMtimeMs;
}


/** Shared, frozen seed. A `useEditorTabStore(s => s.tabs[p] ?? DEFAULT_EDITOR_TAB)`
 * selector therefore returns a STABLE object for an unknown path instead of a
 * fresh `{}` per call, which is what would otherwise re-render forever.
 *
 * The three `DirtyInputs` defaults are the CONSERVATIVE ones: `existsOnDisk`
 * and `bufferEmpty` both say "don't act on what I don't know", so an unknown
 * file can never have its unsaved-changes marker dropped by a default. */
export const DEFAULT_EDITOR_TAB: EditorTabState = Object.freeze({
    dirty: false,
    saving: false,
    copied: false,
    editMode: true,
    agentRunId: null,
    crumbs: Object.freeze([]) as unknown as EditorCrumb[],
    hudEntry: null,
    hudTyping: false,
    hudGutterHover: false,
    conflict: false,
    existsOnDisk: true,
    bufferEmpty: false,
    version: 0,
    savedMtimeMs: null,
    reload: IDLE_RELOAD,
    view: Object.freeze({ line: 1, column: 1, scrollTop: 0 }) as unknown as EditorTabView,
});


/** Value identity for a patch field, so an idempotent write (the dirty edge
 *  fires on every keystroke; the HUD position is recomputed on every caret
 *  move) does not replace the record and re-render the surface. */
function sameEditorValue(a: unknown, b: unknown): boolean {
    if (Object.is(a, b)) return true;
    if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
    if (Array.isArray(a) || Array.isArray(b)) {
        if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
        return a.every((v, i) => Object.is(v, b[i]));
    }
    const ak = Object.keys(a as object);
    const bk = Object.keys(b as object);
    if (ak.length !== bk.length) return false;
    return ak.every((k) => Object.is((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k]));
}

interface EditorTabSlice {
    /** Per-file state, keyed by absolute path. */
    editorTabs: Record<string, EditorTabState>;
    /** Merge `patch` into the record for `path`, creating it if needed. A
     *  patch that changes nothing is dropped.
     *
     *  `dirty` is reconciled through {@link isBufferDirty} on the way in: the
     *  value a caller passes is read as the "unsaved edits" signal, and the
     *  stored field is whatever the derivation says it should be. That is what
     *  makes "empty new buffer is not dirty" and "conflict implies dirty"
     *  properties of the store rather than conventions every caller has to
     *  remember. */
    patchEditorTab: (path: string, patch: Partial<EditorTabState>) => void;
    /** Advance the reload state machine for `path`. See {@link reduceReload}. */
    dispatchReload: (path: string, event: ReloadEvent) => void;
    /** Forget one file (its tab was closed). */
    dropEditorTab: (path: string) => void;
    /** Forget every file not in `keep` — the tab list is the authority on which
     *  files exist, so this is what stops the map growing forever. */
    retainEditorTabs: (keep: ReadonlySet<string>) => void;
}

/** Fields whose change can change what `is_dirty` must answer. */
const DERIVED_DIRTY_INPUTS: ReadonlySet<keyof EditorTabState> = new Set<keyof EditorTabState>([
    'dirty',
    'editMode',
    'conflict',
    'existsOnDisk',
    'bufferEmpty',
]);

export const useEditorTabStore = create<EditorTabSlice>((set) => ({
    editorTabs: {},
    patchEditorTab: (path, patch) =>
        set((s) => {
            const prev = s.editorTabs[path] ?? DEFAULT_EDITOR_TAB;
            const keys = Object.keys(patch) as (keyof EditorTabState)[];
            if (keys.every((k) => sameEditorValue(prev[k], patch[k]))) return s;
            const next: EditorTabState = { ...prev, ...patch };
            // Reconcile `dirty` through the derivation whenever one of its
            // inputs moved. The incoming/previous `dirty` value is the
            // "unsaved edits" signal - the record does not hold the text, so it
            // cannot derive that part itself.
            if (keys.some((k) => DERIVED_DIRTY_INPUTS.has(k))) {
                next.dirty = isTabDirty(next, next.dirty);
            }
            return { editorTabs: { ...s.editorTabs, [path]: next } };
        }),
    dispatchReload: (path, event) =>
        set((s) => {
            const prev = s.editorTabs[path] ?? DEFAULT_EDITOR_TAB;
            const reload = reduceReload(prev.reload, event);
            if (reload === prev.reload) return s;
            const next: EditorTabState = { ...prev, reload };
            // A conflict parks a write the user has not resolved, so the buffer
            // is dirty by definition until they pick a side - Zed's
            // `has_conflict => is_dirty` edge (buffer.rs:2522). Routing it
            // through the same derivation keeps the two rules from drifting.
            if (reload.status === 'conflict' && !prev.conflict) {
                next.conflict = true;
                next.dirty = isTabDirty(next, prev.dirty || true);
            }
            if (reload.status === 'applied' || reload.status === 'idle') {
                next.conflict = false;
                next.dirty = isTabDirty(next, prev.dirty);
            }
            return { editorTabs: { ...s.editorTabs, [path]: next } };
        }),
    dropEditorTab: (path) =>
        set((s) => {
            if (!(path in s.editorTabs)) return s;
            const next = { ...s.editorTabs };
            delete next[path];
            return { editorTabs: next };
        }),
    retainEditorTabs: (keep) =>
        set((s) => {
            const stale = Object.keys(s.editorTabs).filter((p) => !keep.has(p));
            if (stale.length === 0) return s;
            const next = { ...s.editorTabs };
            for (const p of stale) delete next[p];
            return { editorTabs: next };
        }),
}));

// -- Slide-pane consistency guard ---------------------------------------------
// Some callers (e.g. AppShell snippet tabs) write `slidePanelTabs` /
// `slidePanelActiveTab` directly without going through slice actions. This
// subscription heals the pane model after such writes: the recorded global
// active tab becomes the active tab of its owning pane, and stray/duplicate/
// stale ids are reconciled. Self-writes are flagged to avoid recursion.
let _healing = false;
useStore.subscribe((s, prev) => {
    if (_healing) return;
    if (
        s.slidePanelTabs === prev.slidePanelTabs &&
        s.slidePanelActiveTab === prev.slidePanelActiveTab &&
        s.slidePanes === prev.slidePanes
    ) return;

    const g = s.slidePanelActiveTab;
    if (g) {
        const owner = s.slidePanes.find(p => p.tabs.includes(g));
        if (owner && owner.active !== g) {
            _healing = true;
            useStore.setState({
                slidePanes: s.slidePanes.map(p => p.id === owner.id ? { ...p, active: g } : p),
                focusedPaneId: owner.id,
            });
            _healing = false;
            return;
        }
    }

    const paths = s.slidePanelTabs.map(t => t.path);
    const next = reconcilePanes(s.slidePanes, paths, s.focusedPaneId);
    const identical = next.length === s.slidePanes.length && next.every((p, i) => {
        const q = s.slidePanes[i];
        return p.id === q.id && p.active === q.active && p.tabs.length === q.tabs.length && p.tabs.every((t, j) => t === q.tabs[j]);
    });
    if (!identical) {
        _healing = true;
        useStore.setState({ slidePanes: next });
        _healing = false;
    }
});

/**
 * The managed language-server runtime, as Tauri commands.
 *
 * Thin on purpose. Every function here can fail for a reason that is not the
 * caller's fault — a build without the command, a web preview with no bridge at
 * all, a backend that has not finished starting — and none of those are worth
 * an exception at the call site. So nothing rejects: a failed call comes back as
 * the "there is nothing here" answer, and the caller says so out loud rather
 * than pretending the server exists.
 *
 * The contract this codes against (parallel backend work, `backend/src/lsp/install`):
 *   `lsp_runtime_info()  -> { nodeVersion, nodePath, installed, verified }`
 *   `lsp_resolve_binary(id) -> { path, status, downloading }` — two-phase: a
 *     usable binary straight back, a background install kicked off, never blocks
 *   event `lsp-dl-status` -> `{ id, phase, version, error }`
 *
 * `lsp_install_server(id)` is the pre-existing ONE-CLICK path and is
 * deliberately *not* re-exported here: it runs a package-manager recipe that
 * rewrites the user's global installation, and the auto-install path must not
 * be able to reach it by accident. Callers that mean "one click" import it from
 * `lib/api/lspAdmin` and say so in the name of the function they call.
 *
 * The one-click path has its own event, `lsp-install-progress`, whose `stage`
 * strings are not phases. `stageToPhase` is the adapter; it lives in
 * `autoInstall.ts` beside the phase union it targets so the two vocabularies
 * cannot be edited apart.
 */

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  indexNpmSources,
  type LspDownloadStatusEvent,
  type LspNpmIndex,
} from './autoInstall';

/** What HARU's private Node runtime looks like right now. */
export interface LspRuntimeInfo {
  nodeVersion: string;
  nodePath: string;
  /** A managed Node has been fetched. */
  installed: boolean;
  /** The fetched Node passed its checksum / `--version` smoke test. */
  verified: boolean;
}

const UNKNOWN_RUNTIME: LspRuntimeInfo = {
  nodeVersion: '',
  nodePath: '',
  installed: false,
  verified: false,
};

/**
 * The languages HARU can install on its own, straight from the backend table.
 *
 * Never rejects, and `null` means "ask again later" rather than "none": a build
 * without the command is not the same as a build with an empty catalogue, and
 * collapsing the two would hide a managed server behind a stale fallback.
 */
export async function fetchManagedCatalog(): Promise<ReadonlySet<string> | null> {
    try {
        const raw = await invoke<unknown>('lsp_managed_catalog');
        if (!Array.isArray(raw)) return null;
        return new Set(raw.filter((v): v is string => typeof v === 'string'));
    } catch {
        return null;
    }
}

/**
 * The languages HARU may `npm install` into a prefix of its own.
 *
 * Read from the same `lsp_support_manifest` payload the explanations come from
 * rather than from a frontend table, because the recipe is a backend fact: which
 * prefix it writes to is decided there, and a copy here would rot into a claim
 * about the user's machine that the backend does not make.
 *
 * Never rejects. `null` means "ask again later", exactly as for the managed
 * catalogue, and both `null` and an empty index resolve the same way downstream:
 * no language claims a private recipe, so every npm server stays one-click.
 * That is the conservative direction — a package HARU is not sure it may install
 * on its own is one it will not install on its own.
 */
export async function fetchPrivateNpmIndex(): Promise<LspNpmIndex | null> {
    try {
        return indexNpmSources(await invoke<unknown>('lsp_support_manifest'));
    } catch {
        return null;
    }
}

/** The two-phase answer: a binary now, or one on the way. */
export interface LspResolveResult {
  path: string;
  status: string;
  downloading: boolean;
}

const UNRESOLVED: LspResolveResult = { path: '', status: 'unknown', downloading: false };

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' ? (value as Record<string, unknown>) : null;
}

function asText(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

/**
 * The managed runtime's state. Never rejects: an unavailable command is
 * reported as "nothing installed, nothing verified", which is what a build
 * without the managed path genuinely means.
 */
export async function fetchLspRuntimeInfo(): Promise<LspRuntimeInfo> {
    try {
        const raw = await invoke<unknown>('lsp_runtime_info');
        const rec = asRecord(raw);
        if (!rec) return UNKNOWN_RUNTIME;
        return {
            nodeVersion: asText(rec.nodeVersion ?? rec.node_version),
            nodePath: asText(rec.nodePath ?? rec.node_path),
            // The backend reports two distinct facts, not one:
            //   managed   — HARU downloaded and verified this Node
            //   verified  — provenance was checked against SHASUMS256
            // It has no `installed` field; reading that key always yielded
            // undefined, so the Settings readout said "not installed yet"
            // even with a verified managed Node sitting on disk.
            //
            // "Installed" for display purposes means *a Node is available*,
            // because that is what decides whether a server can start. A
            // system Node counts — it just isn't one HARU manages, which is
            // what `verified` is for.
            installed: rec.managed === true || rec.nodePath != null || rec.node_path != null,
            verified: rec.verified === true,
        };
    } catch {
        return UNKNOWN_RUNTIME;
    }
}

/**
 * Resolve one server's binary, kicking off a background install if the managed
 * path has one.
 *
 * `allowInstall` is the automatic-install policy. It defaults to `true` for
 * callers whose question is "give me the binary" (a manual retry), but a
 * caller that only wants to know whether something is already installed — a
 * detection while automatic installs are off, or Settings' Check — must pass
 * `false`: the detached resolve starts an install as a side effect.
 */
export async function resolveLspBinary(
  id: string,
  allowInstall: boolean = true,
): Promise<LspResolveResult> {
    if (!id) return UNRESOLVED;
    try {
        const raw = await invoke<unknown>('lsp_resolve_binary', { id, allowInstall });
        const rec = asRecord(raw);
        if (!rec) return UNRESOLVED;
        return {
            path: asText(rec.path),
            status: asText(rec.status) || 'unknown',
            downloading: rec.downloading === true,
        };
    } catch {
        // "Could not ask" is indistinguishable from "nothing there" for the
        // caller's next step, and the caller reports it in words either way.
        return UNRESOLVED;
    }
}

/**
 * Subscribe to `lsp-dl-status`. Resolves to the unsubscribe function; a failed
 * `listen` resolves to a no-op so callers never need a try/catch in a cleanup
 * function.
 */
export async function subscribeLspDownloadStatus(
    onEvent: (event: LspDownloadStatusEvent) => void,
): Promise<() => void> {
    try {
        return await listen<LspDownloadStatusEvent>('lsp-dl-status', (e) => onEvent(e?.payload));
    } catch {
        return () => {};
    }
}

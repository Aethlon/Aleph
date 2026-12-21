/**
 * Drop-in replacement for `@tauri-apps/api/core`, wired to the transport seam.
 *
 * ## Why this file exists
 *
 * 68 source files import `invoke` from `@tauri-apps/api/core`. `vite.config.ts`
 * aliases that specifier HERE, so those 68 files - and the 30 test files that
 * `vi.mock('@tauri-apps/api/core', ...)` - keep working with zero edits, while
 * the actual dispatch moves behind {@link HaruTransport}. Aliasing is the
 * mechanism that makes "swap the backend without rewriting call sites" true
 * today rather than aspirational.
 *
 * ## Why it exports only two functions
 *
 * The alias replaces the WHOLE module, so anything this file fails to export
 * breaks an import that used to work. Audited against all 68 importers: the
 * only names ever taken from `@tauri-apps/api/core` are `invoke` and
 * `convertFileSrc`. `Channel`, `Resource`, `transformCallback`,
 * `addPluginListener`, `checkPermissions`, `requestPermissions`, `isTauri` and
 * `SERIALIZE_TO_IPC_FN` are deliberately NOT re-exported: an unused
 * re-export is a surface that has to be kept working forever, and the
 * exhaustiveness is asserted by
 * `__tests__/shim.test.ts` so a new caller cannot drift past it silently.
 *
 * @tauri-apps/api/event is NOT aliased. See the note at the top of `index.ts`.
 *
 * ## Signature fidelity
 *
 * `invoke` keeps Tauri's three-parameter signature, including the
 * `args = {}` default, so the object that reaches the IPC layer is identical
 * to today's. `InvokeArgs` and `InvokeOptions` are re-declared locally rather
 * than imported: `import type` from `@tauri-apps/api/core` would be an import
 * of this very file. They are structural, so a call site that annotates with
 * the real types still type-checks.
 */

import { getTransport } from './selection';

/** Mirrors `InvokeArgs` from `@tauri-apps/api/core`. */
export type InvokeArgs = Record<string, unknown> | number[] | ArrayBuffer | Uint8Array;

/** Mirrors `InvokeOptions` from `@tauri-apps/api/core`. */
export interface InvokeOptions {
  headers: HeadersInit;
}

export async function invoke<T>(cmd: string, args: InvokeArgs = {}, options?: InvokeOptions): Promise<T> {
  return getTransport().invoke<T>(cmd, args as Record<string, unknown>, options ? { headers: options.headers } : undefined);
}

export function convertFileSrc(filePath: string, protocol = 'asset'): string {
  const transport = getTransport();
  return transport.convertFileSrc ? transport.convertFileSrc(filePath, protocol) : filePath;
}

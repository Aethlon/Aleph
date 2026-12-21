/**
 * Bus name <-> wire name. The one place that knows Tauri forbids dots.
 *
 * ## Why this is not a general sanitiser
 *
 * Tauri v2 restricts event names to alphanumerics plus `-`, `/`, `:` and `_`,
 * so the backend rewrites `session.tool.blocked` to `session-tool-blocked`
 * before emitting (`backend/src/events.rs::to_tauri_name`). The rewrite is
 * `replace(".", "-")` and NOTHING ELSE. Widening it - stripping colons,
 * replacing `_`, lowercasing - silently breaks delivery in a way that looks
 * exactly like success: `listen()` returns a clean unsubscribe function and
 * simply never fires.
 *
 * Two rules follow, and they are the reason the mapping lives here rather than
 * in each caller:
 *
 * 1. **Colons are load-bearing.** `haru:search.hits` reaches the wire as
 *    `haru:search-hits`, not `haru-search-hits`. `components/LivePreview`
 *    and `lib/api/workspaceSearch.ts` match on exactly that string.
 * 2. **Underscores are load-bearing.** `session.tool.approval_pending` becomes
 *    `session-tool-approval_pending`.
 *
 * ## Why `listen()` accepts either form
 *
 * `harness-bridge.ts`, `worldStore.ts`, `windowAgent.ts` and three other
 * files pass the ALREADY-WIRE name, because that is what they had to write
 * before this module existed. 27 call sites in total. Requiring the canonical
 * dotted form would mean editing all 27 - which is precisely the rewrite this
 * abstraction exists to prevent. So both forms are accepted and normalised,
 * and {@link toWireName} is idempotent for both wire flavours: normalising
 * twice is the same as normalising once.
 */

import { ALL, tauriName } from '../agent/stream/event-names';

/** Which wire convention a transport speaks. */
export type WireFlavor =
  /** Tauri IPC: dots are illegal, so every `.` becomes `-`. */
  | 'tauri'
  /** A local socket daemon: bus names travel verbatim, dots and all. */
  | 'socket';

/**
 * wire name -> bus name, built from the single frontend mirror of the backend
 * registry.
 *
 * A name whose wire and bus forms are identical maps to itself, so
 * `indexing-progress` and every legacy `agent-stream:*` name are keys here
 * too. Only a name the table can PROVE is a wire spelling of a dotted bus name
 * is reversed - nothing is guessed, because a wrong guess is
 * indistinguishable from a name that simply never fires.
 */
const WIRE_TO_BUS: ReadonlyMap<string, string> = new Map(ALL.map((bus) => [tauriName(bus), bus]));

/**
 * Bus name -> Tauri wire name: replace every `.` with `-`, change nothing
 * else. Mirrors `events::to_tauri_name` and `event-names.ts::tauriName`.
 *
 * Accepts either input form. `toTauriName(toTauriName(x)) === toTauriName(x)`.
 */
export function toTauriName(name: string): string {
  return tauriName(name);
}

/**
 * Any accepted spelling -> canonical dotted bus name.
 *
 * Three cases, in order:
 *
 * 1. The string is a known wire spelling -> its bus name.
 * 2. It contains a dot -> already a bus name (`haru:search.hits`).
 * 3. Otherwise it is dot-free by design, so bus and wire coincide: the legacy
 *    `agent-stream:*` family, the hyphenated WebView-only names
 *    (`lsp-diagnostics`), and the dynamic families whose ids are embedded
 *    (`pty-data-<id>`, `orchestrator:<taskId>`). Returned unchanged.
 *
 * Idempotent, and never guesses at case 1.
 */
export function toBusName(name: string): string {
  const known = WIRE_TO_BUS.get(name);
  if (known !== undefined) return known;
  return name;
}

/**
 * The name a given transport should actually match on the wire.
 *
 * `toWireName(name, 'tauri')` and `toWireName(name, 'socket')` both accept a
 * name written in EITHER convention, so a call site can be ported from the
 * Tauri spelling to the bus spelling one at a time without a flag day.
 */
export function toWireName(name: string, flavor: WireFlavor): string {
  return flavor === 'tauri' ? toTauriName(name) : toBusName(name);
}

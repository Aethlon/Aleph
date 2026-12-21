// Impact analysis — "who uses this?" — typed wrappers over the two Rust
// commands that expose `backend/src/indexer/impact_analyzer.rs` (registered at
// `lib.rs:2149-2150`):
//
//   get_impact_analysis (app_handle, dir, symbol_name: String,
//                        file_path: Option<String>) -> ImpactResult
//   get_dependency_map  (app_handle, dir, symbol_names: Vec<String>) -> String
//
// The 341-line analyzer was fully written and had zero callers outside the
// agent's own prompt context (`swarm/tools.rs`, `retrieval/smart_context.rs`)
// — nothing a human could ever look at. This module is the read side, and
// `projectBlastRadius` below is the projection the UI renders.
//
// Contract notes, read off the Rust:
//
//   - `file_path` disambiguates a name that exists in several files. Without
//     it the backend takes `WHERE s.name = ?1 LIMIT 1` (impact_analyzer.rs:239),
//     i.e. an arbitrary match - so the panel always passes the file when it
//     knows it, and says which file it resolved.
//   - A name the indexer has never seen is `Err`, not an empty result
//     (impact_analyzer.rs:236/246). `ImpactLookupError` keeps that distinct from
//     a real zero-impact symbol so the panel can say "not indexed" instead of
//     the much more dangerous "nothing uses this".
//   - `transitive_impact` is capped at `deps_traversal::MAX_IMPACT_DEPTH` and
//     its `depth` is the number of reverse edges from the queried symbol
//     (depth 1 = direct dependent). Depth is therefore meaningful; the count
//     is not a completeness guarantee, and the panel labels the tree as such.
//   - `risk_score` is the weighted sum at impact_analyzer.rs:381-384:
//     `dependents*0.3 + min(directDeps/10,1)*0.3 + maxDepth*0.2 + files*0.2`.
//     It is unbounded, so `riskLevel` bands it rather than pretending 1.0 is
//     the maximum. `in_cycle` escalates a band on its own, because a symbol in
//     a strongly-connected component cannot be changed in isolation.
import { invoke } from '../transport';

// -- DTOs (serde field names) ------------------------------------------------

export interface ImpactSymbolRef {
  name: string;
  file_path: string;
  kind: string;
  line: number;
}

export interface ImpactFileRef {
  path: string;
  affected_symbols: string[];
  depth: number;
}

export interface ImpactResult {
  /** What the symbol itself calls. */
  direct_deps: ImpactSymbolRef[];
  /** Symbols that call it - the immediate blast radius. */
  dependents: ImpactSymbolRef[];
  /** Reverse-BFS closure, capped, one entry per file at its minimum depth. */
  transitive_impact: ImpactFileRef[];
  risk_score: number;
  in_cycle: boolean;
  cycle_members: string[];
}

// -- Commands ----------------------------------------------------------------

/**
 * Blast radius for one symbol. Pass `filePath` whenever you know it - without
 * it the backend resolves the name with `LIMIT 1`, which can be the wrong file.
 * Rejects (rather than resolving empty) when the indexer has no such symbol.
 */
export async function getImpactAnalysis(
  dir: string,
  symbolName: string,
  filePath?: string | null,
): Promise<ImpactResult> {
  return invoke<ImpactResult>('get_impact_analysis', {
    dir,
    symbolName,
    filePath: filePath ?? null,
  });
}

/**
 * The plain-text dependency map for a set of symbols, as the agent sees it.
 * Unknown names are skipped silently by the backend (impact_analyzer.rs:158),
 * so an empty string means "none of those were indexed".
 */
export async function getDependencyMap(dir: string, symbolNames: string[]): Promise<string> {
  return invoke<string>('get_dependency_map', { dir, symbolNames });
}

// -- Errors ------------------------------------------------------------------

export type ImpactFailure = 'not-indexed' | 'backend';

/** Normalize a rejected `getImpactAnalysis` so the panel can say why. */
export function classifyImpactError(error: unknown): { failure: ImpactFailure; message: string } {
  const message =
    error instanceof Error
      ? error.message
      : typeof error === 'string'
        ? error
        : String((error as { message?: string })?.message ?? error ?? '');
  if (/not found/i.test(message)) {
    return { failure: 'not-indexed', message: message || 'Symbol is not in the index.' };
  }
  return { failure: 'backend', message: message || 'Impact analysis failed.' };
}

// -- Projection (pure) -------------------------------------------------------

export type RiskLevel = 'low' | 'moderate' | 'high' | 'severe';

/**
 * Band the backend's unbounded `risk_score`. The formula has no normalisation
 * (impact_analyzer.rs:381), so 1.0 is not "the top" — a symbol with 40
 * dependents clears 12.0. The cut points are the shape of the curve, not a
 * promise of calibration.
 */
export function riskLevel(score: number, inCycle = false): RiskLevel {
  const value = Number.isFinite(score) && score > 0 ? score : 0;
  let level: RiskLevel = 'low';
  if (value >= 10) level = 'severe';
  else if (value >= 5) level = 'high';
  else if (value >= 2) level = 'moderate';
  if (inCycle && level !== 'severe') level = level === 'high' ? 'severe' : 'high';
  return level;
}

export type BlastBucket = 'dependent' | 'transitive' | 'both';

export interface BlastNode {
  path: string;
  /** Short, display-only form of `path`. */
  name: string;
  depth: number;
  /** `dependent` when a `dependents` row names this file, `transitive` when
   *  only the closure does, `both` when the two agree. */
  bucket: BlastBucket;
  /** Symbols the closure attributes to this file. */
  affectedSymbols: string[];
  /** Symbols from the `dependents` list, joined for the direct rows. */
  dependentSymbols: string[];
  /** True when the file also declares the queried symbol. */
  isRoot: boolean;
  /** The `dependents` rows, for the depth-1 direct section. */
  sites: ImpactSymbolRef[];
}

export interface BlastDepthGroup {
  depth: number;
  label: string;
  nodes: BlastNode[];
}

export interface BlastRadius {
  symbol: string;
  riskScore: number;
  riskLevel: RiskLevel;
  inCycle: boolean;
  cycleMembers: string[];
  /** Symbols that reference the queried one. */
  dependents: ImpactSymbolRef[];
  /** Symbols the queried one references. */
  directDeps: ImpactSymbolRef[];
  /** Depth-ordered groups for the tree. Depth 1 is the direct ring. */
  groups: BlastDepthGroup[];
  /** Distinct files across dependents + closure, the queried file excluded. */
  affectedFileCount: number;
  affectedFiles: string[];
  /** 1 when only direct dependents, 2+ when the change travels. */
  maxDepth: number;
  /** True when nothing at all references the symbol. */
  isLeaf: boolean;
}

const DEPTH_LABELS: Record<number, string> = {
  1: 'Direct dependents',
  2: 'One hop out',
  3: 'Two hops out',
};

export function depthLabel(depth: number): string {
  if (depth <= 1) return DEPTH_LABELS[1];
  if (depth === 2) return DEPTH_LABELS[2];
  if (depth === 3) return DEPTH_LABELS[3];
  return `${depth - 1} hops out`;
}

function shortName(path: string): string {
  const parts = String(path || '').split(/[/\\]/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : String(path || '');
}

/**
 * Fold an `ImpactResult` into the tree the panel draws.
 *
 * Pure, so the risk banding, the direct/transitive merge, the depth ordering
 * and the leaf case are all assertable without a Tauri runtime or an index.
 * `rootPath` (the file the symbol was resolved in) is excluded from the file
 * count: a symbol that uses itself, or a sibling in the same file, is not blast
 * radius the reader needs to act on.
 */
export function projectBlastRadius(
  symbol: string,
  result: ImpactResult | null,
  rootPath?: string | null,
): BlastRadius {
  const root = typeof rootPath === 'string' ? rootPath : '';
  const dependents = Array.isArray(result?.dependents) ? result!.dependents : [];
  const directDeps = Array.isArray(result?.direct_deps) ? result!.direct_deps : [];
  const closure = Array.isArray(result?.transitive_impact) ? result!.transitive_impact : [];
  const inCycle = result?.in_cycle === true;
  const cycleMembers = Array.isArray(result?.cycle_members) ? result!.cycle_members.filter(Boolean) : [];

  const directByPath = new Map<string, ImpactSymbolRef[]>();
  for (const ref of dependents) {
    const path = ref?.file_path;
    if (!path) continue;
    const list = directByPath.get(path);
    if (list) list.push(ref);
    else directByPath.set(path, [ref]);
  }

  const nodes = new Map<string, BlastNode>();
  const ensure = (path: string): BlastNode => {
    let node = nodes.get(path);
    if (!node) {
      node = {
        path,
        name: shortName(path),
        depth: Number.MAX_SAFE_INTEGER,
        bucket: 'transitive',
        affectedSymbols: [],
        dependentSymbols: [],
        isRoot: path === root && root !== '',
        sites: [],
      };
      nodes.set(path, node);
    }
    return node;
  };

  for (const ref of dependents) {
    if (!ref?.file_path) continue;
    const node = ensure(ref.file_path);
    node.bucket = node.bucket === 'transitive' ? 'both' : 'dependent';
    node.depth = Math.min(node.depth, 1);
    node.sites.push(ref);
    node.dependentSymbols.push(ref.name);
  }

  for (const file of closure) {
    const path = file?.path;
    if (!path) continue;
    const node = ensure(path);
    const depth = Number.isFinite(file.depth) && file.depth > 0 ? file.depth : 1;
    node.depth = Math.min(node.depth, depth);
    if (node.bucket === 'transitive' && !node.sites.length) node.bucket = 'transitive';
    for (const name of Array.isArray(file.affected_symbols) ? file.affected_symbols : []) {
      if (name && !node.affectedSymbols.includes(name)) node.affectedSymbols.push(name);
    }
  }

  // A file that is its own dependent is noise, not blast radius.
  for (const [path, node] of [...nodes.entries()]) {
    if (root !== '' && path === root) {
      nodes.delete(path);
      continue;
    }
    if (!node.sites.length && node.affectedSymbols.length === 0) nodes.delete(path);
  }

  const all = [...nodes.values()].sort(
    (a, b) => a.depth - b.depth || a.path.localeCompare(b.path),
  );

  const buckets = new Map<number, BlastNode[]>();
  for (const node of all) {
    const list = buckets.get(node.depth);
    if (list) list.push(node);
    else buckets.set(node.depth, [node]);
  }

  const groups: BlastDepthGroup[] = [...buckets.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([depth, groupNodes]) => ({ depth, label: depthLabel(depth), nodes: groupNodes }));

  const score = Number.isFinite(result?.risk_score) ? (result!.risk_score as number) : 0;

  return {
    symbol,
    riskScore: score,
    riskLevel: riskLevel(score, inCycle),
    inCycle,
    cycleMembers,
    dependents,
    directDeps,
    groups,
    affectedFileCount: all.length,
    affectedFiles: all.map((n) => n.path),
    maxDepth: all.reduce((max, n) => Math.max(max, n.depth), 0),
    isLeaf: all.length === 0,
  };
}

/** One-line honest summary for the panel header. */
export function describeBlastRadius(blast: BlastRadius): string {
  if (blast.isLeaf) return 'Nothing in the index references this symbol.';
  const dependents = blast.dependents.length;
  const files = blast.affectedFileCount;
  const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;
  if (blast.maxDepth <= 1) {
    return `${plural(dependents, 'symbol')} in ${plural(files, 'file')} reference this.`;
  }
  return `${plural(dependents, 'symbol')} reference this directly, reaching ${plural(
    files,
    'file',
  )} up to ${blast.maxDepth} hops out.`;
}

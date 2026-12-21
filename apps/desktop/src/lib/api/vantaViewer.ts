import { invoke } from '../transport';

// ── Viewer window ────────────────────────────────────────────────────────────
// The VANTA inspector runs in its own Tauri window, the same way the agent
// window does. These are the read-only commands `backend/src/vanta/viewer.rs`
// exposes; nothing here mutates the index.

/** Projects with a service currently open, as absolute paths. */
export function viewerProjects(): Promise<string[]> {
  return invoke('vanta_viewer_projects');
}

/** The reconstructed Merkle tree for a project. */
export function viewerMerkle(dir: string): Promise<MerkleView> {
  return invoke('vanta_viewer_merkle', { dir });
}

/** Every content hash the store holds, in path order. */
export function viewerFingerprints(dir: string): Promise<FileFingerprintView[]> {
  return invoke('vanta_viewer_fingerprints', { dir });
}

/** One file's declarations, or `known: false` when the store has never seen it. */
export function viewerFile(dir: string, path: string): Promise<FileDetailView> {
  return invoke('vanta_viewer_file', { dir, path });
}

/** Every edge in and out of one symbol. Takes an id or a qualified name. */
export function viewerSymbolEdges(dir: string, symbol: string): Promise<SymbolEdgeView> {
  return invoke('vanta_viewer_symbol_edges', { dir, symbol });
}

/**
 * The most-connected symbols as a drawable dependency graph.
 *
 * One node per symbol — unlike `graph_overview`, which collapses symbols into
 * communities and so cannot show a dependency. `limit` raises the node budget
 * from 120 to at most 400.
 */
export function viewerSymbolGraph(dir: string, limit?: number): Promise<ViewerGraphJson> {
  return invoke('vanta_viewer_symbol_graph', { dir, limit });
}

/** A bounded weighted adjacency window over the same ranked symbols. */
export function viewerAdjacency(dir: string, limit?: number): Promise<AdjacencyView> {
  return invoke('vanta_viewer_adjacency', { dir, limit });
}

/**
 * The file-by-file dependency matrix: which files reach which files.
 *
 * This is the one that answers "if I change this, which files break" — a change
 * lands in files, and the backend sizes the cap for files (400 by default, 4,000
 * maximum) rather than hiding most of the repository to stay legible.
 */
export function viewerFileAdjacency(dir: string, limit?: number): Promise<AdjacencyView> {
  return invoke('vanta_viewer_file_adjacency', { dir, limit });
}

/**
 * The blast radius of a change to one symbol.
 *
 * Files nearest first, each with the affected symbols it declares, the channel the
 * relationship was recorded on and the confidence it carries — so a reader can
 * tell a fact from a guess without a second lookup.
 */
export function viewerBlast(
  dir: string,
  symbol: string,
  opts: { class?: string; depth?: number; limit?: number } = {},
): Promise<BlastView> {
  return invoke('vanta_viewer_blast', { dir, symbol, ...opts });
}

/** The symbols the most code reaches, with their cycle membership. */
export function viewerHotspots(dir: string, limit?: number): Promise<HotspotView[]> {
  return invoke('vanta_viewer_hotspots', { dir, limit });
}

/**
 * One hop of relationships out from any node — a symbol id, a name, a path or a
 * community aggregate.
 *
 * Goes through `graph_expand` rather than a viewer command because that is
 * already the bounded one-hop read, and a second implementation of "the
 * neighbourhood" is a second set of caps to keep in agreement.
 */
export function memoryApiGraphExpand(
  dir: string,
  nodeId: string,
  limit?: number,
): Promise<{ nodes: ViewerGraphNode[]; edges: ViewerGraphEdge[]; truncated: boolean }> {
  return invoke('graph_expand', { dir, nodeId, limit });
}

// -- Graph payload ------------------------------------------------------------

export interface ViewerGraphNode {
  id: string;
  label: string;
  node_type: string;
  file: string | null;
  line: number | null;
  metadata: {
    symbol_kind?: string;
    qualified_name?: string;
    language?: string;
    entity_id?: number;
    /** How many relationships point at this symbol — its blast radius. */
    in_degree?: number;
    /** How many relationships this symbol makes — its fragility. */
    out_degree?: number;
    community?: string;
    community_name?: string;
    [key: string]: unknown;
  };
}

export interface ViewerGraphEdge {
  source: string;
  target: string;
  kind: string;
  weight: number | null;
  in_cycle: boolean;
}

export interface ViewerGraphJson {
  nodes: ViewerGraphNode[];
  edges: ViewerGraphEdge[];
  truncated: boolean;
}

export interface AdjacencyView {
  /** Axis labels: `axis[i]` names both row `i` and column `i`. */
  axis: string[];
  axis_files: (string | null)[];
  rows: number;
  /** Sparse: only pairs with at least one relationship have a cell. */
  cells: { row: number; col: number; weight: number }[];
  max_weight: number;
  total_symbols: number;
  truncated: boolean;
}

export interface HotspotView {
  id: string;
  label: string;
  file: string | null;
  line: number;
  kind: string;
  in_degree: number;
  out_degree: number;
  in_cycle: boolean;
}

/** One symbol inside an affected file. */
export interface BlastSymbol {
  id: string;
  name: string;
  qualified_name: string;
  kind: string;
  start_line: number;
  /** The channel the relationship was recorded on, e.g. `callers`. */
  channel: string;
  confidence: number;
  /** Hops from the seed. 1 is a direct reference. */
  hops: number;
}

/** One file the change reaches. */
export interface BlastFile {
  path: string;
  /** `direct` references the change; `transitive` reaches it through other code. */
  reach: 'direct' | 'transitive';
  hops: number;
  /** Summed confidence of the relationships crossing into this file. */
  weight: number;
  symbols: BlastSymbol[];
}

export interface BlastView {
  seeds: {
    id: string;
    name: string;
    qualified_name: string;
    kind: string;
    file: string | null;
    start_line: number;
  }[];
  files: BlastFile[];
  /** Edges below the confidence floor: recorded, not propagating, still reported. */
  caveats: { other: string; channel: string; confidence: number }[];
  symbol_total: number;
  file_total: number;
  truncated: boolean;
  /** The depth the walk actually reached, which can be less than asked for. */
  depth_reached: number;
  class: string;
  channels: string[];
}

/**
 * The change classes a reader may choose between.
 *
 * The class decides *which* relationships propagate, and it is the difference
 * between "these two files" and "the whole repository". A body change is local; a
 * signature change reaches every caller, importer and test.
 */
export const CHANGE_CLASSES = [
  { id: 'body', label: 'Body only', hint: 'Nothing outside the symbol can observe this.' },
  { id: 'interface', label: 'Signature', hint: 'Callers, importers and tests may be wrong.' },
  { id: 'dependency', label: 'Imports', hint: 'Importers and dependents; the signature is unchanged.' },
  { id: 'structural', label: 'Structure', hint: 'The declaration shape moved.' },
  { id: 'identity', label: 'Renamed', hint: 'The name moved; every reference must be re-resolved.' },
  { id: 'created', label: 'New symbol', hint: 'Dependents are unknown until references resolve.' },
  { id: 'deleted', label: 'Removed', hint: 'The mirror of a new symbol.' },
] as const;

export type ChangeClassId = (typeof CHANGE_CLASSES)[number]['id'];

// ── Types ───────────────────────────────────────────────────────────────────

export interface MerkleView {
  root_hash: number;
  file_count: number;
  directory_count: number;
  root: MerkleNodeView;
}

export interface MerkleNodeView {
  hash: number;
  kind: 'file' | 'directory';
  path: string;
  /** File leaves beneath this node, counting itself if it is one. */
  files: number;
  children: MerkleNodeView[];
}

export interface FileFingerprintView {
  path: string;
  content_hash: number;
}

export interface FileDetailView {
  path: string;
  known: boolean;
  file_id: string | null;
  symbols: SymbolDetailView[];
}

export interface SymbolDetailView {
  id: string;
  name: string;
  qualified_name: string;
  kind: string;
  container: string | null;
  start_line: number;
  end_line: number;
  fingerprint: FingerprintView;
}

/**
 * The five fingerprint levels that decide how far a change propagates.
 * `behavior` is 0 when not computed — which is not the same as unchanged.
 */
export interface FingerprintView {
  identity: number;
  structure: number;
  interface: number;
  dependency: number;
  behavior: number;
  has_behavior: boolean;
}

export interface SymbolEdgeView {
  found: boolean;
  symbol: string;
  qualified_name: string;
  kind: string;
  file: string | null;
  out: EdgeDetailView[];
  inbound: EdgeDetailView[];
}

export interface EdgeDetailView {
  source: string;
  target: string;
  other_name: string;
  channel: string;
  confidence: number;
  drives_impact: boolean;
  is_caveat: boolean;
  evidence: string;
}

/**
 * A hash rendered the way the index stores it: unsigned 64-bit.
 *
 * `u64` crosses the Tauri boundary as a JSON number, which JavaScript reads as a
 * double. A hash above 2^53 loses its low bits, so `hexOf` is used for display
 * and equality rather than the raw number.
 */
export function hexOf(value: number): string {
  if (!Number.isFinite(value) || value < 0) return '0';
  return BigInt.asUintN(64, BigInt(value)).toString(16);
}

/** A channel's display name, matching `Channel::ALL`. */
export const CHANNELS = [
  'callers',
  'callees',
  'type_users',
  'importers',
  'dependencies',
  'dependents',
  'tests',
] as const;

export type ChannelName = (typeof CHANNELS)[number];

/** What a channel means, for a tooltip. */
export const CHANNEL_DESCRIPTIONS: Record<ChannelName, string> = {
  callers: 'Symbols whose body calls this one.',
  callees: 'Symbols this one calls.',
  type_users: 'Symbols that reference this one in a type position.',
  importers: 'Files that import the defining file.',
  dependencies: 'Symbols this one depends on.',
  dependents: 'Symbols that depend on this one.',
  tests: 'Tests that exercise this one.',
};

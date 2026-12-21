import type { UniverseNode, UniverseRepo } from '../../lib/api/vantaUniverse';
import {
  shadeModuleColor,
  type RgbaTuple,
  type VantaPalette,
} from './colorTokens';

export interface Point2D {
  x: number;
  y: number;
}

export interface ModuleZone {
  repoId: string;
  moduleId: string;
  uid: string;
  label: string;
  count: number;
  cx: number;
  cy: number;
  radius: number;
  hull: Point2D[];
  color: RgbaTuple;
  topHubIdx: number;
}

export interface RepoBoundsZone {
  repo: UniverseRepo;
  cx: number;
  cy: number;
  radius: number;
  hull: Point2D[];
  nodeCount: number;
  topModules: string[];
}

/**
 * Strips raw backend bucket prefixes (`dir:`, `domain:`) and redundant boilerplate
 * segments so every logical group label reads like a crisp subsystem name.
 */
export function formatModuleLabel(moduleId: string, rawLabel?: string | null): string {
  const candidate = (rawLabel && rawLabel.trim()) || moduleId;
  const stripped = candidate
    .replace(/^domain:/i, '')
    .replace(/^dir:/i, '')
    .replace(/^mod::/i, '')
    .replace(/\\/g, '/');

  if (!stripped || stripped === 'root') return 'root';

  const parts = stripped
    .split('/')
    .filter(
      (p) =>
        p.length > 0 &&
        !['src', 'lib', 'app', '__tests__', 'tests', 'test'].includes(p.toLowerCase()),
    );

  if (parts.length === 0) return stripped.split('/').pop() || 'core';
  if (parts.length <= 2) return parts.join('/');
  return `${parts[0]}/${parts[parts.length - 1]}`;
}

/**
 * Condenses verbose qualified symbol names (`crate::foo::bar::MyStruct::new`)
 * into legible identifiers while keeping short scoped context.
 */
export function shortSymbolLabel(rawLabel: string, maxLen = 28): string {
  const trimmed = rawLabel.trim();
  if (!trimmed) return 'symbol';

  // Handle Rust `::` or TypeScript `/` paths
  let short = trimmed;
  if (trimmed.includes('::')) {
    const segs = trimmed.split('::').filter(Boolean);
    short = segs.length >= 2 ? segs.slice(-2).join('::') : segs[0] ?? trimmed;
  } else if (trimmed.includes('/') && !trimmed.includes(' ')) {
    const segs = trimmed.split('/').filter(Boolean);
    short = segs[segs.length - 1] ?? trimmed;
  }

  if (short.length <= maxLen) return short;
  return `${short.slice(0, maxLen - 1)}…`;
}

/**
 * Andrew's monotone chain 2D convex hull with outward padding from centroid.
 */
export function computePaddedHull(
  points: Point2D[],
  cx: number,
  cy: number,
  padding: number,
): Point2D[] {
  if (points.length === 0) return [];
  if (points.length === 1) {
    return regularOctagon(points[0].x, points[0].y, Math.max(24, padding));
  }
  if (points.length === 2) {
    const mx = (points[0].x + points[1].x) * 0.5;
    const my = (points[0].y + points[1].y) * 0.5;
    const r = Math.hypot(points[1].x - points[0].x, points[1].y - points[0].y) * 0.5 + padding;
    return regularOctagon(mx, my, Math.max(28, r));
  }

  const sorted = [...points].sort((a, b) => (a.x !== b.x ? a.x - b.x : a.y - b.y));
  const cross = (o: Point2D, a: Point2D, b: Point2D) =>
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);

  const lower: Point2D[] = [];
  for (const p of sorted) {
    while (lower.length >= 2 && cross(lower[lower.length - 2], lower[lower.length - 1], p) <= 0) {
      lower.pop();
    }
    lower.push(p);
  }

  const upper: Point2D[] = [];
  for (let i = sorted.length - 1; i >= 0; i--) {
    const p = sorted[i];
    while (upper.length >= 2 && cross(upper[upper.length - 2], upper[upper.length - 1], p) <= 0) {
      upper.pop();
    }
    upper.push(p);
  }

  lower.pop();
  upper.pop();
  const hull = lower.concat(upper);
  if (hull.length < 3) {
    return regularOctagon(cx, cy, Math.max(28, padding));
  }

  // Push each hull vertex outward along its vector from centroid so nodes sit comfortably inside
  return hull.map((p) => {
    const dx = p.x - cx;
    const dy = p.y - cy;
    const d = Math.hypot(dx, dy) || 1;
    return {
      x: p.x + (dx / d) * padding,
      y: p.y + (dy / d) * padding,
    };
  });
}

function regularOctagon(cx: number, cy: number, r: number): Point2D[] {
  const pts: Point2D[] = [];
  for (let i = 0; i < 8; i++) {
    const a = (i * Math.PI * 2) / 8;
    pts.push({ x: cx + Math.cos(a) * r, y: cy + Math.sin(a) * r });
  }
  return pts;
}

/**
 * Groups visible nodes into logical module/subsystem envelopes with convex hulls
 * and top hub references for clean structural visualization.
 */
export function buildModuleZones(
  nodes: UniverseNode[],
  xs: Float32Array,
  ys: Float32Array,
  repoMap: Map<string, UniverseRepo>,
  palette: VantaPalette,
  visibleRepoIds: Record<string, boolean>,
  scopeRepoId: string | null,
): ModuleZone[] {
  const buckets = new Map<
    string,
    {
      repoId: string;
      moduleId: string;
      rawLabel: string;
      points: Point2D[];
      sx: number;
      sy: number;
      topHubIdx: number;
      topCentrality: number;
    }
  >();

  for (let i = 0; i < nodes.length && i < xs.length; i++) {
    const n = nodes[i];
    if (scopeRepoId && n.repoId !== scopeRepoId) continue;
    if (visibleRepoIds[n.repoId] === false) continue;
    const wx = xs[i];
    const wy = ys[i];
    if (!Number.isFinite(wx) || !Number.isFinite(wy)) continue;

    const key = `${n.repoId}::${n.moduleId}`;
    let entry = buckets.get(key);
    if (!entry) {
      const repo = repoMap.get(n.repoId);
      const modMeta = repo?.modules.find((m) => m.id === n.moduleId);
      entry = {
        repoId: n.repoId,
        moduleId: n.moduleId,
        rawLabel: modMeta?.label ?? n.moduleLabel ?? n.moduleId,
        points: [],
        sx: 0,
        sy: 0,
        topHubIdx: i,
        topCentrality: n.centrality,
      };
      buckets.set(key, entry);
    }
    entry.points.push({ x: wx, y: wy });
    entry.sx += wx;
    entry.sy += wy;
    if (n.centrality > entry.topCentrality) {
      entry.topCentrality = n.centrality;
      entry.topHubIdx = i;
    }
  }

  const zones: ModuleZone[] = [];
  for (const b of buckets.values()) {
    if (b.points.length < 2) continue;
    const cx = b.sx / b.points.length;
    const cy = b.sy / b.points.length;
    let maxDist = 0;
    for (const p of b.points) {
      const d = Math.hypot(p.x - cx, p.y - cy);
      if (d > maxDist) maxDist = d;
    }
    const repo = repoMap.get(b.repoId);
    const repoBase = palette.repos[(repo?.colorIndex ?? 0) % palette.repos.length];
    const modIdx = repo?.modules.findIndex((m) => m.id === b.moduleId) ?? 0;
    const offset = ((Math.max(0, modIdx) % 7) / 7);
    const color = shadeModuleColor(repoBase, offset, 0.25);

    const hull = computePaddedHull(b.points, cx, cy, 26);
    zones.push({
      repoId: b.repoId,
      moduleId: b.moduleId,
      uid: `${b.repoId}::mod::${b.moduleId}`,
      label: formatModuleLabel(b.moduleId, b.rawLabel),
      count: b.points.length,
      cx,
      cy,
      radius: Math.max(36, maxDist + 26),
      hull,
      color,
      topHubIdx: b.topHubIdx,
    });
  }

  zones.sort((a, b) => b.count - a.count);
  return zones;
}

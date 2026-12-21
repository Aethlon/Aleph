import type {
  CrossRepoDependency,
  UniverseEdge,
  UniverseNode,
  UniverseRepo,
} from '../../lib/api/vantaUniverse';
import { SpatialQuadtree } from './quadtree';

export type VantaLayoutMode = 'organic' | 'community' | 'dependency' | 'focus';

export interface RepoLayoutState {
  repoId: string;
  x: number;
  y: number;
  radius: number;
  vx: number;
  vy: number;
  pinned: boolean;
  totalNodes: number;
}

export interface ModuleAnchorState {
  moduleId: string;
  repoId: string;
  x: number;
  y: number;
  count: number;
}

export interface SimulationInput {
  repositories: UniverseRepo[];
  nodes: UniverseNode[];
  edges: UniverseEdge[];
  crossRepoDependencies: CrossRepoDependency[];
  mode: VantaLayoutMode;
  focusNodeUid?: string | null;
  focusRepoId?: string | null;
}

export interface SimulationSnapshot {
  xs: Float32Array;
  ys: Float32Array;
  repoCenters: Array<{ repoId: string; x: number; y: number; radius: number }>;
  moduleCentroids: Array<{ repoId: string; moduleId: string; x: number; y: number }>;
  settled: boolean;
  iteration: number;
}

function hashString(input: string): number {
  let h = 2166136261;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

/**
 * Mulberry32 deterministic PRNG so each seed starts organically asymmetric
 * without ever forming geometric circles, grids, or spirals.
 */
function seededRandom(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export function computeRepoRadius(repo: Pick<UniverseRepo, 'totalNodes' | 'moduleCount'>): number {
  if (!repo.totalNodes || repo.totalNodes <= 0) {
    return 95;
  }
  const effectiveNodes = Math.max(100, repo.totalNodes);
  const scaled = Math.sqrt(effectiveNodes) * 1.65 + Math.log1p(repo.moduleCount || 1) * 14;
  return Math.max(170, Math.min(440, scaled));
}

export class TwoLevelForceSimulation {
  private repos: RepoLayoutState[] = [];
  private repoIndexById = new Map<string, number>();
  private nodeCount = 0;
  private xs = new Float32Array(0);
  private ys = new Float32Array(0);
  private masses = new Float32Array(0);
  private dx = new Float32Array(0);
  private dy = new Float32Array(0);
  private prevDx = new Float32Array(0);
  private prevDy = new Float32Array(0);
  private nodeRepoIdx = new Int32Array(0);
  private nodeModuleHash = new Float32Array(0);
  private nodeModOffsetsX = new Float32Array(0);
  private nodeModOffsetsY = new Float32Array(0);
  private nodeModuleKeys: string[] = [];
  private nodeFlowBias = new Float32Array(0);
  private nodeFocusHop = new Int8Array(0);

  private edgeSrc = new Int32Array(0);
  private edgeDst = new Int32Array(0);
  private edgeWeight = new Float32Array(0);
  private edgeSameModule = new Uint8Array(0);
  private edgeCrossRepo = new Uint8Array(0);
  private repoNodeBuckets: number[][] = [];
  private crossRepoPairs: Array<{ a: number; b: number; weight: number }> = [];

  private quadtree = new SpatialQuadtree();
  private forceAcc = new Float64Array(2);
  private mode: VantaLayoutMode = 'organic';
  private focusNodeIdx = -1;
  private iteration = 0;
  private settled = false;
  private energy = 1;

  load(input: SimulationInput): void {
    this.mode = input.mode;
    this.iteration = 0;
    this.settled = false;
    this.energy = 1;

    // 1. Initialize global repo cluster centroids (persisted when available)
    this.repos = [];
    this.repoIndexById.clear();
    const unplaced: number[] = [];

    for (let i = 0; i < input.repositories.length; i++) {
      const repo = input.repositories[i];
      const radius = computeRepoRadius(repo);
      const hasSaved = Boolean(
        repo.persistedPos &&
          Number.isFinite(repo.persistedPos.x) &&
          Number.isFinite(repo.persistedPos.y),
      );
      const state: RepoLayoutState = {
        repoId: repo.id,
        x: hasSaved ? repo.persistedPos!.x : 0,
        y: hasSaved ? repo.persistedPos!.y : 0,
        radius,
        vx: 0,
        vy: 0,
        pinned: Boolean(repo.persistedPos?.pinned),
        totalNodes: repo.totalNodes,
      };
      this.repoIndexById.set(repo.id, i);
      this.repos.push(state);
      if (!hasSaved) unplaced.push(i);
    }

    // Place unpinned / unsaved repos in a balanced compact phyllotaxis constellation
    // so multi-repo universes stay cohesive without sprawling across tens of thousands of pixels.
    for (let k = 0; k < unplaced.length; k++) {
      const rIdx = unplaced[k];
      const r = this.repos[rIdx];
      const rng = seededRandom(hashString(r.repoId) ^ (k * 9973));
      const angle = k * 2.399963 + (rng() - 0.5) * 0.35;
      const dist = k === 0 && this.repos.length > 1 ? 0 : 420 + Math.sqrt(k) * 440 + rng() * 120;
      r.x = Math.cos(angle) * dist;
      r.y = Math.sin(angle) * dist * 0.86;
    }

    this.crossRepoPairs = [];
    for (const dep of input.crossRepoDependencies) {
      const a = this.repoIndexById.get(dep.sourceRepoId);
      const b = this.repoIndexById.get(dep.targetRepoId);
      if (a !== undefined && b !== undefined && a !== b) {
        this.crossRepoPairs.push({ a, b, weight: dep.weight });
      }
    }

    // Pre-relax global repo positions so no two clusters ever start overlapping
    this.resolveGlobalClusterOverlap(64);

    // 2. Initialize internal symbol buffers
    const n = input.nodes.length;
    this.nodeCount = n;
    this.xs = new Float32Array(n);
    this.ys = new Float32Array(n);
    this.masses = new Float32Array(n);
    this.dx = new Float32Array(n);
    this.dy = new Float32Array(n);
    this.prevDx = new Float32Array(n);
    this.prevDy = new Float32Array(n);
    this.nodeRepoIdx = new Int32Array(n);
    this.nodeModuleHash = new Float32Array(n);
    this.nodeModOffsetsX = new Float32Array(n);
    this.nodeModOffsetsY = new Float32Array(n);
    this.nodeModuleKeys = new Array(n);
    this.nodeFlowBias = new Float32Array(n);
    this.nodeFocusHop = new Int8Array(n);
    this.repoNodeBuckets = Array.from({ length: this.repos.length }, () => []);

    const uidToIdx = new Map<string, number>();

    // Pre-assign evenly distributed, non-overlapping logical module basins inside each repository
    const modsPerRepo = new Map<number, string[]>();
    const seenModKeys = new Set<string>();
    for (let i = 0; i < n; i++) {
      const node = input.nodes[i];
      const rIdx = this.repoIndexById.get(node.repoId) ?? 0;
      const modKey = `${node.repoId}::${node.moduleId}`;
      if (!seenModKeys.has(modKey)) {
        seenModKeys.add(modKey);
        const list = modsPerRepo.get(rIdx) ?? [];
        list.push(modKey);
        modsPerRepo.set(rIdx, list);
      }
    }

    const moduleBasins = new Map<string, { ox: number; oy: number }>();
    for (const [rIdx, keys] of modsPerRepo.entries()) {
      const repoState = this.repos[rIdx];
      const repoRadius = repoState?.radius ?? 260;
      const totalMods = Math.max(1, keys.length);
      for (let m = 0; m < keys.length; m++) {
        const modKey = keys[m];
        const mrng = seededRandom(hashString(modKey));
        if (totalMods === 1) {
          moduleBasins.set(modKey, { ox: 0, oy: 0 });
        } else {
          // Sunburst/phyllotaxis packing fills the entire repository interior evenly (no hollow ring!)
          const angle = m * 2.399963 + (mrng() - 0.5) * 0.25;
          const radialFrac = Math.sqrt((m + 0.45) / totalMods);
          const dist = repoRadius * 0.72 * radialFrac;
          moduleBasins.set(modKey, {
            ox: Math.cos(angle) * dist,
            oy: Math.sin(angle) * dist * 0.9,
          });
        }
      }
    }

    for (let i = 0; i < n; i++) {
      const node = input.nodes[i];
      uidToIdx.set(node.uid, i);
      const rIdx = this.repoIndexById.get(node.repoId) ?? 0;
      this.nodeRepoIdx[i] = rIdx;
      if (this.repoNodeBuckets[rIdx]) {
        this.repoNodeBuckets[rIdx].push(i);
      }

      const repoState = this.repos[rIdx];
      const modKey = `${node.repoId}::${node.moduleId}`;
      this.nodeModuleKeys[i] = modKey;
      this.nodeModuleHash[i] = (hashString(modKey) % 1000) / 1000;

      const basin = moduleBasins.get(modKey) ?? { ox: 0, oy: 0 };
      this.nodeModOffsetsX[i] = basin.ox;
      this.nodeModOffsetsY[i] = basin.oy;

      // Seed node inside its module core using organic gaussian-like spread (hubs at center, leaves radiating)
      const nrng = seededRandom(hashString(node.uid));
      const ang = nrng() * Math.PI * 2;
      const radialRand = (nrng() + nrng()) * 0.5;
      const spread = (1 - Math.min(0.75, node.centrality * 0.68)) * radialRand * 44;
      this.xs[i] = (repoState?.x ?? 0) + basin.ox + Math.cos(ang) * spread;
      this.ys[i] = (repoState?.y ?? 0) + basin.oy + Math.sin(ang) * spread;

      this.masses[i] = 1 + Math.sqrt(Math.max(0, node.degree)) * 0.25;
      const degTotal = node.inDegree + node.outDegree + 1;
      this.nodeFlowBias[i] = (node.inDegree - node.outDegree) / degTotal;
    }

    // 3. Build edge arrays
    const srcList: number[] = [];
    const dstList: number[] = [];
    const wList: number[] = [];
    const sameModList: number[] = [];
    const crossList: number[] = [];
    const adj: number[][] = Array.from({ length: n }, () => []);

    for (const edge of input.edges) {
      const s = uidToIdx.get(edge.source);
      const t = uidToIdx.get(edge.target);
      if (s === undefined || t === undefined || s === t) continue;
      srcList.push(s);
      dstList.push(t);
      wList.push(edge.weight || 1);
      sameModList.push(this.nodeModuleKeys[s] === this.nodeModuleKeys[t] ? 1 : 0);
      crossList.push(edge.crossRepo ? 1 : 0);
      adj[s].push(t);
      adj[t].push(s);
    }

    this.edgeSrc = new Int32Array(srcList);
    this.edgeDst = new Int32Array(dstList);
    this.edgeWeight = new Float32Array(wList);
    this.edgeSameModule = new Uint8Array(sameModList);
    this.edgeCrossRepo = new Uint8Array(crossList);

    // 4. Focus BFS distance for 'focus' layout mode
    this.focusNodeIdx = input.focusNodeUid ? (uidToIdx.get(input.focusNodeUid) ?? -1) : -1;
    this.nodeFocusHop.fill(99);
    if (this.focusNodeIdx >= 0) {
      const q: number[] = [this.focusNodeIdx];
      this.nodeFocusHop[this.focusNodeIdx] = 0;
      let head = 0;
      while (head < q.length) {
        const u = q[head++];
        const d = this.nodeFocusHop[u];
        if (d >= 3) continue;
        for (const v of adj[u]) {
          if (this.nodeFocusHop[v] > d + 1) {
            this.nodeFocusHop[v] = d + 1;
            q.push(v);
          }
        }
      }
    }
  }

  setMode(mode: VantaLayoutMode, focusNodeUid?: string | null): void {
    this.mode = mode;
    this.settled = false;
    this.energy = Math.max(this.energy, 0.45);
    this.iteration = Math.min(this.iteration, 18);
    if (focusNodeUid !== undefined) {
      // Soft wake; caller may pass focusNodeUid on load if BFS hop shell needed
      this.energy = 0.8;
    }
  }

  private resolveGlobalClusterOverlap(iterations: number): void {
    const minInterClusterGap = 320;
    for (let step = 0; step < iterations; step++) {
      let moved = 0;
      for (let i = 0; i < this.repos.length; i++) {
        for (let j = i + 1; j < this.repos.length; j++) {
          const a = this.repos[i];
          const b = this.repos[j];
          const dx = b.x - a.x;
          const dy = b.y - a.y;
          const dist = Math.hypot(dx, dy) || 0.01;
          const minDist = a.radius + b.radius + minInterClusterGap;
          if (dist < minDist) {
            const push = (minDist - dist) * 0.52;
            const nx = dx / dist;
            const ny = dy / dist;
            if (!a.pinned && !b.pinned) {
              a.x -= nx * push;
              a.y -= ny * push;
              b.x += nx * push;
              b.y += ny * push;
            } else if (!a.pinned) {
              a.x -= nx * push * 2;
              a.y -= ny * push * 2;
            } else if (!b.pinned) {
              b.x += nx * push * 2;
              b.y += ny * push * 2;
            }
            moved += push;
          }
        }
      }

      // Gentle pull along real cross-repo dependencies without ever breaching minDist
      for (const pair of this.crossRepoPairs) {
        const a = this.repos[pair.a];
        const b = this.repos[pair.b];
        const dx = b.x - a.x;
        const dy = b.y - a.y;
        const dist = Math.hypot(dx, dy) || 1;
        const desired = a.radius + b.radius + minInterClusterGap * 1.15;
        if (dist > desired * 1.45) {
          const pull = (dist - desired * 1.45) * 0.04;
          const nx = dx / dist;
          const ny = dy / dist;
          if (!a.pinned) {
            a.x += nx * pull;
            a.y += ny * pull;
          }
          if (!b.pinned) {
            b.x -= nx * pull;
            b.y -= ny * pull;
          }
        }
      }
      if (moved < 0.25) break;
    }
  }

  step(batchIterations = 1): SimulationSnapshot {
    if (this.nodeCount === 0 || this.settled) {
      return this.snapshot();
    }

    const modeCommunityBoost =
      this.mode === 'community' ? 2.6 : this.mode === 'organic' ? 1.45 : 1.05;
    const modeFlowStrength = this.mode === 'dependency' ? 0.12 : 0.0;
    const baseKr = this.mode === 'community' ? 10.5 : 13.5;
    const gravityStrength = this.mode === 'community' ? 0.018 : 0.032;
    const moduleAnchorStrength = this.mode === 'community' ? 0.22 : 0.135;
    const softeningSq = 180;

    for (let iter = 0; iter < batchIterations; iter++) {
      this.prevDx.set(this.dx);
      this.prevDy.set(this.dy);
      this.dx.fill(0);
      this.dy.fill(0);

      // 1. Per-repo Barnes-Hut repulsion + gravity + module cohesion
      for (let r = 0; r < this.repos.length; r++) {
        const repo = this.repos[r];
        const bucket = this.repoNodeBuckets[r];
        if (!bucket || bucket.length === 0) continue;

        this.quadtree.build(this.xs, this.ys, this.masses, bucket);
        // Scale repulsion inversely with sqrt(bucket.length) so large repos don't explode onto an outer rim
        const kr = baseKr / Math.max(1, Math.sqrt(bucket.length) * 0.36);
        const modAnchorX = repo.x;
        const modAnchorY = repo.y;

        for (let bIdx = 0; bIdx < bucket.length; bIdx++) {
          const i = bucket[bIdx];
          this.forceAcc[0] = 0;
          this.forceAcc[1] = 0;
          this.quadtree.accumulateRepulsion(
            i,
            this.xs[i],
            this.ys[i],
            this.masses[i],
            0.72,
            kr,
            softeningSq,
            this.forceAcc,
          );

          // Gravity toward repo center
          const gx = modAnchorX - this.xs[i];
          const gy = modAnchorY - this.ys[i];
          this.forceAcc[0] += gx * gravityStrength;
          this.forceAcc[1] += gy * gravityStrength;

          // Subtle organic community basin attraction (preserves natural sub-clusters)
          const mx = repo.x + this.nodeModOffsetsX[i] - this.xs[i];
          const my = repo.y + this.nodeModOffsetsY[i] - this.ys[i];
          this.forceAcc[0] += mx * moduleAnchorStrength;
          this.forceAcc[1] += my * moduleAnchorStrength;

          // Dependency DAG flow mode: softly bias callers left, callees right inside cluster
          if (modeFlowStrength > 0) {
            const targetX = repo.x + this.nodeFlowBias[i] * repo.radius * 0.7;
            this.forceAcc[0] += (targetX - this.xs[i]) * modeFlowStrength;
          }

          // Focus mode: tighten k-hop neighborhood around focus center
          if (this.mode === 'focus' && this.focusNodeIdx >= 0) {
            const hop = this.nodeFocusHop[i];
            if (hop <= 2) {
              const fx = this.xs[this.focusNodeIdx] - this.xs[i];
              const fy = this.ys[this.focusNodeIdx] - this.ys[i];
              this.forceAcc[0] += fx * (0.09 / (hop + 1));
              this.forceAcc[1] += fy * (0.09 / (hop + 1));
            }
          }

          this.dx[i] = this.forceAcc[0];
          this.dy[i] = this.forceAcc[1];
        }
      }

      // 2. LinLog / ForceAtlas2 edge attraction (intra-repo only for physics; cross-repo spans gap cleanly)
      for (let e = 0; e < this.edgeSrc.length; e++) {
        if (this.edgeCrossRepo[e]) continue;
        const s = this.edgeSrc[e];
        const t = this.edgeDst[e];
        const vx = this.xs[t] - this.xs[s];
        const vy = this.ys[t] - this.ys[s];
        const dist = Math.hypot(vx, vy);
        if (dist < 1e-4) continue;

        // LinLog attraction prevents hubs from collapsing into tiny points while keeping branches dense
        const w = this.edgeWeight[e];
        const modScale = this.edgeSameModule[e] ? modeCommunityBoost : 0.42;
        const att = (Math.log1p(dist) * 0.19 * w * modScale) / dist;
        const fx = vx * att;
        const fy = vy * att;
        this.dx[s] += fx;
        this.dy[s] += fy;
        this.dx[t] -= fx;
        this.dy[t] -= fy;
      }

      // 3. Adaptive integration with swing damping & smooth cluster envelope guard
      const temp = Math.max(0.08, 0.88 * Math.pow(0.965, this.iteration));
      let totalMove = 0;

      for (let i = 0; i < this.nodeCount; i++) {
        const fx = this.dx[i];
        const fy = this.dy[i];
        const swing = Math.hypot(fx - this.prevDx[i], fy - this.prevDy[i]);
        const traction = Math.hypot(fx + this.prevDx[i], fy + this.prevDy[i]) * 0.5;
        const factor = Math.min(1.6, (0.28 * temp * (traction + 1)) / (swing + 1));

        let stepX = fx * factor;
        let stepY = fy * factor;
        const stepLen = Math.hypot(stepX, stepY);
        const maxStep = 26 * temp + 1.5;
        if (stepLen > maxStep) {
          stepX = (stepX / stepLen) * maxStep;
          stepY = (stepY / stepLen) * maxStep;
        }

        let nx = this.xs[i] + stepX;
        let ny = this.ys[i] + stepY;

        // Gentle outer containment well outside cluster span (avoids hard ring pile-ups)
        const repo = this.repos[this.nodeRepoIdx[i]];
        if (repo) {
          const rx = nx - repo.x;
          const ry = ny - repo.y;
          const distFromCenter = Math.hypot(rx, ry);
          const softLimit = repo.radius * 1.42;
          if (distFromCenter > softLimit) {
            const excess = distFromCenter - softLimit;
            const pullBack = Math.min(0.25, (excess / distFromCenter) * 0.16);
            nx -= rx * pullBack;
            ny -= ry * pullBack;
          }
        }

        totalMove += Math.hypot(nx - this.xs[i], ny - this.ys[i]);
        this.xs[i] = nx;
        this.ys[i] = ny;
      }

      this.iteration += 1;
      const meanMove = totalMove / Math.max(1, this.nodeCount);
      this.energy = meanMove;
      if (this.iteration >= 135 || (this.iteration >= 28 && meanMove < 0.16)) {
        this.settled = true;
        break;
      }
    }

    return this.snapshot();
  }

  snapshot(): SimulationSnapshot {
    const sums = new Map<string, { repoId: string; moduleId: string; sx: number; sy: number; count: number }>();
    for (let i = 0; i < this.nodeCount; i++) {
      const key = this.nodeModuleKeys[i];
      if (!key) continue;
      const sep = key.indexOf('::');
      const repoId = sep >= 0 ? key.slice(0, sep) : '';
      const moduleId = sep >= 0 ? key.slice(sep + 2) : key;
      let acc = sums.get(key);
      if (!acc) {
        acc = { repoId, moduleId, sx: 0, sy: 0, count: 0 };
        sums.set(key, acc);
      }
      acc.sx += this.xs[i];
      acc.sy += this.ys[i];
      acc.count += 1;
    }

    const moduleCentroids: Array<{ repoId: string; moduleId: string; x: number; y: number }> = [];
    for (const acc of sums.values()) {
      moduleCentroids.push({
        repoId: acc.repoId,
        moduleId: acc.moduleId,
        x: acc.sx / acc.count,
        y: acc.sy / acc.count,
      });
    }

    return {
      xs: this.xs,
      ys: this.ys,
      repoCenters: this.repos.map((r) => ({
        repoId: r.repoId,
        x: r.x,
        y: r.y,
        radius: r.radius,
      })),
      moduleCentroids,
      settled: this.settled,
      iteration: this.iteration,
    };
  }
}

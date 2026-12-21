/**
 * Spatial Quadtree for O(N log N) Barnes-Hut gravitational repulsion
 * and O(log N) viewport culling / pointer hit-testing.
 */

export interface QuadPointHit {
  index: number;
  distanceSq: number;
}

const MAX_LEAF_CAPACITY = 8;
const MAX_DEPTH = 14;

export interface QuadNode {
  cx: number;
  cy: number;
  half: number;
  comX: number;
  comY: number;
  mass: number;
  count: number;
  isLeaf: boolean;
  indices: number[];
  nw: number;
  ne: number;
  sw: number;
  se: number;
}

export class SpatialQuadtree {
  private nodes: QuadNode[] = [];

  build(
    xs: Float32Array,
    ys: Float32Array,
    masses: Float32Array,
    activeIndices?: Int32Array | number[],
  ): void {
    this.nodes.length = 0;
    const list = activeIndices
      ? Array.from(activeIndices)
      : Array.from({ length: xs.length }, (_, i) => i);
    if (list.length === 0) return;

    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (let i = 0; i < list.length; i++) {
      const idx = list[i];
      const x = xs[idx];
      const y = ys[idx];
      if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
      if (x < minX) minX = x;
      if (y < minY) minY = y;
      if (x > maxX) maxX = x;
      if (y > maxY) maxY = y;
    }

    const cx = (minX + maxX) * 0.5;
    const cy = (minY + maxY) * 0.5;
    const half = Math.max((maxX - minX) * 0.5, (maxY - minY) * 0.5, 16) + 1;

    this.createNode(cx, cy, half);
    for (let i = 0; i < list.length; i++) {
      const idx = list[i];
      if (Number.isFinite(xs[idx]) && Number.isFinite(ys[idx])) {
        this.insert(0, idx, xs, ys, masses, 0);
      }
    }
    this.finalize(0);
  }

  private createNode(cx: number, cy: number, half: number): number {
    const id = this.nodes.length;
    this.nodes.push({
      cx,
      cy,
      half,
      comX: 0,
      comY: 0,
      mass: 0,
      count: 0,
      isLeaf: true,
      indices: [],
      nw: -1,
      ne: -1,
      sw: -1,
      se: -1,
    });
    return id;
  }

  private quadrantFor(node: QuadNode, x: number, y: number): 'nw' | 'ne' | 'sw' | 'se' {
    if (y <= node.cy) {
      return x <= node.cx ? 'nw' : 'ne';
    }
    return x <= node.cx ? 'sw' : 'se';
  }

  private subdivide(nodeId: number, xs: Float32Array, ys: Float32Array, masses: Float32Array, depth: number): void {
    const parent = this.nodes[nodeId];
    const h2 = parent.half * 0.5;
    const nw = this.createNode(parent.cx - h2, parent.cy - h2, h2);
    const ne = this.createNode(parent.cx + h2, parent.cy - h2, h2);
    const sw = this.createNode(parent.cx - h2, parent.cy + h2, h2);
    const se = this.createNode(parent.cx + h2, parent.cy + h2, h2);

    const p = this.nodes[nodeId];
    p.nw = nw;
    p.ne = ne;
    p.sw = sw;
    p.se = se;
    p.isLeaf = false;

    const existing = p.indices;
    p.indices = [];
    for (let i = 0; i < existing.length; i++) {
      const idx = existing[i];
      this.insert(nodeId, idx, xs, ys, masses, depth);
    }
  }

  private insert(
    nodeId: number,
    idx: number,
    xs: Float32Array,
    ys: Float32Array,
    masses: Float32Array,
    depth: number,
  ): void {
    const x = xs[idx];
    const y = ys[idx];
    const m = masses[idx];
    const node = this.nodes[nodeId];
    node.comX += x * m;
    node.comY += y * m;
    node.mass += m;
    node.count += 1;

    if (node.isLeaf) {
      node.indices.push(idx);
      if (node.indices.length > MAX_LEAF_CAPACITY && depth < MAX_DEPTH) {
        this.subdivide(nodeId, xs, ys, masses, depth + 1);
      }
      return;
    }

    const q = this.quadrantFor(node, x, y);
    const childId = node[q];
    this.insert(childId, idx, xs, ys, masses, depth + 1);
  }

  private finalize(nodeId: number): void {
    const node = this.nodes[nodeId];
    if (node.mass > 0) {
      node.comX /= node.mass;
      node.comY /= node.mass;
    } else {
      node.comX = node.cx;
      node.comY = node.cy;
    }
    if (!node.isLeaf) {
      this.finalize(node.nw);
      this.finalize(node.ne);
      this.finalize(node.sw);
      this.finalize(node.se);
    }
  }

  accumulateRepulsion(
    idx: number,
    x: number,
    y: number,
    nodeMass: number,
    theta: number,
    kr: number,
    softeningSq: number,
    outForce: Float64Array,
  ): void {
    if (this.nodes.length === 0) return;
    const stack: number[] = [0];
    const thetaSq = theta * theta;

    while (stack.length > 0) {
      const id = stack.pop()!;
      const cell = this.nodes[id];
      if (cell.count === 0) continue;

      if (cell.isLeaf) {
        for (let i = 0; i < cell.indices.length; i++) {
          const other = cell.indices[i];
          if (other === idx) continue;
          const dx = x - cell.comX;
          const dy = y - cell.comY;
          const distSq = dx * dx + dy * dy + softeningSq;
          // Exact pairwise approximation using cell leaf members would require xs/ys;
          // instead apply per-cell or direct via small loop when count == 1.
          if (cell.count === 1) {
            const f = (kr * nodeMass * cell.mass) / distSq;
            outForce[0] += dx * f;
            outForce[1] += dy * f;
            break;
          } else {
            const f = (kr * nodeMass * (cell.mass / cell.count)) / distSq;
            outForce[0] += dx * f;
            outForce[1] += dy * f;
          }
        }
        continue;
      }

      const dx = x - cell.comX;
      const dy = y - cell.comY;
      const distSq = dx * dx + dy * dy + softeningSq;
      const size = cell.half * 2;
      if ((size * size) / distSq < thetaSq) {
        const f = (kr * nodeMass * cell.mass) / distSq;
        outForce[0] += dx * f;
        outForce[1] += dy * f;
      } else {
        if (cell.nw !== -1) stack.push(cell.nw);
        if (cell.ne !== -1) stack.push(cell.ne);
        if (cell.sw !== -1) stack.push(cell.sw);
        if (cell.se !== -1) stack.push(cell.se);
      }
    }
  }

  findNearest(
    wx: number,
    wy: number,
    maxRadius: number,
    xs: Float32Array,
    ys: Float32Array,
    predicate?: (idx: number) => boolean,
  ): QuadPointHit | null {
    if (this.nodes.length === 0) return null;
    let bestIdx = -1;
    let bestDistSq = maxRadius * maxRadius;
    const stack: number[] = [0];

    while (stack.length > 0) {
      const id = stack.pop()!;
      const cell = this.nodes[id];
      if (cell.count === 0) continue;

      const maxD = Math.sqrt(bestDistSq);
      if (
        wx + maxD < cell.cx - cell.half ||
        wx - maxD > cell.cx + cell.half ||
        wy + maxD < cell.cy - cell.half ||
        wy - maxD > cell.cy + cell.half
      ) {
        continue;
      }

      if (cell.isLeaf) {
        for (let i = 0; i < cell.indices.length; i++) {
          const idx = cell.indices[i];
          if (predicate && !predicate(idx)) continue;
          const dx = xs[idx] - wx;
          const dy = ys[idx] - wy;
          const dSq = dx * dx + dy * dy;
          if (dSq < bestDistSq) {
            bestDistSq = dSq;
            bestIdx = idx;
          }
        }
      } else {
        stack.push(cell.nw, cell.ne, cell.sw, cell.se);
      }
    }

    return bestIdx >= 0 ? { index: bestIdx, distanceSq: bestDistSq } : null;
  }

  queryRect(
    minX: number,
    minY: number,
    maxX: number,
    maxY: number,
    xs: Float32Array,
    ys: Float32Array,
    out: number[] = [],
  ): number[] {
    if (this.nodes.length === 0) return out;
    const stack: number[] = [0];
    while (stack.length > 0) {
      const id = stack.pop()!;
      const cell = this.nodes[id];
      if (cell.count === 0) continue;
      if (
        maxX < cell.cx - cell.half ||
        minX > cell.cx + cell.half ||
        maxY < cell.cy - cell.half ||
        minY > cell.cy + cell.half
      ) {
        continue;
      }
      if (cell.isLeaf) {
        for (let i = 0; i < cell.indices.length; i++) {
          const idx = cell.indices[i];
          const x = xs[idx];
          const y = ys[idx];
          if (x >= minX && x <= maxX && y >= minY && y <= maxY) {
            out.push(idx);
          }
        }
      } else {
        stack.push(cell.nw, cell.ne, cell.sw, cell.se);
      }
    }
    return out;
  }
}

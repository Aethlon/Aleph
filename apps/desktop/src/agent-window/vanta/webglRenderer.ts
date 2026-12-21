import type {
  UniverseEdge,
  UniverseNode,
  UniverseRepo,
} from '../../lib/api/vantaUniverse';
import {
  mixColor,
  resolveVantaPalette,
  rgbaCss,
  shadeModuleColor,
  type RgbaTuple,
  type VantaPalette,
} from './colorTokens';
import {
  buildModuleZones,
  formatModuleLabel,
  shortSymbolLabel,
  type ModuleZone,
  type Point2D,
} from './grouping';
import type { VantaColorMode, VantaEdgeFilters } from './vantaStore';

export interface RenderCamera {
  x: number;
  y: number;
  zoom: number;
}

export interface LabelTargetRect {
  x: number;
  y: number;
  w: number;
  h: number;
  repoId: string;
}

export interface OverlayClusterInfo {
  repo: UniverseRepo;
  x: number;
  y: number;
  radius: number;
}

export interface OverlayModuleInfo {
  repoId: string;
  moduleId: string;
  label: string;
  x: number;
  y: number;
}

export interface RenderFrameState {
  nodes: UniverseNode[];
  edges: UniverseEdge[];
  xs: Float32Array;
  ys: Float32Array;
  nodeIndexByUid: Map<string, number>;
  repoMap: Map<string, UniverseRepo>;
  clusters: OverlayClusterInfo[];
  moduleCentroids: OverlayModuleInfo[];
  camera: RenderCamera;
  colorMode: VantaColorMode;
  visibleRepoIds: Record<string, boolean>;
  scopeRepoId: string | null;
  showEdges: boolean;
  curvedEdges: boolean;
  showModuleHulls: boolean;
  nodeDensity: number;
  edgeOpacity: number;
  edgeFilters: VantaEdgeFilters;
  hoveredIdx: number;
  selectedIdx: number;
  selectedRepoId: string | null;
  selectedModuleUid: string | null;
  neighborIndices: Set<number>;
  pathUids: Set<string>;
  impactUids: Set<string>;
  multiSelectedRepoIds: Set<string>;
  marqueeRect: { x0: number; y0: number; x1: number; y1: number } | null;
}

const NODE_VERT_SRC = `#version 300 es
precision highp float;
in vec2 a_pos;
in vec4 a_color;
in float a_size;
in float a_flags; // bits: 1 = selected/path, 2 = agent active
uniform vec2 u_cam;
uniform float u_zoom;
uniform vec2 u_res;
uniform float u_dpr;
out vec4 v_color;
out float v_flags;
void main() {
  vec2 screen = (a_pos - u_cam) * u_zoom + (u_res * 0.5);
  vec2 clip = (screen / u_res) * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
  gl_PointSize = clamp(a_size * u_dpr, 3.8 * u_dpr, 38.0 * u_dpr);
  v_color = a_color;
  v_flags = a_flags;
}
`;

const NODE_FRAG_SRC = `#version 300 es
precision mediump float;
in vec4 v_color;
in float v_flags;
out vec4 outColor;
void main() {
  vec2 p = gl_PointCoord * 2.0 - 1.0;
  float r = length(p);
  if (r > 1.0) discard;
  float body = smoothstep(0.84, 0.42, r);
  float core = smoothstep(0.45, 0.0, r) * 0.42;
  float halo = smoothstep(1.0, 0.35, r) * 0.24;
  vec3 col = clamp(v_color.rgb + vec3(core), 0.0, 1.0);
  float ring = 0.0;
  if (v_flags >= 1.5 && r > 0.68 && r < 0.96) {
    ring = 0.92;
  } else if (v_flags >= 0.5 && v_flags < 1.5 && r > 0.72 && r < 0.98) {
    ring = 0.98;
  }
  float alpha = v_color.a * max(max(body, halo), ring);
  outColor = vec4(col, alpha);
}
`;

const EDGE_VERT_SRC = `#version 300 es
precision highp float;
in vec2 a_pos;
in vec4 a_color;
uniform vec2 u_cam;
uniform float u_zoom;
uniform vec2 u_res;
out vec4 v_color;
void main() {
  vec2 screen = (a_pos - u_cam) * u_zoom + (u_res * 0.5);
  vec2 clip = (screen / u_res) * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
  v_color = a_color;
}
`;

const EDGE_FRAG_SRC = `#version 300 es
precision mediump float;
in vec4 v_color;
out vec4 outColor;
void main() {
  outColor = v_color;
}
`;

function compileShader(gl: WebGL2RenderingContext, type: number, src: string): WebGLShader | null {
  const sh = gl.createShader(type);
  if (!sh) return null;
  gl.shaderSource(sh, src);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
    gl.deleteShader(sh);
    return null;
  }
  return sh;
}

function linkProgram(gl: WebGL2RenderingContext, vsSrc: string, fsSrc: string): WebGLProgram | null {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vsSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSrc);
  if (!vs || !fs) return null;
  const prog = gl.createProgram();
  if (!prog) return null;
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    gl.deleteProgram(prog);
    return null;
  }
  return prog;
}

function symbolKindColor(kind: string, palette: VantaPalette): RgbaTuple {
  const k = kind.toLowerCase();
  if (k.includes('func') || k.includes('method')) return palette.repos[3] ?? palette.repos[0];
  if (k.includes('struct') || k.includes('class') || k.includes('interface')) return palette.repos[2] ?? palette.repos[0];
  if (k.includes('trait') || k.includes('enum')) return palette.repos[1] ?? palette.repos[0];
  if (k.includes('mod') || k.includes('namespace')) return palette.repos[0];
  return palette.repos[4] ?? palette.repos[0];
}

function edgeKindMatchesFilter(kind: string, filters: VantaEdgeFilters, crossRepo: boolean): boolean {
  if (crossRepo) return filters.crossRepo;
  if (kind === 'calls') return filters.calls;
  if (kind === 'imports') return filters.imports;
  if (kind === 'references') return filters.references;
  return filters.uses;
}

export class VantaDualRenderer {
  private glCanvas: HTMLCanvasElement;
  private hudCanvas: HTMLCanvasElement;
  private gl: WebGL2RenderingContext | null = null;
  private fallback2d: CanvasRenderingContext2D | null = null;
  private hudCtx: CanvasRenderingContext2D | null = null;
  private palette: VantaPalette = resolveVantaPalette();

  private nodeProg: WebGLProgram | null = null;
  private edgeProg: WebGLProgram | null = null;
  private nodeVao: WebGLVertexArrayObject | null = null;
  private edgeVao: WebGLVertexArrayObject | null = null;
  private nodeBuf: WebGLBuffer | null = null;
  private edgeBuf: WebGLBuffer | null = null;

  private nodeVertData = new Float32Array(0);
  private edgeVertData = new Float32Array(0);
  public lastClusterPills: LabelTargetRect[] = [];
  public lastModulePills: Array<{ x: number; y: number; w: number; h: number; repoId: string; moduleId: string; uid: string; label: string }> = [];

  constructor(glCanvas: HTMLCanvasElement, hudCanvas: HTMLCanvasElement) {
    this.glCanvas = glCanvas;
    this.hudCanvas = hudCanvas;
    this.hudCtx = hudCanvas.getContext('2d');

    try {
      const gl = glCanvas.getContext('webgl2', {
        antialias: true,
        alpha: false,
        preserveDrawingBuffer: false,
        powerPreference: 'high-performance',
      });
      if (gl && this.initWebGl2(gl)) {
        this.gl = gl;
      } else {
        this.fallback2d = glCanvas.getContext('2d');
      }
    } catch {
      this.fallback2d = glCanvas.getContext('2d');
    }
  }

  refreshPalette(): void {
    this.palette = resolveVantaPalette();
  }

  private initWebGl2(gl: WebGL2RenderingContext): boolean {
    const nodeProg = linkProgram(gl, NODE_VERT_SRC, NODE_FRAG_SRC);
    const edgeProg = linkProgram(gl, EDGE_VERT_SRC, EDGE_FRAG_SRC);
    if (!nodeProg || !edgeProg) return false;

    this.nodeProg = nodeProg;
    this.edgeProg = edgeProg;
    this.nodeVao = gl.createVertexArray();
    this.edgeVao = gl.createVertexArray();
    this.nodeBuf = gl.createBuffer();
    this.edgeBuf = gl.createBuffer();

    const nPosLoc = gl.getAttribLocation(nodeProg, 'a_pos');
    const nColLoc = gl.getAttribLocation(nodeProg, 'a_color');
    const nSizeLoc = gl.getAttribLocation(nodeProg, 'a_size');
    const nFlagsLoc = gl.getAttribLocation(nodeProg, 'a_flags');

    gl.bindVertexArray(this.nodeVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.nodeBuf);
    const nStride = 8 * 4;
    gl.enableVertexAttribArray(nPosLoc);
    gl.vertexAttribPointer(nPosLoc, 2, gl.FLOAT, false, nStride, 0);
    gl.enableVertexAttribArray(nColLoc);
    gl.vertexAttribPointer(nColLoc, 4, gl.FLOAT, false, nStride, 2 * 4);
    gl.enableVertexAttribArray(nSizeLoc);
    gl.vertexAttribPointer(nSizeLoc, 1, gl.FLOAT, false, nStride, 6 * 4);
    gl.enableVertexAttribArray(nFlagsLoc);
    gl.vertexAttribPointer(nFlagsLoc, 1, gl.FLOAT, false, nStride, 7 * 4);

    const ePosLoc = gl.getAttribLocation(edgeProg, 'a_pos');
    const eColLoc = gl.getAttribLocation(edgeProg, 'a_color');
    gl.bindVertexArray(this.edgeVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.edgeBuf);
    const eStride = 6 * 4;
    gl.enableVertexAttribArray(ePosLoc);
    gl.vertexAttribPointer(ePosLoc, 2, gl.FLOAT, false, eStride, 0);
    gl.enableVertexAttribArray(eColLoc);
    gl.vertexAttribPointer(eColLoc, 4, gl.FLOAT, false, eStride, 2 * 4);

    gl.bindVertexArray(null);
    return true;
  }

  private nodeColor(node: UniverseNode, repo: UniverseRepo | undefined, mode: VantaColorMode): RgbaTuple {
    const repoIdx = (repo?.colorIndex ?? 0) % this.palette.repos.length;
    const base = this.palette.repos[repoIdx];
    if (mode === 'symbol') {
      return symbolKindColor(node.kind, this.palette);
    }
    if (mode === 'module') {
      const modIdx = repo?.modules.findIndex((m) => m.id === node.moduleId) ?? 0;
      const offset = ((modIdx % 7) / 7);
      return shadeModuleColor(base, offset, node.centrality);
    }
    const modOffset = ((repo?.modules.findIndex((m) => m.id === node.moduleId) ?? 0) % 5) / 8;
    return shadeModuleColor(base, modOffset, node.centrality);
  }

  render(state: RenderFrameState, widthCss: number, heightCss: number, dpr: number): void {
    const w = Math.max(1, Math.floor(widthCss));
    const h = Math.max(1, Math.floor(heightCss));
    const pxW = Math.max(1, Math.floor(w * dpr));
    const pxH = Math.max(1, Math.floor(h * dpr));

    if (this.glCanvas.width !== pxW || this.glCanvas.height !== pxH) {
      this.glCanvas.width = pxW;
      this.glCanvas.height = pxH;
    }
    if (this.hudCanvas.width !== pxW || this.hudCanvas.height !== pxH) {
      this.hudCanvas.width = pxW;
      this.hudCanvas.height = pxH;
    }

    const halfWWorld = (w * 0.5) / state.camera.zoom;
    const halfHWorld = (h * 0.5) / state.camera.zoom;
    const cullPad = 140 / Math.max(0.1, state.camera.zoom);
    const minX = state.camera.x - halfWWorld - cullPad;
    const maxX = state.camera.x + halfWWorld + cullPad;
    const minY = state.camera.y - halfHWorld - cullPad;
    const maxY = state.camera.y + halfHWorld + cullPad;

    const hasFocus =
      state.hoveredIdx >= 0 ||
      state.selectedIdx >= 0 ||
      state.selectedRepoId !== null ||
      state.selectedModuleUid !== null ||
      state.pathUids.size > 0 ||
      state.impactUids.size > 0;

    // 1. Collect visible nodes respecting density, visibility toggles, scope, and viewport
    const visibleMask = new Uint8Array(state.nodes.length);
    const renderIndices: number[] = [];
    const densityMod = Math.max(1, Math.round(1 / Math.max(0.15, state.nodeDensity)));

    for (let i = 0; i < state.nodes.length; i++) {
      const node = state.nodes[i];
      if (state.scopeRepoId && node.repoId !== state.scopeRepoId) continue;
      if (state.visibleRepoIds[node.repoId] === false) continue;

      const isImportant =
        i === state.hoveredIdx ||
        i === state.selectedIdx ||
        state.neighborIndices.has(i) ||
        state.pathUids.has(node.uid) ||
        state.impactUids.has(node.uid) ||
        node.agentActive;

      if (!isImportant && state.nodeDensity < 0.99 && i % densityMod !== 0 && node.centrality < 0.65) {
        continue;
      }

      const x = state.xs[i];
      const y = state.ys[i];
      if (!Number.isFinite(x) || !Number.isFinite(y)) continue;
      visibleMask[i] = 1;
      if (x >= minX && x <= maxX && y >= minY && y <= maxY) {
        renderIndices.push(i);
      }
    }

    // 2. Build Edge vertex segments
    let edgeFloats = 0;
    if (state.showEdges && state.edges.length > 0) {
      const useCurves = state.curvedEdges && (state.camera.zoom > 0.35 || state.edges.length < 18000);
      const segsPerEdge = useCurves ? 4 : 1;
      const neededEdges = state.edges.length * segsPerEdge * 2 * 6;
      if (this.edgeVertData.length < neededEdges) {
        this.edgeVertData = new Float32Array(Math.ceil(neededEdges * 1.25));
      }

      const baseEdgeAlpha =
        (state.camera.zoom < 0.35 ? 0.22 : state.camera.zoom < 1.0 ? 0.32 : 0.46) * state.edgeOpacity;

      for (let e = 0; e < state.edges.length; e++) {
        const edge = state.edges[e];
        if (!edgeKindMatchesFilter(edge.kind, state.edgeFilters, edge.crossRepo)) continue;

        const si = state.nodeIndexByUid.get(edge.source);
        const ti = state.nodeIndexByUid.get(edge.target);
        if (si === undefined || ti === undefined) continue;
        if (!visibleMask[si] || !visibleMask[ti]) continue;

        const sx = state.xs[si];
        const sy = state.ys[si];
        const tx = state.xs[ti];
        const ty = state.ys[ti];

        // Quick bounding box viewport rejection for edge
        const eMinX = sx < tx ? sx : tx;
        const eMaxX = sx > tx ? sx : tx;
        const eMinY = sy < ty ? sy : ty;
        const eMaxY = sy > ty ? sy : ty;
        if (eMaxX < minX || eMinX > maxX || eMaxY < minY || eMinY > maxY) continue;

        const srcNode = state.nodes[si];
        const dstNode = state.nodes[ti];
        const isPathEdge = state.pathUids.has(edge.source) && state.pathUids.has(edge.target);
        const touchesActive =
          si === state.selectedIdx ||
          ti === state.selectedIdx ||
          si === state.hoveredIdx ||
          ti === state.hoveredIdx ||
          isPathEdge ||
          (edge.crossRepo && (state.selectedRepoId === edge.repoId || state.selectedRepoId === edge.targetRepoId));

        let alpha = edge.crossRepo ? Math.max(baseEdgeAlpha * 1.85, 0.38) : baseEdgeAlpha;
        let col = this.nodeColor(srcNode, state.repoMap.get(srcNode.repoId), state.colorMode);
        if (edge.crossRepo) {
          const dstCol = this.nodeColor(dstNode, state.repoMap.get(dstNode.repoId), state.colorMode);
          col = mixColor(col, dstCol, 0.5);
        }

        if (isPathEdge) {
          col = this.palette.text;
          alpha = 0.94;
        } else if (touchesActive) {
          alpha = Math.min(0.92, baseEdgeAlpha * 2.5 + 0.28);
          col = mixColor(col, this.palette.text, 0.32);
        } else if (hasFocus) {
          const sameRepoFocus =
            state.selectedRepoId !== null &&
            (srcNode.repoId === state.selectedRepoId || dstNode.repoId === state.selectedRepoId);
          alpha = sameRepoFocus ? baseEdgeAlpha * 0.95 : 0.05;
        }

        const segs = edge.crossRepo || touchesActive || useCurves ? segsPerEdge : 1;
        if (segs <= 1) {
          edgeFloats = this.pushEdgeSegment(edgeFloats, sx, sy, tx, ty, col, alpha);
        } else {
          const mx = (sx + tx) * 0.5;
          const my = (sy + ty) * 0.5;
          const dx = tx - sx;
          const dy = ty - sy;
          const curvature = edge.crossRepo ? 0.16 : 0.11;
          const cx = mx - dy * curvature;
          const cy = my + dx * curvature;
          let prevX = sx;
          let prevY = sy;
          for (let s = 1; s <= segs; s++) {
            const t = s / segs;
            const inv = 1 - t;
            const qx = inv * inv * sx + 2 * inv * t * cx + t * t * tx;
            const qy = inv * inv * sy + 2 * inv * t * cy + t * t * ty;
            edgeFloats = this.pushEdgeSegment(edgeFloats, prevX, prevY, qx, qy, col, alpha);
            prevX = qx;
            prevY = qy;
          }
        }
      }
    }

    // 3. Build Node vertex stream
    const neededNodes = renderIndices.length * 8;
    if (this.nodeVertData.length < neededNodes) {
      this.nodeVertData = new Float32Array(Math.ceil(neededNodes * 1.25));
    }

    let nOff = 0;
    const zoomSizeBoost = Math.max(0.88, Math.min(1.9, Math.pow(state.camera.zoom / 0.42, 0.24)));
    for (let k = 0; k < renderIndices.length; k++) {
      const i = renderIndices[k];
      const node = state.nodes[i];
      const repo = state.repoMap.get(node.repoId);
      let col = this.nodeColor(node, repo, state.colorMode);
      const isSelected = i === state.selectedIdx || i === state.hoveredIdx || state.pathUids.has(node.uid);
      const isNeighbor = state.neighborIndices.has(i) || state.impactUids.has(node.uid);
      const inSelectedRepo = state.selectedRepoId === node.repoId;
      const inSelectedMod = state.selectedModuleUid === `${node.repoId}::mod::${node.moduleId}`;

      let alpha = 0.84 + node.centrality * 0.16;
      if (hasFocus && !isSelected && !isNeighbor && !inSelectedMod) {
        if (inSelectedRepo && !state.selectedModuleUid && state.selectedIdx < 0 && state.hoveredIdx < 0) {
          alpha = 0.88;
        } else {
          alpha = 0.18;
        }
      }
      if (isSelected) {
        col = mixColor(col, this.palette.text, 0.5);
        alpha = 1.0;
      } else if (isNeighbor) {
        col = mixColor(col, this.palette.text, 0.24);
        alpha = 0.98;
      } else if (state.impactUids.has(node.uid)) {
        col = mixColor(col, this.palette.danger, 0.58);
      }

      const baseSize = (3.0 + Math.pow(node.centrality, 0.72) * 9.5) * zoomSizeBoost;
      const size = isSelected ? Math.max(baseSize * 1.7, 11.5) : isNeighbor ? Math.max(baseSize * 1.25, 7.2) : baseSize;
      const flag = isSelected ? 1.0 : node.agentActive ? 2.0 : node.centrality >= 0.75 ? 1.6 : 0.0;

      this.nodeVertData[nOff++] = state.xs[i];
      this.nodeVertData[nOff++] = state.ys[i];
      this.nodeVertData[nOff++] = col[0];
      this.nodeVertData[nOff++] = col[1];
      this.nodeVertData[nOff++] = col[2];
      this.nodeVertData[nOff++] = alpha;
      this.nodeVertData[nOff++] = size;
      this.nodeVertData[nOff++] = flag;
    }

    if (this.gl) {
      this.drawWebGl(this.gl, pxW, pxH, w, h, dpr, state.camera, edgeFloats, nOff);
    } else if (this.fallback2d) {
      this.drawCanvas2dFallback(this.fallback2d, pxW, pxH, w, h, dpr, state.camera, edgeFloats, nOff);
    }

    this.drawHudOverlay(state, w, h, dpr);
  }

  private pushEdgeSegment(
    offset: number,
    x0: number,
    y0: number,
    x1: number,
    y1: number,
    col: RgbaTuple,
    alpha: number,
  ): number {
    this.edgeVertData[offset++] = x0;
    this.edgeVertData[offset++] = y0;
    this.edgeVertData[offset++] = col[0];
    this.edgeVertData[offset++] = col[1];
    this.edgeVertData[offset++] = col[2];
    this.edgeVertData[offset++] = alpha;
    this.edgeVertData[offset++] = x1;
    this.edgeVertData[offset++] = y1;
    this.edgeVertData[offset++] = col[0];
    this.edgeVertData[offset++] = col[1];
    this.edgeVertData[offset++] = col[2];
    this.edgeVertData[offset++] = alpha * 0.85;
    return offset;
  }

  private drawWebGl(
    gl: WebGL2RenderingContext,
    pxW: number,
    pxH: number,
    w: number,
    h: number,
    dpr: number,
    camera: RenderCamera,
    edgeFloatCount: number,
    nodeFloatCount: number,
  ): void {
    const bg = this.palette.canvasBg;
    gl.viewport(0, 0, pxW, pxH);
    gl.clearColor(bg[0], bg[1], bg[2], 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    if (edgeFloatCount > 0 && this.edgeProg && this.edgeVao && this.edgeBuf) {
      gl.useProgram(this.edgeProg);
      gl.uniform2f(gl.getUniformLocation(this.edgeProg, 'u_cam'), camera.x, camera.y);
      gl.uniform1f(gl.getUniformLocation(this.edgeProg, 'u_zoom'), camera.zoom);
      gl.uniform2f(gl.getUniformLocation(this.edgeProg, 'u_res'), w, h);
      gl.bindVertexArray(this.edgeVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.edgeBuf);
      gl.bufferData(gl.ARRAY_BUFFER, this.edgeVertData.subarray(0, edgeFloatCount), gl.DYNAMIC_DRAW);
      gl.drawArrays(gl.LINES, 0, edgeFloatCount / 6);
    }

    if (nodeFloatCount > 0 && this.nodeProg && this.nodeVao && this.nodeBuf) {
      gl.useProgram(this.nodeProg);
      gl.uniform2f(gl.getUniformLocation(this.nodeProg, 'u_cam'), camera.x, camera.y);
      gl.uniform1f(gl.getUniformLocation(this.nodeProg, 'u_zoom'), camera.zoom);
      gl.uniform2f(gl.getUniformLocation(this.nodeProg, 'u_res'), w, h);
      gl.uniform1f(gl.getUniformLocation(this.nodeProg, 'u_dpr'), dpr);
      gl.bindVertexArray(this.nodeVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.nodeBuf);
      gl.bufferData(gl.ARRAY_BUFFER, this.nodeVertData.subarray(0, nodeFloatCount), gl.DYNAMIC_DRAW);
      gl.drawArrays(gl.POINTS, 0, nodeFloatCount / 8);
    }

    gl.bindVertexArray(null);
  }

  private drawCanvas2dFallback(
    ctx: CanvasRenderingContext2D,
    pxW: number,
    pxH: number,
    w: number,
    h: number,
    dpr: number,
    camera: RenderCamera,
    edgeFloatCount: number,
    nodeFloatCount: number,
  ): void {
    ctx.save();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = rgbaCss(this.palette.canvasBg, 1);
    ctx.fillRect(0, 0, w, h);

    ctx.lineWidth = 1;
    for (let i = 0; i < edgeFloatCount; i += 12) {
      const sx = (this.edgeVertData[i] - camera.x) * camera.zoom + w * 0.5;
      const sy = (this.edgeVertData[i + 1] - camera.y) * camera.zoom + h * 0.5;
      const tx = (this.edgeVertData[i + 6] - camera.x) * camera.zoom + w * 0.5;
      const ty = (this.edgeVertData[i + 7] - camera.y) * camera.zoom + h * 0.5;
      const a = this.edgeVertData[i + 5];
      ctx.strokeStyle = rgbaCss([this.edgeVertData[i + 2], this.edgeVertData[i + 3], this.edgeVertData[i + 4], a]);
      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.lineTo(tx, ty);
      ctx.stroke();
    }

    for (let i = 0; i < nodeFloatCount; i += 8) {
      const x = (this.nodeVertData[i] - camera.x) * camera.zoom + w * 0.5;
      const y = (this.nodeVertData[i + 1] - camera.y) * camera.zoom + h * 0.5;
      const r = Math.max(1, this.nodeVertData[i + 6] * 0.5);
      ctx.fillStyle = rgbaCss([
        this.nodeVertData[i + 2],
        this.nodeVertData[i + 3],
        this.nodeVertData[i + 4],
        this.nodeVertData[i + 5],
      ]);
      ctx.beginPath();
      ctx.arc(x, y, r, 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.restore();
    void pxW;
    void pxH;
  }

  private drawHudOverlay(state: RenderFrameState, w: number, h: number, dpr: number): void {
    const ctx = this.hudCtx;
    if (!ctx) return;

    ctx.save();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const occupied: Array<{ x0: number; y0: number; x1: number; y1: number }> = [];
    this.lastClusterPills = [];
    this.lastModulePills = [];

    const canPlaceLabel = (x0: number, y0: number, x1: number, y1: number): boolean => {
      if (x1 < 0 || y1 < 0 || x0 > w || y0 > h) return false;
      for (let i = 0; i < occupied.length; i++) {
        const b = occupied[i];
        if (!(x1 < b.x0 || x0 > b.x1 || y1 < b.y0 || y0 > b.y1)) return false;
      }
      occupied.push({ x0, y0, x1, y1 });
      return true;
    };

    const toScreenX = (wx: number) => (wx - state.camera.x) * state.camera.zoom + w * 0.5;
    const toScreenY = (wy: number) => (wy - state.camera.y) * state.camera.zoom + h * 0.5;

    // 0. Subtle architectural dot-grid so spatial scale and panning feel crisp
    const gridSpacingWorld =
      state.camera.zoom < 0.25 ? 360 : state.camera.zoom < 0.75 ? 160 : 80;
    const gridPx = gridSpacingWorld * state.camera.zoom;
    if (gridPx >= 18) {
      const startX =
        Math.floor((state.camera.x - (w * 0.5) / state.camera.zoom) / gridSpacingWorld) *
        gridSpacingWorld;
      const startY =
        Math.floor((state.camera.y - (h * 0.5) / state.camera.zoom) / gridSpacingWorld) *
        gridSpacingWorld;
      const endX = state.camera.x + (w * 0.5) / state.camera.zoom;
      const endY = state.camera.y + (h * 0.5) / state.camera.zoom;
      ctx.fillStyle = rgbaCss(this.palette.text, 0.08);
      for (let gx = startX; gx <= endX; gx += gridSpacingWorld) {
        const sx = toScreenX(gx);
        for (let gy = startY; gy <= endY; gy += gridSpacingWorld) {
          const sy = toScreenY(gy);
          ctx.fillRect(sx - 0.75, sy - 0.75, 1.5, 1.5);
        }
      }
    }

    const visibleClusters = state.clusters.filter((c) => {
      if (state.scopeRepoId && c.repo.id !== state.scopeRepoId) return false;
      return state.visibleRepoIds[c.repo.id] !== false;
    });
    const focusedOnFewRepos = visibleClusters.length <= 4;

    // 0b. Repository ambient cluster halos
    for (const cluster of visibleClusters) {
      const cx = toScreenX(cluster.x);
      const cy = toScreenY(cluster.y);
      const sr = cluster.radius * state.camera.zoom * 1.08;
      if (cx + sr < -40 || cx - sr > w + 40 || cy + sr < -40 || cy - sr > h + 40) continue;

      const repoCol = this.palette.repos[cluster.repo.colorIndex % this.palette.repos.length];
      const isSel =
        state.selectedRepoId === cluster.repo.id || state.multiSelectedRepoIds.has(cluster.repo.id);

      const grad = ctx.createRadialGradient(cx, cy, sr * 0.1, cx, cy, Math.max(24, sr));
      grad.addColorStop(0, rgbaCss(repoCol, isSel ? 0.1 : 0.05));
      grad.addColorStop(1, rgbaCss(repoCol, 0));
      ctx.fillStyle = grad;
      ctx.beginPath();
      ctx.arc(cx, cy, Math.max(24, sr), 0, Math.PI * 2);
      ctx.fill();

      if (state.camera.zoom < 0.72) {
        ctx.strokeStyle = rgbaCss(repoCol, isSel ? 0.45 : 0.16);
        ctx.lineWidth = isSel ? 1.5 : 1;
        ctx.setLineDash([4, 5]);
        ctx.beginPath();
        ctx.arc(cx, cy, Math.max(18, sr * 0.92), 0, Math.PI * 2);
        ctx.stroke();
        ctx.setLineDash([]);
      }
    }

    // 0c. Logical Module Convex Hull Zones + Header Pills
    let moduleZones: ModuleZone[] = [];
    if (state.showModuleHulls && (focusedOnFewRepos || state.camera.zoom >= 0.34)) {
      moduleZones = buildModuleZones(
        state.nodes,
        state.xs,
        state.ys,
        state.repoMap,
        this.palette,
        state.visibleRepoIds,
        state.scopeRepoId,
      );

      for (const zone of moduleZones.slice(0, 48)) {
        const screenHull: Point2D[] = zone.hull.map((p) => ({
          x: toScreenX(p.x),
          y: toScreenY(p.y),
        }));
        let minX = Infinity;
        let maxX = -Infinity;
        let minY = Infinity;
        let maxY = -Infinity;
        for (const pt of screenHull) {
          if (pt.x < minX) minX = pt.x;
          if (pt.x > maxX) maxX = pt.x;
          if (pt.y < minY) minY = pt.y;
          if (pt.y > maxY) maxY = pt.y;
        }
        if (maxX < 0 || minX > w || maxY < 0 || minY > h) continue;
        if (maxX - minX < 28 && maxY - minY < 28) continue;

        const isSelMod = state.selectedModuleUid === zone.uid;
        ctx.fillStyle = rgbaCss(zone.color, isSelMod ? 0.13 : 0.055);
        ctx.strokeStyle = rgbaCss(zone.color, isSelMod ? 0.72 : 0.25);
        ctx.lineWidth = isSelMod ? 1.6 : 1;
        this.drawSmoothClosedHull(ctx, screenHull);
        ctx.fill();
        ctx.stroke();

        // Anchor clean module header badge at top edge of the logical group hull
        const pillLabel = `${zone.label} · ${zone.count}`;
        ctx.font = '600 10.5px Inter, -apple-system, sans-serif';
        const tw = ctx.measureText(pillLabel).width + 20;
        const px = Math.max(12, Math.min(w - tw - 12, toScreenX(zone.cx) - tw * 0.5));
        const py = Math.max(12, Math.min(h - 26, minY - 10));

        if (canPlaceLabel(px - 3, py - 2, px + tw + 3, py + 22)) {
          ctx.fillStyle = rgbaCss(this.palette.canvasBg, 0.88);
          ctx.strokeStyle = rgbaCss(zone.color, isSelMod ? 0.85 : 0.42);
          ctx.lineWidth = 1;
          this.roundRect(ctx, px, py, tw, 20, 6);
          ctx.fill();
          ctx.stroke();

          ctx.fillStyle = rgbaCss(zone.color, 1);
          ctx.beginPath();
          ctx.arc(px + 9, py + 10, 2.8, 0, Math.PI * 2);
          ctx.fill();

          ctx.fillStyle = rgbaCss(this.palette.text, 0.94);
          ctx.fillText(pillLabel, px + 16, py + 13.5);

          this.lastModulePills.push({
            x: px,
            y: py,
            w: tw,
            h: 20,
            repoId: zone.repoId,
            moduleId: zone.moduleId,
            uid: zone.uid,
            label: zone.label,
          });
        }
      }
    }

    // 1. Repository overview badges (always visible when zoomed out or multi-repo)
    if (state.camera.zoom < 1.15 && (!focusedOnFewRepos || state.camera.zoom < 0.55)) {
      for (const cluster of visibleClusters) {
        const sx = toScreenX(cluster.x);
        const sy = toScreenY(cluster.y - cluster.radius * 0.72);
        const title = cluster.repo.name;
        const subtitle = `${cluster.repo.totalNodes.toLocaleString()} nodes · ${cluster.repo.moduleCount} groups`;
        ctx.font = '600 12px Inter, -apple-system, sans-serif';
        const w1 = ctx.measureText(title).width;
        ctx.font = '500 10.5px Inter, -apple-system, sans-serif';
        const w2 = ctx.measureText(subtitle).width;
        const boxW = Math.max(w1, w2) + 36;
        const boxH = 40;
        const bx = Math.max(16, Math.min(w - boxW - 16, sx - boxW * 0.5));
        const by = Math.max(16, Math.min(h - boxH - 16, sy - boxH * 0.5));

        if (!canPlaceLabel(bx - 5, by - 5, bx + boxW + 5, by + boxH + 5)) continue;

        const repoCol = this.palette.repos[cluster.repo.colorIndex % this.palette.repos.length];
        const isSel =
          state.selectedRepoId === cluster.repo.id || state.multiSelectedRepoIds.has(cluster.repo.id);

        ctx.fillStyle = rgbaCss(this.palette.canvasBg, 0.9);
        ctx.strokeStyle = isSel ? rgbaCss(repoCol, 0.88) : rgbaCss(this.palette.border, 0.92);
        ctx.lineWidth = isSel ? 1.6 : 1;
        this.roundRect(ctx, bx, by, boxW, boxH, 9);
        ctx.fill();
        ctx.stroke();

        ctx.fillStyle = rgbaCss(repoCol, 1);
        ctx.beginPath();
        ctx.arc(bx + 14, by + 14, 4, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = rgbaCss(this.palette.text, 0.98);
        ctx.font = '600 12px Inter, -apple-system, sans-serif';
        ctx.fillText(title, bx + 24, by + 18);

        ctx.fillStyle = rgbaCss(this.palette.textMuted, 0.9);
        ctx.font = '500 10.5px Inter, -apple-system, sans-serif';
        ctx.fillText(subtitle, bx + 13, by + 32);

        this.lastClusterPills.push({ x: bx, y: by, w: boxW, h: boxH, repoId: cluster.repo.id });
      }
    }

    // 2. Fallback clean module labels if hulls are turned off
    if (!state.showModuleHulls && state.camera.zoom >= 0.4) {
      ctx.font = '500 11px Inter, -apple-system, sans-serif';
      for (const m of state.moduleCentroids) {
        if (state.scopeRepoId && m.repoId !== state.scopeRepoId) continue;
        if (state.visibleRepoIds[m.repoId] === false) continue;
        const cleanLabel = formatModuleLabel(m.moduleId, m.label);
        const sx = toScreenX(m.x);
        const sy = toScreenY(m.y);
        const tw = ctx.measureText(cleanLabel).width + 16;
        if (!canPlaceLabel(sx - tw * 0.5, sy - 10, sx + tw * 0.5, sy + 10)) continue;

        ctx.fillStyle = rgbaCss(this.palette.canvasBg, 0.82);
        ctx.strokeStyle = rgbaCss(this.palette.border, 0.7);
        ctx.lineWidth = 1;
        this.roundRect(ctx, sx - tw * 0.5, sy - 9, tw, 18, 5);
        ctx.fill();
        ctx.stroke();

        ctx.fillStyle = rgbaCss(this.palette.text, 0.9);
        ctx.fillText(cleanLabel, sx - tw * 0.5 + 8, sy + 3.5);
      }
    }

    // 3. Semantic Zoom Stage 3 & 4: Key Hubs & Symbol Labels (scannable even at moderate zoom)
    const priorityIndices: number[] = [];
    if (state.hoveredIdx >= 0) priorityIndices.push(state.hoveredIdx);
    if (state.selectedIdx >= 0 && state.selectedIdx !== state.hoveredIdx) {
      priorityIndices.push(state.selectedIdx);
    }

    // Include top neighbor symbols when hovering/selecting so callers & callees are immediately readable
    if (state.hoveredIdx >= 0 || state.selectedIdx >= 0) {
      let nAdded = 0;
      for (const nIdx of state.neighborIndices) {
        if (nAdded >= 8) break;
        if (nIdx !== state.hoveredIdx && nIdx !== state.selectedIdx) {
          priorityIndices.push(nIdx);
          nAdded++;
        }
      }
    }

    const showHubLabels =
      state.camera.zoom >= 0.68 || (focusedOnFewRepos && state.camera.zoom >= 0.28);
    if (showHubLabels) {
      const cap = state.camera.zoom >= 1.8 ? 48 : focusedOnFewRepos ? 28 : 18;
      // Rank visible nodes by centrality so the most important architectural hubs get labeled first
      const ranked: number[] = [];
      for (let i = 0; i < state.nodes.length; i++) {
        const n = state.nodes[i];
        if (state.scopeRepoId && n.repoId !== state.scopeRepoId) continue;
        if (state.visibleRepoIds[n.repoId] === false) continue;
        if (state.camera.zoom < 1.5 && n.centrality < 0.35) continue;
        const sx = toScreenX(state.xs[i]);
        const sy = toScreenY(state.ys[i]);
        if (sx < 0 || sx > w || sy < 0 || sy > h) continue;
        if (i !== state.hoveredIdx && i !== state.selectedIdx) {
          ranked.push(i);
        }
      }
      ranked.sort((a, b) => state.nodes[b].centrality - state.nodes[a].centrality);
      for (let k = 0; k < ranked.length && k < cap; k++) {
        priorityIndices.push(ranked[k]);
      }
    }

    ctx.font = '500 11px Inter, -apple-system, sans-serif';
    for (const idx of priorityIndices) {
      const node = state.nodes[idx];
      if (!node) continue;
      const sx = toScreenX(state.xs[idx]);
      const sy = toScreenY(state.ys[idx]) - 14;
      const shortLabel = shortSymbolLabel(node.label, 28);
      const tw = ctx.measureText(shortLabel).width + 22;
      const isFocus = idx === state.hoveredIdx || idx === state.selectedIdx;
      const isNeighbor = state.neighborIndices.has(idx);
      if (!isFocus && !canPlaceLabel(sx - tw * 0.5, sy - 10, sx + tw * 0.5, sy + 10)) continue;

      const repo = state.repoMap.get(node.repoId);
      const col = this.nodeColor(node, repo, state.colorMode);

      ctx.fillStyle = rgbaCss(this.palette.canvasBg, isFocus ? 0.96 : 0.84);
      ctx.strokeStyle = isFocus
        ? rgbaCss(col, 0.95)
        : isNeighbor
          ? rgbaCss(col, 0.65)
          : rgbaCss(this.palette.border, 0.75);
      ctx.lineWidth = isFocus ? 1.4 : 1;
      this.roundRect(ctx, sx - tw * 0.5, sy - 10, tw, 20, 6);
      ctx.fill();
      ctx.stroke();

      ctx.fillStyle = rgbaCss(col, 1);
      ctx.beginPath();
      ctx.arc(sx - tw * 0.5 + 8, sy, 2.5, 0, Math.PI * 2);
      ctx.fill();

      ctx.fillStyle = rgbaCss(this.palette.text, isFocus ? 1 : 0.9);
      ctx.fillText(shortLabel, sx - tw * 0.5 + 15, sy + 3.5);
    }

    // 3b. Rich Hover Inspection Tooltip near hovered node
    if (state.hoveredIdx >= 0 && state.nodes[state.hoveredIdx]) {
      const hn = state.nodes[state.hoveredIdx];
      const hx = toScreenX(state.xs[state.hoveredIdx]);
      const hy = toScreenY(state.ys[state.hoveredIdx]);
      const repo = state.repoMap.get(hn.repoId);
      const col = this.nodeColor(hn, repo, state.colorMode);
      const title = shortSymbolLabel(hn.label, 36);
      const modText = formatModuleLabel(hn.moduleId, hn.moduleLabel);
      const meta1 = `${hn.kind} · ${repo?.name ?? hn.repoId} / ${modText}`;
      const meta2 = hn.file
        ? `${hn.file.length > 42 ? `…${hn.file.slice(-40)}` : hn.file}${hn.line ? `:${hn.line}` : ''}`
        : `${hn.inDegree} in · ${hn.outDegree} out`;

      ctx.font = '600 12px Inter, -apple-system, sans-serif';
      const wTitle = ctx.measureText(title).width;
      ctx.font = '500 10.5px Inter, -apple-system, sans-serif';
      const wM1 = ctx.measureText(meta1).width;
      const wM2 = ctx.measureText(meta2).width;
      const cardW = Math.min(340, Math.max(wTitle, wM1, wM2) + 28);
      const cardH = 62;
      const cx = Math.max(12, Math.min(w - cardW - 12, hx + 16));
      const cy = Math.max(12, Math.min(h - cardH - 12, hy - cardH * 0.5));

      ctx.fillStyle = rgbaCss(this.palette.canvasBg, 0.95);
      ctx.strokeStyle = rgbaCss(col, 0.8);
      ctx.lineWidth = 1.25;
      this.roundRect(ctx, cx, cy, cardW, cardH, 9);
      ctx.fill();
      ctx.stroke();

      ctx.fillStyle = rgbaCss(col, 1);
      ctx.beginPath();
      ctx.arc(cx + 12, cy + 16, 3.5, 0, Math.PI * 2);
      ctx.fill();

      ctx.fillStyle = rgbaCss(this.palette.text, 0.98);
      ctx.font = '600 12px Inter, -apple-system, sans-serif';
      ctx.fillText(title, cx + 21, cy + 20);

      ctx.fillStyle = rgbaCss(this.palette.textMuted, 0.95);
      ctx.font = '500 10.5px Inter, -apple-system, sans-serif';
      ctx.fillText(meta1, cx + 11, cy + 36);

      ctx.fillStyle = rgbaCss(this.palette.textMuted, 0.78);
      ctx.fillText(meta2, cx + 11, cy + 51);
    }

    // 4. Multi-select marquee rectangle
    if (state.marqueeRect) {
      const { x0, y0, x1, y1 } = state.marqueeRect;
      const rx = Math.min(x0, x1);
      const ry = Math.min(y0, y1);
      const rw = Math.abs(x1 - x0);
      const rh = Math.abs(y1 - y0);
      ctx.fillStyle = rgbaCss(this.palette.repos[0], 0.1);
      ctx.strokeStyle = rgbaCss(this.palette.repos[0], 0.65);
      ctx.lineWidth = 1;
      ctx.fillRect(rx, ry, rw, rh);
      ctx.strokeRect(rx, ry, rw, rh);
    }

    ctx.restore();
  }

  private drawSmoothClosedHull(ctx: CanvasRenderingContext2D, pts: Point2D[]): void {
    if (pts.length < 3) return;
    ctx.beginPath();
    const len = pts.length;
    const mid0x = (pts[len - 1].x + pts[0].x) * 0.5;
    const mid0y = (pts[len - 1].y + pts[0].y) * 0.5;
    ctx.moveTo(mid0x, mid0y);
    for (let i = 0; i < len; i++) {
      const curr = pts[i];
      const next = pts[(i + 1) % len];
      const mx = (curr.x + next.x) * 0.5;
      const my = (curr.y + next.y) * 0.5;
      ctx.quadraticCurveTo(curr.x, curr.y, mx, my);
    }
    ctx.closePath();
  }

  private roundRect(
    ctx: CanvasRenderingContext2D,
    x: number,
    y: number,
    w: number,
    h: number,
    r: number,
  ): void {
    ctx.beginPath();
    if (typeof ctx.roundRect === 'function') {
      ctx.roundRect(x, y, w, h, r);
    } else {
      ctx.rect(x, y, w, h);
    }
  }
}

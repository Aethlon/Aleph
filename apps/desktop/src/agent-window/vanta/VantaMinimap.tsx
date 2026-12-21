import { useEffect, useRef } from 'react';
import type { UniverseNode, UniverseRepo } from '../../lib/api/vantaUniverse';
import { resolveVantaPalette, rgbaCss } from './colorTokens';
import type { OverlayClusterInfo, RenderCamera } from './webglRenderer';

export interface VantaMinimapProps {
  nodes: UniverseNode[];
  xs: Float32Array;
  ys: Float32Array;
  repoMap: Map<string, UniverseRepo>;
  clusters: OverlayClusterInfo[];
  visibleRepoIds: Record<string, boolean>;
  scopeRepoId: string | null;
  camera: RenderCamera;
  viewportWidth: number;
  viewportHeight: number;
  onNavigate: (worldX: number, worldY: number) => void;
}

const MINIMAP_W = 152;
const MINIMAP_H = 102;

export default function VantaMinimap({
  nodes,
  xs,
  ys,
  repoMap,
  clusters,
  visibleRepoIds,
  scopeRepoId,
  camera,
  viewportWidth,
  viewportHeight,
  onNavigate,
}: VantaMinimapProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const draggingRef = useRef(false);
  const transformRef = useRef<{ minX: number; minY: number; scale: number; padX: number; padY: number }>({
    minX: -1000,
    minY: -700,
    scale: 0.06,
    padX: 12,
    padY: 12,
  });

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (canvas.width !== MINIMAP_W * dpr || canvas.height !== MINIMAP_H * dpr) {
      canvas.width = MINIMAP_W * dpr;
      canvas.height = MINIMAP_H * dpr;
    }

    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;

    for (const c of clusters) {
      if (scopeRepoId && c.repo.id !== scopeRepoId) continue;
      if (visibleRepoIds[c.repo.id] === false) continue;
      minX = Math.min(minX, c.x - c.radius * 1.1);
      maxX = Math.max(maxX, c.x + c.radius * 1.1);
      minY = Math.min(minY, c.y - c.radius * 1.1);
      maxY = Math.max(maxY, c.y + c.radius * 1.1);
    }

    if (!Number.isFinite(minX)) {
      minX = -800;
      maxX = 800;
      minY = -600;
      maxY = 600;
    }

    const worldW = Math.max(200, maxX - minX);
    const worldH = Math.max(200, maxY - minY);
    const pad = 10;
    const scale = Math.min((MINIMAP_W - pad * 2) / worldW, (MINIMAP_H - pad * 2) / worldH);
    const padX = (MINIMAP_W - worldW * scale) * 0.5;
    const padY = (MINIMAP_H - worldH * scale) * 0.5;

    transformRef.current = { minX, minY, scale, padX, padY };

    const palette = resolveVantaPalette();
    ctx.save();
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = rgbaCss(palette.canvasBg, 0.94);
    ctx.fillRect(0, 0, MINIMAP_W, MINIMAP_H);

    // Draw sampled constellation points (strided for instantaneous minimap refresh)
    const stride = Math.max(1, Math.floor(nodes.length / 1800));
    for (let i = 0; i < nodes.length; i += stride) {
      const n = nodes[i];
      if (scopeRepoId && n.repoId !== scopeRepoId) continue;
      if (visibleRepoIds[n.repoId] === false) continue;
      const wx = xs[i];
      const wy = ys[i];
      if (!Number.isFinite(wx) || !Number.isFinite(wy)) continue;

      const mx = padX + (wx - minX) * scale;
      const my = padY + (wy - minY) * scale;
      const repo = repoMap.get(n.repoId);
      const col = palette.repos[(repo?.colorIndex ?? 0) % palette.repos.length];
      ctx.fillStyle = rgbaCss(col, 0.42);
      ctx.fillRect(mx, my, 1.4, 1.4);
    }

    // Viewport indicator box
    const halfVW = (viewportWidth * 0.5) / Math.max(0.05, camera.zoom);
    const halfVH = (viewportHeight * 0.5) / Math.max(0.05, camera.zoom);
    const vx0 = padX + (camera.x - halfVW - minX) * scale;
    const vy0 = padY + (camera.y - halfVH - minY) * scale;
    const vw = halfVW * 2 * scale;
    const vh = halfVH * 2 * scale;

    ctx.strokeStyle = rgbaCss(palette.text, 0.55);
    ctx.lineWidth = 1;
    ctx.strokeRect(
      Math.max(1, vx0),
      Math.max(1, vy0),
      Math.min(MINIMAP_W - 2, Math.max(8, vw)),
      Math.min(MINIMAP_H - 2, Math.max(6, vh)),
    );
    ctx.restore();
  }, [nodes, xs, ys, repoMap, clusters, visibleRepoIds, scopeRepoId, camera, viewportWidth, viewportHeight]);

  const navigateFromClientPoint = (clientX: number, clientY: number) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const lx = clientX - rect.left;
    const ly = clientY - rect.top;
    const { minX, minY, scale, padX, padY } = transformRef.current;
    const wx = minX + (lx - padX) / scale;
    const wy = minY + (ly - padY) / scale;
    onNavigate(wx, wy);
  };

  return (
    <div className="vanta-minimap" aria-label="Graph minimap">
      <canvas
        ref={canvasRef}
        width={MINIMAP_W}
        height={MINIMAP_H}
        onPointerDown={(e) => {
          draggingRef.current = true;
          e.currentTarget.setPointerCapture(e.pointerId);
          navigateFromClientPoint(e.clientX, e.clientY);
        }}
        onPointerMove={(e) => {
          if (!draggingRef.current) return;
          navigateFromClientPoint(e.clientX, e.clientY);
        }}
        onPointerUp={(e) => {
          draggingRef.current = false;
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            e.currentTarget.releasePointerCapture(e.pointerId);
          }
        }}
      />
    </div>
  );
}

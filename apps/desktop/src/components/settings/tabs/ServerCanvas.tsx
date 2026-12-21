import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowCounterClockwiseIcon as ResetIcon,
  CubeIcon,
  DesktopIcon,
  MinusIcon,
  PlusIcon,
  StackIcon,
  TerminalWindowIcon,
  XIcon,
} from '@phosphor-icons/react';
import type { RemoteServer } from '../../../lib/api/remoteServers';

interface Camera {
  x: number;
  y: number;
  zoom: number;
}

const HUB_W = 218;
const HUB_H = 104;
const CARD_W = 300;
const CARD_H = 86;
const CARD_GAP = 22;
const ADD_H = 72;
const HUB_X = 40;
const DIRECT_X = 430;
const VIA_X = 880;
const MIN_ZOOM = 0.08;
const MAX_ZOOM = 1.8;
const PANEL_W = 360;

function statusLabel(server: RemoteServer): string {
  switch (server.status) {
    case 'online': return 'Online';
    case 'connecting': return 'Connecting';
    case 'error': return 'Error';
    case 'needs_credential': return 'Sign in';
    case 'host_key_unverified': return 'Verify host';
    default: return 'Not tested';
  }
}

function statusTone(server: RemoteServer): string {
  if (server.status === 'online') return 'online';
  if (server.status === 'error') return 'error';
  if (server.status === 'needs_credential' || server.status === 'host_key_unverified') return 'warn';
  return 'idle';
}

function serverIcon(server: RemoteServer) {
  if (server.via_server_id) return CubeIcon;
  if (server.project_dir) return StackIcon;
  return TerminalWindowIcon;
}

function serverSubtitle(server: RemoteServer): string {
  return `${server.username}@${server.host}${server.port === 22 ? '' : `:${server.port}`}`;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function routePath(startX: number, startY: number, endX: number, endY: number) {
  const bend = startX + (endX - startX) / 2;
  return `M ${startX} ${startY} C ${bend} ${startY}, ${bend} ${endY}, ${endX} ${endY}`;
}

export default function ServerCanvas({
  servers,
  selectedId,
  onSelect,
  onAdd,
  onClose,
  children,
}: {
  servers: RemoteServer[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onAdd: () => void;
  onClose?: () => void;
  children?: ReactNode;
}) {
  const outerRef = useRef<HTMLDivElement | null>(null);
  const [camera, setCamera] = useState<Camera>({ x: 0, y: 0, zoom: 1 });
  const [size, setSize] = useState({ w: 0, h: 0 });
  const cameraRef = useRef(camera);
  cameraRef.current = camera;
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    originX: number;
    originY: number;
  } | null>(null);

  const layout = useMemo(() => {
    const direct = servers.filter((server) => !server.via_server_id);
    const via = servers.filter((server) => server.via_server_id);
    const directOrder = new Map(direct.map((server, index) => [server.id, index]));
    via.sort((a, b) =>
      (directOrder.get(a.via_server_id!) ?? direct.length) -
      (directOrder.get(b.via_server_id!) ?? direct.length),
    );
    const stride = CARD_H + CARD_GAP;
    const worldH = Math.max(360, 120 + direct.length * stride + ADD_H, 120 + via.length * stride);
    const worldW = (via.length ? VIA_X : DIRECT_X) + CARD_W + HUB_X;
    const cards = [direct, via].flatMap((column, index) => {
      const height = column.length * stride + (index === 0 ? ADD_H : -CARD_GAP);
      const top = (worldH - height) / 2;
      return column.map((server, row) => ({
        server,
        x: index === 0 ? DIRECT_X : VIA_X,
        y: top + row * stride,
        cy: top + row * stride + CARD_H / 2,
      }));
    });
    return {
      worldW, worldH, cards, hubY: worldH / 2,
      addY: (worldH + direct.length * stride - ADD_H) / 2,
      byId: new Map(cards.map((card) => [card.server.id, card])),
    };
  }, [servers]);

  const beginPan = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const target = event.target as HTMLElement;
    if (target.closest('.haru-conncanvas__float')) return;
    if (target.closest('.haru-conncanvas__hub')) {
      onClose?.();
      return;
    }
    if (target.closest('.haru-conncard, button')) return;
    onClose?.();
    dragRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      originX: camera.x,
      originY: camera.y,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
  };

  const move = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (drag?.pointerId !== event.pointerId) return;
    setCamera((current) => ({
      ...current,
      x: drag.originX + event.clientX - drag.startX,
      y: drag.originY + event.clientY - drag.startY,
    }));
  };

  const end = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.pointerId !== event.pointerId) return;
    dragRef.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  };

  useEffect(() => {
    const node = outerRef.current;
    if (!node) return;
    const onWheel = (event: WheelEvent) => {
      if ((event.target as HTMLElement).closest('.haru-conncanvas__float')) return;
      event.preventDefault();
      const rect = node.getBoundingClientRect();
      const px = event.clientX - rect.left;
      const py = event.clientY - rect.top;
      const current = cameraRef.current;
      const factor = event.deltaY < 0 ? 1.12 : 0.89;
      const zoom = clamp(current.zoom * factor, MIN_ZOOM, MAX_ZOOM);
      const ratio = zoom / current.zoom;
      setCamera({
        zoom,
        x: px - (px - current.x) * ratio,
        y: py - (py - current.y) * ratio,
      });
    };
    node.addEventListener('wheel', onWheel, { passive: false });
    return () => node.removeEventListener('wheel', onWheel);
  }, []);

  useEffect(() => {
    if (!selectedId) return;
    const onKey = (event: KeyboardEvent) => {
      // The Settings page is also aria-modal; only a real dialog above this
      // view owns Escape. Clear the canvas selection instead of closing the
      // whole Settings page.
      if (
        event.key === 'Escape'
        && !document.querySelector('[aria-modal="true"]:not([data-haru-settings-root])')
      ) {
        event.preventDefault();
        event.stopPropagation();
        onClose?.();
      }
    };
    const onOutside = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Element) || outerRef.current?.contains(target)) return;
      // The detail panel lives beside the canvas so it can share the list
      // view's markup; clicks inside it must not be treated as outside.
      if (
        !target.closest(
          '.haru-server-list__item, .haru-server-detail, .haru-servers-toolbar, .haru-servers-view, .haru-servers-canvas-hint, .haru-server-modal-backdrop',
        )
      ) {
        onClose?.();
      }
    };
    window.addEventListener('keydown', onKey);
    window.addEventListener('pointerdown', onOutside);
    return () => {
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('pointerdown', onOutside);
    };
  }, [selectedId, onClose]);

  const zoomBy = (factor: number) => {
    const rect = outerRef.current?.getBoundingClientRect();
    if (!rect) return;
    setCamera((current) => {
      const zoom = clamp(current.zoom * factor, MIN_ZOOM, MAX_ZOOM);
      const ratio = zoom / current.zoom;
      const px = rect.width / 2;
      const py = rect.height / 2;
      return {
        zoom,
        x: px - (px - current.x) * ratio,
        y: py - (py - current.y) * ratio,
      };
    });
  };

  const fit = useCallback((node: HTMLElement) => {
    const zoom = Math.min(1.3, node.clientWidth / layout.worldW, (node.clientHeight - 68) / layout.worldH);
    if (zoom <= 0) return;
    setCamera({
      zoom,
      x: (node.clientWidth - layout.worldW * zoom) / 2,
      y: Math.max(0, (node.clientHeight - layout.worldH * zoom) / 2),
    });
  }, [layout.worldH, layout.worldW]);

  useEffect(() => {
    const node = outerRef.current;
    if (!node) return;
    fit(node);
    setSize({ w: node.clientWidth, h: node.clientHeight });
    const observer = new ResizeObserver(() => {
      setSize({ w: node.clientWidth, h: node.clientHeight });
      fit(node);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [fit]);

  const selectedCard = selectedId ? layout.byId.get(selectedId) : undefined;
  const panel = selectedCard && size.w > 0
    ? (() => {
        const panelW = Math.min(PANEL_W, size.w - 24);
        const nodeLeft = camera.x + selectedCard.x * camera.zoom;
        const nodeRight = nodeLeft + CARD_W * camera.zoom;
        const left = clamp(nodeRight + panelW + 24 <= size.w ? nodeRight + 12 : nodeLeft - panelW - 12, 12, size.w - panelW - 12);
        const nodeTop = camera.y + selectedCard.y * camera.zoom;
        const top = clamp(nodeTop, 12, Math.max(12, size.h - 300));
        const maxHeight = Math.max(240, Math.min(520, size.h - top - 12));
        return { left, top, width: panelW, maxHeight };
      })()
    : null;

  const renderCard = ({ server, x, y }: (typeof layout.cards)[number]) => (
    <button
      key={server.id}
      type="button"
      className="haru-conncard"
      style={{ left: x, top: y, width: CARD_W, height: CARD_H }}
      data-selected={server.id === selectedId || undefined}
      aria-expanded={server.id === selectedId}
      onClick={() => onSelect(server.id)}
    >
      <span className="haru-conncard__icon" aria-hidden="true">
        <PhosphorIcon icon={serverIcon(server)} size={20} strokeWidth={1.5} color="currentColor" />
      </span>
      <span className="haru-conncard__copy">
        <strong>{server.name}</strong>
        <span className="haru-conncard__meta">
          <span className="haru-conncard__address" title={serverSubtitle(server)}>
            {serverSubtitle(server)}
          </span>
          <span className="haru-connstatus" data-tone={statusTone(server)}>
            <span className="haru-connstatus__dot" />
            {statusLabel(server)}
          </span>
        </span>
        {server.via_server_id && (
          <span className="haru-conncard__tag">
            {layout.byId.has(server.via_server_id) ? 'Via jump host' : 'Jump host unavailable'}
          </span>
        )}
      </span>
    </button>
  );

  const addCard = (
    <button type="button" className="haru-conncard haru-conncard--add" onClick={onAdd}
      style={{ left: DIRECT_X, top: layout.addY, width: CARD_W, height: ADD_H }}>
      <span className="haru-conncard__icon" aria-hidden="true">
        <PhosphorIcon icon={PlusIcon} size={18} strokeWidth={1.7} color="currentColor" />
      </span>
      <span className="haru-conncard__copy">
        <strong>Add server or VM</strong>
        <span>SSH host, VM, or jump box</span>
      </span>
    </button>
  );

  return (
    <div
      className="haru-conncanvas"
      ref={outerRef}
      onPointerDown={beginPan}
      onPointerMove={move}
      onPointerUp={end}
      onPointerCancel={end}
      role="region"
      aria-label="Remote connections. Drag to pan, wheel to zoom, select a node for details."
    >
      <div
        className="haru-conncanvas__world"
        style={{
          width: layout.worldW,
          height: layout.worldH,
          transform: `translate(${camera.x}px, ${camera.y}px) scale(${camera.zoom})`,
        }}
      >
        <svg
          className="haru-conncanvas__links"
          viewBox={`0 0 ${layout.worldW} ${layout.worldH}`}
          width={layout.worldW}
          height={layout.worldH}
          aria-hidden="true"
        >
          {layout.cards.length > 0 && <circle className="haru-conncanvas__port" cx={HUB_X + HUB_W} cy={layout.hubY} r={5} />}
          {layout.cards.map(({ server, x, cy }) => {
            const jump = server.via_server_id ? layout.byId.get(server.via_server_id) : undefined;
            if (server.via_server_id && !jump) return null;
            const startX = jump ? jump.x + CARD_W : HUB_X + HUB_W;
            const startY = jump?.cy ?? layout.hubY;
            const selected = server.id === selectedId || selectedCard?.server.via_server_id === server.id;
            return (
              <g className="haru-conncanvas__route" key={server.id}
                data-active={server.status === 'online' || undefined}
                data-selected={selected || undefined}
                data-via={Boolean(jump) || undefined}>
                <path
                  d={routePath(startX, startY, x, cy)}
                  className="haru-conncanvas__link"
                />
                {jump && <circle className="haru-conncanvas__port" cx={startX + 5} cy={startY} r={4} />}
                <circle className="haru-conncanvas__port" cx={x - 5} cy={cy} r={4} />
              </g>
            );
          })}
        </svg>

        <div className="haru-conncanvas__hub" style={{ left: HUB_X, top: layout.hubY - HUB_H / 2, width: HUB_W, height: HUB_H }}>
          <span className="haru-conncanvas__hub-icon" aria-hidden="true">
            <PhosphorIcon icon={DesktopIcon} size={22} strokeWidth={1.5} color="currentColor" />
          </span>
          <div className="haru-conncanvas__hub-copy">
            <strong>Local machine</strong>
            <span>SSH origin</span>
          </div>
          <span className="haru-connstatus" data-tone="online">
            <span className="haru-connstatus__dot" />
            Online
          </span>
        </div>

        {layout.cards.map(renderCard)}
        {addCard}
      </div>

      {panel && children && (
        <div
          className="haru-conncanvas__float"
          key={selectedId ?? 'none'}
          style={{ left: panel.left, top: panel.top, width: panel.width, maxHeight: panel.maxHeight }}
          onPointerDown={(event) => event.stopPropagation()}
        >
          {onClose && (
            <button
              type="button"
              className="haru-conncanvas__float-close"
              onClick={onClose}
              aria-label="Close server details"
            >
              <PhosphorIcon icon={XIcon} size={12} strokeWidth={1.8} color="currentColor" />
            </button>
          )}
          <div className="haru-conncanvas__float-body">{children}</div>
        </div>
      )}

      <div className="haru-conncanvas__controls">
        <button type="button" onClick={() => zoomBy(1.15)} aria-label="Zoom in">
          <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </button>
        <span className="haru-conncanvas__zoom">{Math.round(camera.zoom * 100)}%</span>
        <button type="button" onClick={() => zoomBy(0.87)} aria-label="Zoom out">
          <PhosphorIcon icon={MinusIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </button>
        <button type="button" onClick={() => outerRef.current && fit(outerRef.current)} aria-label="Fit all servers">
          <PhosphorIcon icon={ResetIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </button>
      </div>
      <div className="haru-conncanvas__hint">
        <span><i /> Direct SSH</span>
        <span><i /> Via jump host</span>
      </div>
    </div>
  );
}

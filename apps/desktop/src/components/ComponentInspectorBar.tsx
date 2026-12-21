import { useCallback, useEffect, useRef, useState, type RefObject } from 'react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  ChatCircleDotsIcon,
  CursorIcon as Cursor01Icon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import {
  HARU_INSPECT_MSG,
  HARU_SELECTED_MSG,
  emitPrototypeSelection,
  enrichComponentSelection,
  isTrustedPreviewMessage,
  sanitizeComponentSelection,
  type ComponentElementSelection,
  type ComponentSelectionContext,
  type PrototypeSelectionDetail,
} from '../lib/api/componentInspector';
import './component-inspector.css';

export interface ComponentInspectorState {
  inspecting: boolean;
  setInspecting: (next: boolean) => void;
  toggleInspect: () => void;
  lastQuoted: ComponentElementSelection | null;
  lastAttached: PrototypeSelectionDetail | null;
  attachToAgent: () => void;
  clearAll: () => void;
  syncInspect: () => void;
}

/**
 * Element-selection controller for sandboxed component preview iframes.
 * Clicking an element in inspect mode forwards the selection directly into
 * the composer's quote widget instead of keeping an inline form in the canvas.
 *
 * Messages are accepted only from this iframe's own window (and its origin
 * when the browser reports a concrete one), then sanitized and enriched with
 * parent-side component, source-map and theme context.
 */
export function useComponentInspector(
  iframeRef: RefObject<HTMLIFrameElement | null>,
  resetKey?: string | null,
  onSelectElement?: (selection: ComponentElementSelection) => void,
  context?: ComponentSelectionContext,
): ComponentInspectorState {
  const [inspecting, setInspecting] = useState(false);
  const [lastQuoted, setLastQuotedState] = useState<ComponentElementSelection | null>(null);
  const [lastAttached, setLastAttached] = useState<PrototypeSelectionDetail | null>(null);
  const lastQuotedRef = useRef<ComponentElementSelection | null>(null);
  const callbackRef = useRef(onSelectElement);
  callbackRef.current = onSelectElement;
  const contextRef = useRef(context);
  contextRef.current = context;

  const setLastQuoted = useCallback((next: ComponentElementSelection | null) => {
    lastQuotedRef.current = next;
    setLastQuotedState(next);
  }, []);

  const syncInspect = useCallback(() => {
    const win = iframeRef.current?.contentWindow;
    if (!win) return;
    win.postMessage({ type: HARU_INSPECT_MSG, enabled: inspecting }, '*');
  }, [iframeRef, inspecting]);

  useEffect(() => {
    syncInspect();
  }, [syncInspect]);

  useEffect(() => {
    setInspecting(false);
    setLastQuoted(null);
    setLastAttached(null);
  }, [resetKey, setLastQuoted]);

  useEffect(() => {
    const handleMessage = (event: MessageEvent) => {
      const frame = iframeRef.current;
      if (!isTrustedPreviewMessage(event, frame)) return;
      const payload = event.data as { type?: unknown; selection?: unknown } | null;
      if (!payload || payload.type !== HARU_SELECTED_MSG) return;
      const sanitized = sanitizeComponentSelection(payload.selection);
      if (!sanitized) return;
      const enriched = enrichComponentSelection(sanitized, contextRef.current);
      setLastQuoted(enriched);
      setLastAttached(null);
      callbackRef.current?.(enriched);
    };
    window.addEventListener('message', handleMessage);
    return () => window.removeEventListener('message', handleMessage);
  }, [iframeRef, setLastQuoted]);

  const toggleInspect = useCallback(() => {
    setInspecting((prev) => !prev);
  }, []);

  const attachToAgent = useCallback(() => {
    const selection = lastQuotedRef.current;
    if (!selection) return;
    const ctx = contextRef.current;
    const title = ctx?.componentName ?? ctx?.componentId ?? 'Component';
    const detail = emitPrototypeSelection(title, ctx?.location, selection);
    setLastAttached(detail);
  }, []);

  const clearAll = useCallback(() => {
    setInspecting(false);
    setLastQuoted(null);
    setLastAttached(null);
  }, [setLastQuoted]);

  return {
    inspecting,
    setInspecting,
    toggleInspect,
    lastQuoted,
    lastAttached,
    attachToAgent,
    clearAll,
    syncInspect,
  };
}

export interface ComponentInspectorBarProps {
  inspector: ComponentInspectorState;
}

/**
 * Quiet single-line inspect status indicator while element picking is active,
 * with an explicit "Attach to agent" action for the structured context.
 */
export default function ComponentInspectorBar({ inspector }: ComponentInspectorBarProps) {
  const { inspecting, lastQuoted, lastAttached, attachToAgent, clearAll } = inspector;

  if (!inspecting) {
    return null;
  }

  const attached = Boolean(lastAttached && lastAttached.selection === lastQuoted);
  const source = lastQuoted?.sourceFiles?.[0];

  return (
    <div className="haru-comp-inspector" role="status" aria-label="Element selector active">
      <div className="haru-comp-inspector-head">
        <div className="haru-comp-inspector-title">
          <PhosphorIcon icon={Cursor01Icon} size={13} strokeWidth={1.8} color="var(--accent)" />
          {lastQuoted ? (
            <>
              <span>Quoted in composer</span>
              <span className="haru-comp-inspector-sel" title={lastQuoted.selector}>
                {lastQuoted.label}
              </span>
              {source && (
                <span
                  className="haru-comp-inspector-meta"
                  title={source.span ? `${source.path}:${source.span.line}:${source.span.column}` : source.path}
                >
                  {source.path}
                  {source.span ? `:${source.span.line}` : ''}
                </span>
              )}
            </>
          ) : (
            <span className="haru-comp-inspector-hint">Click any element to quote it in the command box</span>
          )}
        </div>
        <div className="haru-comp-inspector-actions">
          {lastQuoted && (
            <button
              type="button"
              className="haru-comp-inspector-btn haru-comp-inspector-attach"
              data-attached={attached || undefined}
              onClick={attachToAgent}
              title="Attach this selection as structured context (does not send)"
              aria-label="Attach selection to agent"
            >
              <PhosphorIcon
                icon={attached ? Tick02Icon : ChatCircleDotsIcon}
                size={12}
                strokeWidth={2}
                color="currentColor"
              />
              {attached ? 'Attached' : 'Attach to agent'}
            </button>
          )}
          <button
            type="button"
            className="haru-comp-inspector-btn"
            onClick={clearAll}
            title="Finish selecting elements"
            aria-label="Finish selecting elements"
          >
            <PhosphorIcon
              icon={lastQuoted ? Tick02Icon : Cancel01Icon}
              size={12}
              strokeWidth={2}
              color="currentColor"
            />
            Done
          </button>
        </div>
      </div>
    </div>
  );
}

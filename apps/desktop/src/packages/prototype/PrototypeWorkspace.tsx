import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ChatCircleDotsIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { useHaruStore } from '../../store/haruStore';
import {
  componentList,
  invalidateComponentRead,
  type ComponentInfo,
} from '../../lib/api/components';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import type {
  ComponentElementSelection,
  PrototypeSelectionDetail,
} from '../../lib/api/componentInspector';
import { useCanvasDocument } from './useCanvasDocument';
import CanvasStage from './components/CanvasStage';
import ToolPill from './components/ToolPill';
import ProjectSwitcher from './components/ProjectSwitcher';
import ChatDrawer, { type ChatSeed } from './components/ChatDrawer';
import InspectorChip from './components/InspectorChip';
import ComponentPicker, { type ComponentListStatus } from './components/ComponentPicker';
import { buildComponentCreatePrompt, buildPrototypeContext } from './model/context';
import { fitBounds, screenToWorld, zoomAroundCenter } from './model/viewport';
import {
  DEFAULT_FRAME_SIZE,
  isTextEntryTarget,
  toolForShortcut,
  type Point,
  type Rect,
  type Size,
  type Tool,
} from './model/types';
import './prototype.css';

const EVENT_COALESCE_MS = 200;

/**
 * HARU Prototype - the canvas-first workspace.
 *
 * One infinite canvas of artboard frames, each hosting one component from
 * `<project>/.haru/components/`, with a floating project scope, tool pill and
 * a chat drawer seeded with `<prototype-context>`. Everything is borderless:
 * the ladder and hairlines do the separation and the only elevated surfaces
 * are the transient popovers and the tool chrome.
 */
export default function PrototypeWorkspace({ projectDir }: { projectDir: string }) {
  const projects = useHaruStore((state) => state.projects);
  const [activeDir, setActiveDir] = useState(projectDir);
  const canvas = useCanvasDocument(activeDir);

  const [tool, setTool] = useState<Tool>('select');
  const [components, setComponents] = useState<ComponentInfo[]>([]);
  const [componentStatus, setComponentStatus] = useState<ComponentListStatus>('loading');
  const [componentError, setComponentError] = useState<string | null>(null);
  const [componentNonces, setComponentNonces] = useState<Record<string, number>>({});
  const [pickerFrameId, setPickerFrameId] = useState<string | null>(null);
  const [activeCommentId, setActiveCommentId] = useState<string | null>(null);
  const [chatOpen, setChatOpen] = useState(false);
  const [chatSeed, setChatSeed] = useState<ChatSeed | null>(null);
  const [elementSelection, setElementSelection] = useState<{
    frameId: string;
    selection: ComponentElementSelection;
  } | null>(null);
  const [stageSize, setStageSize] = useState<Size>({ width: 0, height: 0 });
  const seedNonce = useRef(0);
  const loadSeq = useRef(0);

  // The canvas follows the project the conversation/window is on, but the
  // floating selector can scope it to another project without moving the app.
  useEffect(() => {
    setActiveDir(projectDir);
    setElementSelection(null);
    setActiveCommentId(null);
  }, [projectDir]);

  const loadComponents = useCallback(async () => {
    const seq = ++loadSeq.current;
    setComponentStatus('loading');
    setComponentError(null);
    try {
      const list = await componentList(activeDir);
      if (seq !== loadSeq.current) return;
      setComponents(list);
      setComponentStatus('ready');
    } catch (cause) {
      if (seq !== loadSeq.current) return;
      setComponents([]);
      setComponentError(cause instanceof Error ? cause.message : String(cause));
      setComponentStatus('error');
    }
  }, [activeDir]);

  useEffect(() => {
    void loadComponents();
  }, [loadComponents]);

  // Saved/deleted components refresh the catalogue and bump the preview nonce
  // of the affected frame. Bursts coalesce into one trailing refresh.
  useEffect(() => {
    let timer: number | null = null;
    const schedule = (id?: string) => {
      if (id) {
        invalidateComponentRead(activeDir, id);
        setComponentNonces((previous) => ({ ...previous, [id]: (previous[id] ?? 0) + 1 }));
      }
      if (timer !== null) return;
      timer = window.setTimeout(() => {
        timer = null;
        void loadComponents();
      }, EVENT_COALESCE_MS);
    };
    const offSaved = globalEventBus.on<{ id?: string }>('component.saved', (event) =>
      schedule(event?.id),
    );
    const offDeleted = globalEventBus.on<{ id?: string }>('component.deleted', (event) =>
      schedule(event?.id),
    );
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      offSaved();
      offDeleted();
    };
  }, [activeDir, loadComponents]);

  const componentsById = useMemo(
    () => new Map(components.map((component) => [component.id, component])),
    [components],
  );
  const componentNames = useMemo(
    () => new Map(components.map((component) => [component.id, component.name])),
    [components],
  );

  const contextText = useMemo(
    () =>
      buildPrototypeContext({
        projectDir: activeDir,
        frames: canvas.doc.frames,
        selectedFrameIds: canvas.selection,
        componentNames,
        element: elementSelection?.selection ?? null,
        comments: canvas.doc.comments,
      }),
    [
      activeDir,
      canvas.doc.comments,
      canvas.doc.frames,
      canvas.selection,
      componentNames,
      elementSelection,
    ],
  );

  const seedChat = useCallback((text: string) => {
    seedNonce.current += 1;
    setChatSeed({ text, nonce: seedNonce.current });
    setChatOpen(true);
  }, []);

  const handleStageSize = useCallback((next: Size) => {
    setStageSize((previous) =>
      previous.width === next.width && previous.height === next.height ? previous : next,
    );
  }, []);

  const fitFrames = useCallback(() => {
    if (stageSize.width <= 0 || stageSize.height <= 0) return;
    canvas.setViewport(fitBounds(canvas.doc.frames, stageSize));
  }, [canvas, stageSize]);

  const zoomBy = useCallback(
    (factor: number) => {
      if (stageSize.width <= 0 || stageSize.height <= 0) return;
      canvas.setViewport(
        zoomAroundCenter(canvas.doc.viewport, stageSize, canvas.doc.viewport.zoom * factor),
      );
    },
    [canvas, stageSize],
  );

  const changeTool = useCallback((next: Tool) => {
    setTool(next);
    if (next !== 'inspect') setElementSelection(null);
    if (next !== 'comment') setActiveCommentId(null);
  }, []);

  // Canvas-wide shortcuts. They never fire while a text field has focus, and
  // modified chords stay out of the unmodified tool keys.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (isTextEntryTarget(event.target)) return;
      const mod = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();

      if (event.key === 'Escape') {
        if (pickerFrameId) setPickerFrameId(null);
        else if (activeCommentId) setActiveCommentId(null);
        else if (elementSelection) setElementSelection(null);
        else if (canvas.selection.length > 0) canvas.clearSelection();
        else if (tool !== 'select') changeTool('select');
        return;
      }

      if (mod) {
        if (key === '0') {
          event.preventDefault();
          fitFrames();
        } else if (key === '=' || key === '+') {
          event.preventDefault();
          zoomBy(1.2);
        } else if (key === '-') {
          event.preventDefault();
          zoomBy(1 / 1.2);
        } else if (key === 'd') {
          event.preventDefault();
          canvas.duplicateSelected();
        } else if (key === ']') {
          event.preventDefault();
          canvas.bringSelectedToFront();
        } else if (key === '[') {
          event.preventDefault();
          canvas.sendSelectedToBack();
        }
        return;
      }

      if (event.altKey) return;

      if (event.key === 'Delete' || event.key === 'Backspace') {
        if (canvas.selection.length > 0) {
          event.preventDefault();
          canvas.removeSelected();
        }
        return;
      }

      if (event.key.startsWith('Arrow') && canvas.selection.length > 0) {
        event.preventDefault();
        const step = event.shiftKey ? 1 : 8;
        const dx = event.key === 'ArrowRight' ? step : event.key === 'ArrowLeft' ? -step : 0;
        const dy = event.key === 'ArrowDown' ? step : event.key === 'ArrowUp' ? -step : 0;
        const frame = canvas.selectedFrames[0];
        if (frame) canvas.updateFrame(frame.id, { x: frame.x + dx, y: frame.y + dy });
        return;
      }

      const nextTool = toolForShortcut(event.key);
      if (nextTool && !event.shiftKey) {
        event.preventDefault();
        // F selects the frame tool; pressing it again creates a frame at the
        // centre of the view, so frames are reachable without a pointer.
        if (nextTool === 'frame' && tool === 'frame' && stageSize.width > 0) {
          const center = screenToWorld(canvas.doc.viewport, {
            x: stageSize.width / 2,
            y: stageSize.height / 2,
          });
          canvas.createFrame({
            at: {
              x: center.x - DEFAULT_FRAME_SIZE.width / 2,
              y: center.y - DEFAULT_FRAME_SIZE.height / 2,
            },
          });
          changeTool('select');
          return;
        }
        changeTool(nextTool);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    activeCommentId,
    canvas,
    changeTool,
    elementSelection,
    fitFrames,
    pickerFrameId,
    stageSize,
    tool,
    zoomBy,
  ]);

  const createFrame = useCallback(
    (rect: Rect) => {
      canvas.createFrame({
        at: { x: rect.x, y: rect.y },
        size: { width: rect.width, height: rect.height },
      });
      changeTool('select');
    },
    [canvas, changeTool],
  );

  const addSimilar = useCallback(
    (id: string) => {
      const source = canvas.doc.frames.find((frame) => frame.id === id);
      if (!source) return;
      canvas.createFrame({
        at: { x: source.x + source.width + 24, y: source.y },
        size: { width: source.width, height: source.height },
        componentId: source.componentId,
        title: source.componentId
          ? `${componentsById.get(source.componentId)?.name ?? source.title} copy`
          : `${source.title} copy`,
      });
    },
    [canvas, componentsById],
  );

  const assignComponent = useCallback(
    (componentId: string | null) => {
      if (!pickerFrameId) return;
      canvas.assignComponent(
        pickerFrameId,
        componentId,
        componentId ? componentsById.get(componentId)?.name : undefined,
      );
      setPickerFrameId(null);
    },
    [canvas, componentsById, pickerFrameId],
  );

  const placeComment = useCallback(
    (at: Point, frameId: string | null) => {
      const id = canvas.addComment(at, frameId);
      if (id) setActiveCommentId(id);
    },
    [canvas],
  );

  const saveComment = useCallback(
    (id: string, text: string) => {
      canvas.updateComment(id, text);
      setActiveCommentId(null);
    },
    [canvas],
  );

  const deleteComment = useCallback(
    (id: string) => {
      canvas.deleteComment(id);
      setActiveCommentId(null);
    },
    [canvas],
  );

  const handleAttach = useCallback(
    (_detail: PrototypeSelectionDetail) => {
      seedChat('Please update the selected element: ');
    },
    [seedChat],
  );

  const pickerFrame = pickerFrameId
    ? canvas.doc.frames.find((frame) => frame.id === pickerFrameId) ?? null
    : null;
  const selectedElementFrame = elementSelection
    ? canvas.doc.frames.find((frame) => frame.id === elementSelection.frameId) ?? null
    : null;

  return (
    <div className="hp-root">
      <CanvasStage
        projectDir={activeDir}
        doc={canvas.doc}
        tool={tool}
        selection={canvas.selection}
        componentsById={componentsById}
        componentNonces={componentNonces}
        activeCommentId={activeCommentId}
        onSizeChange={handleStageSize}
        onSelectFrames={canvas.setSelection}
        onSelectFrame={canvas.selectFrame}
        onViewportChange={canvas.setViewport}
        onCreateFrame={createFrame}
        onFrameRect={canvas.setFrameRect}
        onOpenPicker={setPickerFrameId}
        onDuplicate={(id) => {
          canvas.setSelection([id]);
          canvas.duplicateSelected([id]);
        }}
        onDelete={(id) => {
          canvas.setSelection([id]);
          canvas.removeSelected([id]);
        }}
        onBringToFront={(id) => {
          canvas.setSelection([id]);
          canvas.bringSelectedToFront([id]);
        }}
        onSendToBack={(id) => {
          canvas.setSelection([id]);
          canvas.sendSelectedToBack([id]);
        }}
        onAddSimilar={addSimilar}
        onElementSelect={(frameId, selection) => setElementSelection({ frameId, selection })}
        onSeedChat={seedChat}
        onPlaceComment={placeComment}
        onOpenComment={(id) => {
          setActiveCommentId(id);
          changeTool('select');
        }}
        onSaveComment={saveComment}
        onDeleteComment={deleteComment}
        onCloseComment={() => setActiveCommentId(null)}
      />

      <ProjectSwitcher
        projects={projects}
        activeDir={activeDir}
        onSelect={(path) => {
          setActiveDir(path);
          changeTool('select');
          setElementSelection(null);
          setActiveCommentId(null);
          setPickerFrameId(null);
        }}
      />

      <ToolPill
        tool={tool}
        onToolChange={changeTool}
        zoom={canvas.doc.viewport.zoom}
        onZoomIn={() => zoomBy(1.2)}
        onZoomOut={() => zoomBy(1 / 1.2)}
        onFit={fitFrames}
        onResetZoom={() => {
          if (stageSize.width <= 0 || stageSize.height <= 0) return;
          canvas.setViewport(
            zoomAroundCenter(canvas.doc.viewport, stageSize, 1),
          );
        }}
        canFit={canvas.doc.frames.length > 0}
      />

      {elementSelection && (
        <InspectorChip
          frameTitle={selectedElementFrame?.title ?? 'Frame'}
          componentId={selectedElementFrame?.componentId ?? null}
          componentName={
            selectedElementFrame?.componentId
              ? componentsById.get(selectedElementFrame.componentId)?.name
              : null
          }
          location={
            selectedElementFrame?.componentId
              ? `.haru/components/${selectedElementFrame.componentId}/`
              : undefined
          }
          selection={elementSelection.selection}
          onAttach={handleAttach}
          onClear={() => setElementSelection(null)}
        />
      )}

      {componentStatus === 'error' && (
        <div className="hp-banner" role="alert">
          <PhosphorIcon
            icon={WarningCircleIcon}
            size={13}
            strokeWidth={1.6}
            color="var(--warning)"
          />
          <span>Components are unavailable in this project.</span>
          <button type="button" className="hp-btn-ghost" onClick={() => void loadComponents()}>
            Retry
          </button>
        </div>
      )}

      <button
        type="button"
        className="hp-chat-toggle"
        aria-label={chatOpen ? 'Close prototype chat' : 'Open prototype chat'}
        aria-pressed={chatOpen}
        aria-expanded={chatOpen}
        aria-controls="hp-chat-drawer"
        onClick={() => setChatOpen((value) => !value)}
      >
        <PhosphorIcon icon={ChatCircleDotsIcon} size={16} strokeWidth={1.6} color="currentColor" />
      </button>

      <ChatDrawer
        open={chatOpen}
        onClose={() => setChatOpen(false)}
        projectDir={activeDir}
        contextText={contextText}
        seed={chatSeed}
      />

      <ComponentPicker
        open={pickerFrameId !== null}
        frame={pickerFrame}
        components={components}
        status={componentStatus}
        error={componentError}
        onRetry={() => void loadComponents()}
        onPick={assignComponent}
        onClose={() => setPickerFrameId(null)}
        onCreate={() => {
          setPickerFrameId(null);
          seedChat(buildComponentCreatePrompt());
        }}
      />
    </div>
  );
}

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  ArrowLeftIcon as ArrowLeft01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  MinusIcon as MinusSignIcon,
  PlayIcon,
  ArrowClockwiseIcon as RefreshIcon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import GenUiWidget, { type GenUiSpec } from '../../components/chat/GenUiRenderer';
import { Loader } from '../../packages/motion';
import { formatScheduleLabel, type ScheduledTask } from '../../lib/api/scheduledTasks';
import { harnessProjectThread } from '../../lib/api/harness';
import { openInChat } from '../../lib/windowAgent';
import { useAgentWindowStore } from '../agentStore';
import {
  buildAutomationWorkflow,
  buildNodeGenUiSpec,
  calcBezierWire,
  extractSessionDigest,
  formatNextRunLabel,
  formatScheduleCadence,
  type AutomationNode,
  type LiveSessionDigest,
} from './automationGraph';
import { automationAgent } from './automationAgents';
import './automation.css';

export interface AutomationCanvasProps {
  task: ScheduledTask;
  busy?: boolean;
  onBack: () => void;
  onToggle: (task: ScheduledTask) => void | Promise<void>;
  onRunNow: (task: ScheduledTask) => void | Promise<void>;
  onOpenSession: (sessionId: string) => void;
}

function timeAgo(ms: number): string {
  const secs = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (secs < 60) return `${secs}s ago`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  return `${Math.floor(hrs / 24)}d ago`;
}

export default function AutomationCanvas({
  task,
  busy = false,
  onBack,
  onToggle,
  onRunNow,
  onOpenSession,
}: AutomationCanvasProps) {
  const [liveTrace, setLiveTrace] = useState<LiveSessionDigest | null>(null);
  const [selectedNodeId, setSelectedNodeId] = useState<string>(() =>
    task.last_status === 'completed' || task.last_status === 'failed' || task.last_status === 'error'
      ? 'output'
      : 'trigger',
  );
  const [nodePositions, setNodePositions] = useState<Record<string, { x: number; y: number }>>({});
  const [pan, setPan] = useState({ x: 18, y: 24 });
  const [zoom, setZoom] = useState(1);
  const [canvasMode, setCanvasMode] = useState<'canvas' | 'genui' | 'report'>('canvas');

  const panDragRef = useRef<{ startX: number; startY: number; origX: number; origY: number } | null>(null);
  const nodeDragRef = useRef<{
    id: string;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
    moved: boolean;
  } | null>(null);

  useEffect(() => {
    setNodePositions({});
    setSelectedNodeId(
      task.last_status === 'completed' || task.last_status === 'failed' || task.last_status === 'error'
        ? 'output'
        : 'trigger',
    );
  }, [task.id, task.last_status]);

  useEffect(() => {
    if (!task.dir || !task.last_session_id) {
      setLiveTrace(null);
      return;
    }
    let alive = true;
    const poll = () => {
      void harnessProjectThread(task.dir)
        .then((sections) => {
          if (!alive) return;
          setLiveTrace(extractSessionDigest(sections, task.last_session_id));
        })
        .catch(() => {
          /* trace fetch stays best-effort */
        });
    };
    poll();
    const isActive = task.last_status === 'running' || task.last_status === 'queued';
    const interval = window.setInterval(poll, isActive ? 2500 : 12_000);
    return () => {
      alive = false;
      window.clearInterval(interval);
    };
  }, [task.dir, task.last_session_id, task.last_status]);

  const baseWorkflow = useMemo(
    () => buildAutomationWorkflow(task, liveTrace),
    [task, liveTrace],
  );

  const nodes = useMemo<AutomationNode[]>(
    () =>
      baseWorkflow.nodes.map((node) => {
        const override = nodePositions[node.id];
        return override ? { ...node, x: override.x, y: override.y } : node;
      }),
    [baseWorkflow.nodes, nodePositions],
  );

  const nodeMap = useMemo(() => new Map(nodes.map((n) => [n.id, n])), [nodes]);
  const selectedNode = nodeMap.get(selectedNodeId) ?? nodes[0] ?? null;

  const inspectorSpec = useMemo<GenUiSpec | null>(() => {
    if (!selectedNode) return null;
    if (canvasMode === 'genui' && baseWorkflow.widget && Array.isArray(baseWorkflow.widget.blocks)) {
      return {
        title: String(baseWorkflow.widget.title ?? task.name),
        subtitle: typeof baseWorkflow.widget.subtitle === 'string' ? baseWorkflow.widget.subtitle : formatScheduleLabel(task),
        badge: task.last_status ?? (task.enabled ? 'armed' : 'paused'),
        vars: (baseWorkflow.widget.vars as GenUiSpec['vars']) ?? {},
        blocks: baseWorkflow.widget.blocks as GenUiSpec['blocks'],
      };
    }
    return buildNodeGenUiSpec(task, selectedNode, baseWorkflow);
  }, [baseWorkflow, canvasMode, selectedNode, task]);

  const sendToAgent = useCallback((promptText: string, title?: string) => {
    useAgentWindowStore.getState().setView('home');
    window.setTimeout(() => {
      void openInChat({
        text: promptText,
        title: title ?? task.name,
        source: 'component',
      });
    }, 220);
  }, [task.name]);

  const handleStageMouseDown = (event: React.MouseEvent<HTMLDivElement>) => {
    if ((event.target as HTMLElement).closest('.haw-auto-node')) return;
    panDragRef.current = {
      startX: event.clientX,
      startY: event.clientY,
      origX: pan.x,
      origY: pan.y,
    };
  };

  const handleStageMouseMove = (event: React.MouseEvent<HTMLDivElement>) => {
    if (nodeDragRef.current) {
      const drag = nodeDragRef.current;
      const dx = (event.clientX - drag.startX) / zoom;
      const dy = (event.clientY - drag.startY) / zoom;
      if (Math.abs(dx) > 3 || Math.abs(dy) > 3) drag.moved = true;
      setNodePositions((prev) => ({
        ...prev,
        [drag.id]: {
          x: Math.round(drag.origX + dx),
          y: Math.round(drag.origY + dy),
        },
      }));
      return;
    }
    if (panDragRef.current) {
      const drag = panDragRef.current;
      setPan({
        x: Math.round(drag.origX + (event.clientX - drag.startX)),
        y: Math.round(drag.origY + (event.clientY - drag.startY)),
      });
    }
  };

  const handleStageMouseUp = () => {
    nodeDragRef.current = null;
    panDragRef.current = null;
  };

  const running = task.last_status === 'running' || liveTrace?.status === 'running';
  const agentInfo = automationAgent(task.agent);
  const nextRunLabel = formatNextRunLabel(task);

  return (
    <div className="haw-auto-canvas-shell">
      <div className="haw-auto-bar">
        <div className="haw-auto-bar-left">
          <button
            type="button"
            className="haw-sched-run-btn"
            onClick={onBack}
            title="Back to automations list"
          >
            <PhosphorIcon icon={ArrowLeft01Icon} size={13} strokeWidth={1.9} color="currentColor" />
            <span>Automations</span>
          </button>

          <button
            type="button"
            className="haw-sched-toggle"
            data-enabled={task.enabled ? 'true' : 'false'}
            disabled={busy}
            onClick={() => void onToggle(task)}
            title={task.enabled ? 'Pause automation' : 'Enable automation'}
            aria-label={task.enabled ? `Pause ${task.name}` : `Enable ${task.name}`}
          >
            <PhosphorIcon icon={Tick02Icon} size={11} strokeWidth={2.4} color="currentColor" />
          </button>

          <h2 className="haw-auto-bar-title" title={task.name}>
            {task.name}
          </h2>
          <span className="haw-sched-badge" data-trigger={task.trigger}>
            {formatScheduleLabel(task)}
          </span>
          <span className="haw-sched-agent" data-agent={agentInfo.id} title={agentInfo.detail}>
            {agentInfo.label}
          </span>
          {running && <Loader variant="lattice" status="working" size="xs" />}
        </div>

        <div className="haw-auto-bar-actions">
          <div className="haw-mode-switch" role="group" aria-label="Canvas mode">
            <button
              type="button"
              className={canvasMode === 'canvas' ? 'haw-active' : undefined}
              onClick={() => setCanvasMode('canvas')}
            >
              Canvas
            </button>
            <button
              type="button"
              className={canvasMode === 'genui' ? 'haw-active' : undefined}
              onClick={() => setCanvasMode('genui')}
            >
              GenUI View
            </button>
            <button
              type="button"
              className={canvasMode === 'report' ? 'haw-active' : undefined}
              onClick={() => setCanvasMode('report')}
            >
              Report
            </button>
          </div>

          <button
            type="button"
            className="haw-sched-run-btn"
            disabled={busy}
            onClick={() => void onRunNow(task)}
            title="Run this automation workflow now"
          >
            <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={2} color="currentColor" />
            <span>Run now</span>
          </button>

          <button
            type="button"
            className="haw-sched-run-btn"
            onClick={() =>
              sendToAgent(
                `Update the automation "${task.name}" (id: ${task.id}) using \`schedule_task\` with updated \`workflow\` nodes and Generative UI spec:\n\nChange: `,
                `Edit ${task.name}`,
              )
            }
            title="Ask Aleph to modify this workflow"
          >
            <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.8} color="currentColor" />
            <span>Edit with Aleph</span>
          </button>

          {task.last_session_id && !task.last_session_id.startsWith('queued-') && (
            <button
              type="button"
              className="haw-sched-session-link"
              onClick={() => onOpenSession(task.last_session_id!)}
            >
              Open thread
            </button>
          )}
        </div>
      </div>

      {canvasMode === 'report' ? (
        <div className="haw-auto-report">
          <div className="haw-auto-report-head">
            <div>
              <span className="haw-auto-report-status" data-status={(liveTrace?.status || task.last_status || (task.enabled ? 'armed' : 'idle')).toLowerCase()}>
                {(liveTrace?.status || task.last_status || (task.enabled ? 'armed' : 'idle')).toLowerCase()}
              </span>
              <p>
                {agentInfo.label} · {formatScheduleCadence(task)} · {task.run_count}{' '}
                {task.run_count === 1 ? 'run' : 'runs'}
                {task.last_run_at_ms ? ` · last ${timeAgo(task.last_run_at_ms)}` : ''}
                {nextRunLabel ? ` · ${nextRunLabel}` : ''}
              </p>
            </div>
            <div className="haw-auto-report-actions">
              <button
                type="button"
                className="haw-sched-run-btn"
                disabled={busy}
                onClick={() => void onRunNow(task)}
              >
                <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={2} color="currentColor" />
                <span>Run now</span>
              </button>
              {task.last_session_id && !task.last_session_id.startsWith('queued-') && (
                <button
                  type="button"
                  className="haw-sched-run-btn"
                  onClick={() => onOpenSession(task.last_session_id!)}
                >
                  Open thread
                </button>
              )}
            </div>
          </div>

          <section className="haw-auto-report-block">
            <h3>Outcome</h3>
            {liveTrace?.error ? (
              <p className="haw-auto-report-error">{liveTrace.error}</p>
            ) : liveTrace?.summary ? (
              <p className="haw-auto-report-body">{liveTrace.summary}</p>
            ) : task.last_session_id ? (
              <p className="haw-auto-report-muted">
                No summary captured yet. Open the thread to read the full transcript.
              </p>
            ) : (
              <p className="haw-auto-report-muted">
                No runs yet. Use Run now, or wait for {formatScheduleLabel(task).toLowerCase()}.
              </p>
            )}
          </section>

          <section className="haw-auto-report-block">
            <h3>Activity</h3>
            {liveTrace?.tools.length ? (
              <ul className="haw-auto-report-tools">
                {liveTrace.tools.map((tool, index) => (
                  <li key={`${tool.name}-${index}`} data-status={tool.status.toLowerCase()}>
                    <span className="haw-auto-report-dot" />
                    <span>{tool.name}</span>
                    <span className="haw-auto-report-tool-status">{tool.status}</span>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="haw-auto-report-muted">No tool activity recorded for the last run.</p>
            )}
          </section>
        </div>
      ) : canvasMode === 'genui' && inspectorSpec ? (
        <div style={{ flex: 1, overflowY: 'auto', padding: 14 }}>
          <GenUiWidget
            source={JSON.stringify(inspectorSpec)}
            closed={true}
            onAnswer={(promptText) => sendToAgent(promptText, task.name)}
          />
        </div>
      ) : (
        <div className="haw-auto-stage-wrap">
          <div
            className="haw-auto-stage"
            onMouseDown={handleStageMouseDown}
            onMouseMove={handleStageMouseMove}
            onMouseUp={handleStageMouseUp}
            onMouseLeave={handleStageMouseUp}
          >
            <div
              className="haw-auto-world"
              style={{ transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})` }}
            >
              <svg className="haw-auto-wires" aria-hidden="true">
                {baseWorkflow.edges.map((edge) => {
                  const from = nodeMap.get(edge.from);
                  const to = nodeMap.get(edge.to);
                  if (!from || !to) return null;
                  return (
                    <path
                      key={edge.id}
                      d={calcBezierWire(from, to)}
                      className="haw-auto-wire"
                      data-active={edge.active ? 'true' : undefined}
                    />
                  );
                })}
              </svg>

              {nodes.map((node, index) => (
                <button
                  key={node.id}
                  type="button"
                  className="haw-auto-node"
                  data-selected={selectedNode?.id === node.id || undefined}
                  data-status={node.status}
                  style={{ left: node.x, top: node.y }}
                  onMouseDown={(event) => {
                    event.stopPropagation();
                    nodeDragRef.current = {
                      id: node.id,
                      startX: event.clientX,
                      startY: event.clientY,
                      origX: node.x,
                      origY: node.y,
                      moved: false,
                    };
                  }}
                  onClick={() => {
                    setSelectedNodeId(node.id);
                  }}
                >
                  {index > 0 && <span className="haw-auto-port-in" aria-hidden="true" />}
                  {index < nodes.length - 1 && <span className="haw-auto-port-out" aria-hidden="true" />}
                  <div className="haw-auto-node-head">
                    <span className="haw-auto-node-kind">{node.kind}</span>
                    <span className="haw-auto-node-dot" data-status={node.status} title={node.status} />
                  </div>
                  <div className="haw-auto-node-title" title={node.label}>
                    {node.label}
                  </div>
                  {(node.summary || node.role) && (
                    <div className="haw-auto-node-sub">{node.summary || node.role}</div>
                  )}
                </button>
              ))}
            </div>

            <div className="haw-auto-zoom-bar">
              <button
                type="button"
                className="haw-icon-btn"
                title="Zoom out"
                aria-label="Zoom out workflow canvas"
                onClick={() => setZoom((z) => Math.max(0.55, Number((z - 0.1).toFixed(2))))}
              >
                <PhosphorIcon icon={MinusSignIcon} size={12} strokeWidth={1.8} color="currentColor" />
              </button>
              <span style={{ fontFamily: 'var(--font-mono)', fontSize: 10, color: 'var(--text-dim)', minWidth: 34, textAlign: 'center' }}>
                {Math.round(zoom * 100)}%
              </span>
              <button
                type="button"
                className="haw-icon-btn"
                title="Zoom in"
                aria-label="Zoom in workflow canvas"
                onClick={() => setZoom((z) => Math.min(1.5, Number((z + 0.1).toFixed(2))))}
              >
                <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.8} color="currentColor" />
              </button>
              <button
                type="button"
                className="haw-icon-btn"
                title="Reset view"
                aria-label="Reset workflow view"
                onClick={() => {
                  setZoom(1);
                  setPan({ x: 18, y: 24 });
                  setNodePositions({});
                }}
              >
                <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.8} color="currentColor" />
              </button>
            </div>
          </div>

          {inspectorSpec && (
            <aside className="haw-auto-inspector" aria-label="Node GenUI inspector">
              <GenUiWidget
                source={JSON.stringify(inspectorSpec)}
                closed={true}
                onAnswer={(promptText) => sendToAgent(promptText, task.name)}
              />
            </aside>
          )}
        </div>
      )}
    </div>
  );
}

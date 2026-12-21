import type { GenUiBlock, GenUiSpec } from '../../components/chat/GenUiRenderer';
import type { HarnessTaskSection } from '../../lib/api/harness';
import { formatScheduleLabel, type ScheduledTask } from '../../lib/api/scheduledTasks';
import { automationAgent } from './automationAgents';

export function extractSessionDigest(
  sections: HarnessTaskSection[],
  sessionId: string | null | undefined,
): LiveSessionDigest | null {
  if (!sessionId) return null;
  const sec = sections.find((s) => s.session_id === sessionId || s.thread_id === sessionId);
  if (!sec) return null;
  const tools: LiveTraceTool[] = [];
  for (const msg of sec.messages ?? []) {
    const parts = msg.parts as { tools?: Array<{ name?: string; status?: string }> } | undefined;
    for (const tool of parts?.tools ?? []) {
      if (tool?.name) {
        tools.push({ name: tool.name, status: tool.status ?? 'ok' });
      }
    }
  }
  return {
    sessionId: sec.session_id,
    status: sec.status,
    tools,
    summary: sec.summary,
    error: sec.error,
  };
}

export type AutomationNodeKind = 'trigger' | 'agent' | 'tool' | 'check' | 'output' | 'genui';
export type AutomationNodeStatus = 'idle' | 'queued' | 'running' | 'completed' | 'error';

export interface AutomationNode {
  id: string;
  label: string;
  kind: AutomationNodeKind;
  role?: string;
  summary?: string;
  status: AutomationNodeStatus;
  x: number;
  y: number;
  genui?: Record<string, unknown>;
}

export interface AutomationEdge {
  id: string;
  from: string;
  to: string;
  label?: string;
  active?: boolean;
}

export interface AutomationWorkflow {
  nodes: AutomationNode[];
  edges: AutomationEdge[];
  widget?: Record<string, unknown>;
}

export interface LiveTraceTool {
  name: string;
  status: string;
}

export interface LiveSessionDigest {
  sessionId: string;
  status: string;
  tools: LiveTraceTool[];
  summary?: string | null;
  error?: string | null;
}

export function mapTaskStatus(raw?: string | null): AutomationNodeStatus {
  const s = (raw ?? '').toLowerCase();
  if (s === 'running') return 'running';
  if (s === 'queued') return 'queued';
  if (s === 'completed' || s === 'done' || s === 'ok' || s === 'success') return 'completed';
  if (s === 'failed' || s === 'error') return 'error';
  return 'idle';
}

function mapToolStatus(raw: string): AutomationNodeStatus {
  const s = raw.toLowerCase();
  if (s === 'running' || s === 'pending') return 'running';
  if (s === 'ok' || s === 'success' || s === 'completed') return 'completed';
  if (s === 'error' || s === 'failed') return 'error';
  return 'idle';
}

/**
 * Cadence wording for schedule cards and report lines. Derived only from the
 * trigger fields already on the task — never invents a weekday or time.
 */
export function formatScheduleCadence(task: ScheduledTask): string {
  if (task.trigger === 'daily') {
    return `Every day · ${task.daily_time || '09:00'}`;
  }
  if (task.trigger === 'interval') {
    const mins = task.interval_minutes;
    if (mins === 1) return 'Every minute';
    if (mins < 60) return `Every ${mins} minutes`;
    if (mins === 60) return 'Every hour';
    if (mins < 1440) return mins % 60 === 0 ? `Every ${mins / 60} hours` : `Every ${mins} minutes`;
    if (mins === 1440) return 'Every day';
    return mins % 1440 === 0 ? `Every ${mins / 1440} days` : `Every ${mins} minutes`;
  }
  return formatScheduleLabel(task);
}

function formatRelativeFutureLabel(ms: number, now: number): string {
  const diff = ms - now;
  if (diff <= 0) return 'due now';
  const mins = Math.ceil(diff / 60_000);
  if (mins < 60) return `in ${mins}m`;
  const hrs = Math.floor(mins / 60);
  const rem = mins % 60;
  if (hrs < 24) return rem > 0 ? `in ${hrs}h ${rem}m` : `in ${hrs}h`;
  return `in ${Math.round(hrs / 24)}d`;
}

/**
 * Next-run line for a schedule card. Uses the stored `next_run_at_ms` when
 * present; for timed triggers without one it says the task runs on schedule
 * instead of inventing a time. Paused, manual, and chat-triggered tasks
 * return null (their state/cadence already says how they run).
 */
export function formatNextRunLabel(task: ScheduledTask, now: number = Date.now()): string | null {
  if (!task.enabled) return null;
  if (task.next_run_at_ms) {
    return `Next run ${formatRelativeFutureLabel(task.next_run_at_ms, now)}`;
  }
  if (task.trigger === 'interval' || task.trigger === 'daily') {
    return 'Runs on schedule';
  }
  return null;
}

function splitPromptClauses(prompt: string): string[] {
  const normalized = prompt.replace(/\r?\n+/g, '; ').trim();
  const rawParts = normalized
    .split(/(?:;|->|\bthen\b|\band then\b)/i)
    .map((p) => p.trim())
    .filter((p) => p.length > 3);
  if (rawParts.length >= 2) {
    return rawParts.slice(0, 4);
  }
  return [normalized || 'Execute background workflow prompt'];
}

function parseCustomWorkflow(
  task: ScheduledTask,
): { nodes: Partial<AutomationNode>[]; edges: Partial<AutomationEdge>[]; widget?: Record<string, unknown> } | null {
  if (!task.workflow_json) return null;
  try {
    const parsed = JSON.parse(task.workflow_json) as Record<string, unknown>;
    if (!parsed || typeof parsed !== 'object') return null;
    const nodes = Array.isArray(parsed.nodes) ? (parsed.nodes as Partial<AutomationNode>[]) : [];
    const edges = Array.isArray(parsed.edges) ? (parsed.edges as Partial<AutomationEdge>[]) : [];
    const widget =
      parsed.widget && typeof parsed.widget === 'object'
        ? (parsed.widget as Record<string, unknown>)
        : undefined;
    if (nodes.length === 0) return null;
    return { nodes, edges, widget };
  } catch {
    return null;
  }
}

/**
 * Build an interactive n8n-style node workflow graph from `task.workflow_json`
 * (if authored by the user or an agent) OR dynamically from the trigger,
 * prompt phases, and live execution trace so workflows never require rigid
 * manual boilerplate.
 */
export function buildAutomationWorkflow(
  task: ScheduledTask,
  liveTrace?: LiveSessionDigest | null,
): AutomationWorkflow {
  const overallStatus = liveTrace ? mapTaskStatus(liveTrace.status) : mapTaskStatus(task.last_status);
  const custom = parseCustomWorkflow(task);

  if (custom) {
    const nodes: AutomationNode[] = custom.nodes.map((n, idx) => {
      const id = n.id || `node-${idx + 1}`;
      const col = idx % 3;
      const row = Math.floor(idx / 3);
      return {
        id,
        label: n.label || `Step ${idx + 1}`,
        kind: (n.kind as AutomationNodeKind) || (idx === 0 ? 'trigger' : 'agent'),
        role: n.role,
        summary: n.summary,
        status: n.status ? mapTaskStatus(n.status) : idx === 0 ? (task.enabled ? 'completed' : 'idle') : overallStatus,
        x: typeof n.x === 'number' ? n.x : 48 + idx * 258,
        y: typeof n.y === 'number' ? n.y : (col % 2 === 1 ? 116 : 92) + row * 150,
        genui: n.genui,
      };
    });
    const edges: AutomationEdge[] = custom.edges.length
      ? custom.edges
          .filter((e) => e.from && e.to)
          .map((e, idx) => ({
            id: e.id || `edge-${idx}`,
            from: String(e.from),
            to: String(e.to),
            label: e.label,
            active: overallStatus === 'running',
          }))
      : nodes.slice(0, -1).map((n, idx) => ({
          id: `edge-${idx}`,
          from: n.id,
          to: nodes[idx + 1].id,
          active: overallStatus === 'running',
        }));
    return { nodes, edges, widget: custom.widget };
  }

  const nodes: AutomationNode[] = [];
  const edges: AutomationEdge[] = [];
  const owner = automationAgent(task.agent);

  nodes.push({
    id: 'trigger',
    label: formatScheduleLabel(task),
    kind: 'trigger',
    role: task.trigger === 'on_chat' ? 'Chat Event Trigger' : 'Background Trigger',
    summary: task.enabled
      ? task.trigger === 'on_chat' && task.chat_pattern
        ? `Matches prompts containing "${task.chat_pattern}"`
        : 'Enabled and monitoring'
      : 'Paused — click toggle above to resume',
    status: task.enabled ? 'completed' : 'idle',
    x: 42,
    y: 120,
  });

  if (liveTrace && liveTrace.tools.length > 0) {
    const recentTools = liveTrace.tools.slice(-4);
    recentTools.forEach((tool, idx) => {
      const id = `live-${idx + 1}`;
      nodes.push({
        id,
        label: tool.name,
        kind: 'tool',
        role: 'Live Agent Action',
        summary: `Execution step ${idx + 1} in session ${liveTrace.sessionId.slice(0, 8)}`,
        status: mapToolStatus(tool.status),
        x: 300 + idx * 246,
        y: idx % 2 === 0 ? 78 : 162,
      });
    });
    nodes.push({
      id: 'output',
      label: overallStatus === 'error' ? 'Failed' : overallStatus === 'running' ? 'In Progress' : 'Summary & Artifact',
      kind: 'output',
      role: 'Completion State',
      summary: liveTrace.error || liveTrace.summary || task.prompt,
      status: overallStatus,
      x: 300 + recentTools.length * 246,
      y: 120,
    });
  } else {
    const clauses = splitPromptClauses(task.prompt);
    clauses.forEach((clause, idx) => {
      const shortLabel = clause.length > 34 ? `${clause.slice(0, 33)}…` : clause;
      nodes.push({
        id: `agent-${idx + 1}`,
        label: clauses.length === 1 ? `${owner.label} Worker` : `Step ${idx + 1}: ${shortLabel}`,
        kind: idx === clauses.length - 1 && clauses.length > 1 ? 'check' : 'agent',
        role: `${owner.label} · ${task.worktree ? 'Isolated Worktree Run' : 'Project Workspace Run'}`,
        summary: clause,
        status: overallStatus,
        x: 306 + idx * 256,
        y: idx % 2 === 0 ? 120 : 190,
      });
    });
    nodes.push({
      id: 'output',
      label: overallStatus === 'error' ? 'Run Error' : 'Result & Thread',
      kind: 'output',
      role: 'Output State',
      summary: task.last_session_id
        ? `Last thread: ${task.last_session_id}`
        : 'Waiting for first execution',
      status: overallStatus === 'running' ? 'queued' : overallStatus,
      x: 306 + clauses.length * 256,
      y: 120,
    });
  }

  for (let i = 0; i < nodes.length - 1; i += 1) {
    const from = nodes[i];
    const to = nodes[i + 1];
    edges.push({
      id: `wire-${from.id}-${to.id}`,
      from: from.id,
      to: to.id,
      active: from.status === 'running' || to.status === 'running',
    });
  }

  return { nodes, edges };
}

export function calcBezierWire(from: AutomationNode, to: AutomationNode): string {
  const x1 = from.x + 210;
  const y1 = from.y + 42;
  const x2 = to.x;
  const y2 = to.y + 42;
  const dx = Math.max(48, Math.abs(x2 - x1) * 0.5);
  return `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
}

/**
 * Build a live Generative UI widget spec for any selected automation node (or
 * render the node's agent-defined custom `genui` widget if supplied).
 */
export function buildNodeGenUiSpec(
  task: ScheduledTask,
  node: AutomationNode,
  workflow: AutomationWorkflow,
): GenUiSpec {
  if (node.genui && Array.isArray(node.genui.blocks)) {
    const custom = node.genui;
    return {
      title: typeof custom.title === 'string' ? custom.title : node.label,
      subtitle: typeof custom.subtitle === 'string' ? custom.subtitle : node.role,
      badge: node.status,
      badgeTone:
        node.status === 'completed'
          ? 'ok'
          : node.status === 'error'
            ? 'err'
            : node.status === 'running'
              ? 'warn'
              : 'accent',
      vars: (custom.vars as GenUiSpec['vars']) ?? {},
      blocks: custom.blocks as GenUiBlock[],
    };
  }

  const tone =
    node.status === 'completed'
      ? 'ok'
      : node.status === 'error'
        ? 'err'
        : node.status === 'running'
          ? 'warn'
          : 'accent';

  const blocks: GenUiBlock[] = [
    {
      type: 'metrics',
      items: [
        { label: 'Node status', value: node.status, tone },
        { label: 'Workflow runs', value: String(task.run_count) },
        { label: 'Pipeline nodes', value: String(workflow.nodes.length) },
      ],
    },
    {
      type: 'document',
      heading: node.role ?? 'Workflow Node',
      meta: task.worktree ? 'Isolated worktree' : 'Direct workspace',
      sections: [
        {
          title: 'Configuration & Summary',
          body: node.summary || task.prompt,
        },
        ...(node.kind === 'trigger'
          ? [
              {
                title: 'Trigger rule',
                body:
                  task.trigger === 'on_chat'
                    ? `Fires when chat matches: ${task.chat_pattern || '(any message)'}`
                    : `Schedule: ${formatScheduleLabel(task)} (${task.enabled ? 'Enabled' : 'Paused'})`,
              },
            ]
          : []),
      ],
    },
    {
      type: 'actions',
      buttons: [
        {
          label: 'Ask Aleph to customize this node',
          primary: true,
          prompt: `Update the "${task.name}" automation (id: ${task.id}) around node "${node.label}" so it also handles: `,
        },
      ],
    },
  ];

  return {
    title: node.label,
    subtitle: `${task.name} · ${node.kind}`,
    badge: node.status,
    badgeTone: tone,
    vars: {},
    blocks,
  };
}

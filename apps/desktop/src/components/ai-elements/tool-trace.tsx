import { useEffect, useMemo, useState } from 'react';
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceLine,
} from '../../packages/ui/primitives/trace';
import ImageLightbox from '../../packages/ui/primitives/ImageLightbox';
import { InlineCitation } from './inline-citation';
import { agentBrowserScreenshotPreview } from '../../lib/api/browserAgent';
import { copyText } from '../chat/copy';
import GenUiWidget, { MAX_GENUI_SOURCE_CHARS, parseGenUiSpecDetailed } from '../../packages/markdown/GenUIRenderer';
import { salvageGenUiFence, splitGenUiFences } from '../../packages/markdown/GenUiFences';
import { useAgentRunStore } from '../../store/agentRunStore';
import {
  buildDelegateWorker,
  isCodeModeTool,
  isSwarmBatchTool,
  matchLiveRun,
  mergeSwarmBatchSnapshots,
  parseSwarmBatchOutput,
  resolveDelegateStatus,
  summarizeDelegation,
  summarizeSwarmCounts,
  swarmSnapshotToWorkers,
  unwrapToolOutput,
} from './delegation';

/**
 * One tool call as a single terminal-style line: a short verb, its target and
 * the arguments that matter, with no icon or card. The line still opens to the
 * complete input and output. This is the transcript's activity log, so twenty
 * calls read as twenty lines rather than twenty widgets.
 */
export interface ToolTraceItem {
  id?: string;
  sessionId?: string;
  name: string;
  status: string;
  input?: Record<string, unknown>;
  output?: string;
  startedAt?: number;
  endedAt?: number;
  subSteps?: string[];
  subModel?: string;
}

/** The screenshot path in a browser_screenshot tool result, if this is one. */
export function screenshotPath(tool: ToolTraceItem): string | null {
  if (tool.name !== 'browser_screenshot' && tool.name !== 'browser_agent_screenshot') {
    return null;
  }
  if (!tool.output) return null;
  return pathFromToolJson(tool.output);
}

function pathFromToolJson(raw: string): string | null {
  try {
    const parsed = JSON.parse(raw) as {
      path?: unknown;
      output?: unknown;
      ok?: unknown;
    };
    if (typeof parsed.path === 'string' && parsed.path.trim()) return parsed.path;
    if (typeof parsed.output === 'string' && parsed.output.trim()) {
      return pathFromToolJson(parsed.output);
    }
  } catch {
    /* Some providers wrap the JSON in prose. */
  }
  const match = raw.match(/"path"\s*:\s*"((?:[^"\\]|\\.)+)"/);
  if (!match) return null;
  try {
    return JSON.parse(`"${match[1]}"`) as string;
  } catch {
    return match[1];
  }
}

/** Large tool results are wrapped as `{ok, original_chars, output}` by the
 * router. Unwrap the inner text for display and for the screenshot path. */
export function toolOutputText(raw: string): string {
  return unwrapToolOutput(raw);
}

function ScreenshotPreview({ path }: { path: string }) {
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [viewer, setViewer] = useState(false);
  useEffect(() => {
    let alive = true;
    setSrc(null);
    setFailed(false);
    agentBrowserScreenshotPreview(path)
      .then((value) => {
        if (alive) setSrc(value);
      })
      .catch(() => {
        if (alive) setFailed(true);
      });
    return () => {
      alive = false;
    };
  }, [path]);

  if (failed) {
    return (
      <div className="haru-tool-screenshot is-missing" title={path}>
        Screenshot saved locally, preview unavailable.
      </div>
    );
  }
  if (!src) {
    return <div className="haru-tool-screenshot is-loading">Loading screenshot…</div>;
  }
  return (
    <figure className="haru-tool-screenshot">
      <img
        src={src}
        alt="Browser screenshot"
        loading="lazy"
        role="button"
        tabIndex={0}
        title="Open full screen"
        onClick={() => setViewer(true)}
        onKeyDown={(event) => {
          if (event.key === 'Enter' || event.key === ' ') {
            event.preventDefault();
            setViewer(true);
          }
        }}
      />
      <figcaption>{path.split(/[/\\]/).pop()}</figcaption>
      {viewer && (
        <ImageLightbox src={src} alt="Browser screenshot" onClose={() => setViewer(false)} />
      )}
    </figure>
  );
}

/**
 * The one status vocabulary for a tool row: both the row itself and the
 * run summary read this, so a `failed` call can never look green in the
 * collapsed burst while it looks red when expanded.
 */
export function toolDisplayStatus(tool: Pick<ToolTraceItem, 'status' | 'output'>): 'running' | 'ok' | 'error' {
  const status = tool.status;
  if (status === 'running' || status === 'started') return 'running';
  if (status === 'error' || status === 'failed') return 'error';
  if (typeof tool.output === 'string' && tool.output.startsWith('Tool error:')) return 'error';
  return 'ok';
}

export function ToolTrace({ tool, onFindFile, onOpenFile }: {
  tool: ToolTraceItem;
  onFindFile?: (path: string) => void;
  onOpenFile?: (path: string, line?: number) => void;
}) {
  const [copyResult, setCopyResult] = useState<{ output: string; copied: boolean }>();
  const input = tool.input ?? {};
  const status = toolDisplayStatus(tool);
  const running = status === 'running';
  const failed = status === 'error';
  const fileRead = ['view_file', 'read_file', 'view_file_range', 'read_lines', 'batch_read'].includes(tool.name);
  const captured = toolOutputText(tool.output ?? '');
  const output = fileRead && !failed ? captured : sanitizeOutput(captured);
  // An error is never folded into a one-liner without its reason: the first
  // readable line stays visible under the row even if the details are closed.
  const errorReason = failed
    ? (output.split('\n').map((line) => line.trim()).find(Boolean) ?? 'Tool failed.').slice(0, 280)
    : '';
  const path = text(input, PATH_KEYS);
  const requestedLine = input.start_line ?? input.offset;
  const line = typeof requestedLine === 'number' && Number.isSafeInteger(requestedLine) && requestedLine > 0
    ? requestedLine
    : undefined;
  const presentation = describeTool(tool.name, input);
  const url = presentation.url ?? (presentation.kind === 'web' ? firstUrlFromOutput(output) : null) ?? null;
  const shotPath = screenshotPath(tool);
  const batchSource = isSwarmBatchTool(tool.name) || isCodeModeTool(tool.name);
  const batchSnapshots = batchSource ? parseSwarmBatchOutput(tool.output) : [];
  const batchMerged = batchSnapshots.length > 0 ? mergeSwarmBatchSnapshots(batchSnapshots) : null;
  const delegateWorker =
    presentation.kind === 'delegate' && !batchSource ? buildDelegateWorker(tool) : undefined;
  // A delegated task returns a tool result immediately, while the worker keeps
  // running in the background. Match the transcript row to that live run so
  // the row shows what the worker is doing right now.
  const liveRun = useAgentRunStore((state) =>
    delegateWorker ? matchLiveRun(delegateWorker, tool, state.runs) : undefined,
  );
  // A tool may return generated UI (the diagram tool returns an Excalidraw
  // block). Tool output is plain text, so those fences render as widgets under
  // the row instead of staying a wall of JSON in the collapsed details. The
  // scan keeps the renderer's own payload cap instead of the transcript's
  // shorter display cap, so a large diagram still has its closing fence.
  const genUiText = useMemo(
    () => (fileRead && !failed ? captured : sanitizeOutput(captured, MAX_GENUI_SOURCE_CHARS)),
    [captured, failed, fileRead],
  );
  const genUiFences = useMemo(
    () =>
      splitGenUiFences(genUiText)
        .filter((segment) => segment.kind === 'genui')
        .map((segment) => {
          const source = segment.value;
          const parsed = parseGenUiSpecDetailed(source);
          // A parsed payload with nothing renderable still explains itself in
          // one line; only invalid (clipped) JSON is worth salvaging.
          return { source, keep: parsed.spec !== null || parsed.fallback === 'note' };
        }),
    [genUiText],
  );
  const genUiSources = useMemo(
    () => genUiFences.filter((fence) => fence.keep).map((fence) => fence.source),
    [genUiFences],
  );
  // Persisted results are clipped at 16k, so a big diagram can lose its
  // closing fence. Keep the artifact reference readable instead of the JSON.
  const salvagedFence = useMemo(() => {
    if (genUiSources.length > 0) return null;
    const broken = genUiFences.find((fence) => !fence.keep);
    if (broken) {
      const fromFence = salvageGenUiFence(`\`\`\`genui\n${broken.source}`);
      if (fromFence) return fromFence;
    }
    return salvageGenUiFence(genUiText);
  }, [genUiFences, genUiSources.length, genUiText]);

  const details = (
    <div className="haru-tool-details">
      {fileRead && !failed ? (
        <div className="haru-tool-detail-row haru-tool-read-details">
          <span>{output ? 'Captured file output' : running ? 'Reading files' : 'No file output captured'}</span>
          {path && <code>{path}</code>}
          {output && <button type="button" onClick={async () => {
            setCopyResult({ output, copied: await copyText(output) });
          }}>{copyResult?.output === output ? copyResult.copied ? 'Copied' : 'Copy failed' : 'Copy excerpt'}</button>}
          {path && onFindFile && <button type="button" onClick={() => onFindFile(path)}>Find in graph</button>}
          {path && onOpenFile && <button type="button" onClick={() => onOpenFile(path, line)}>Open in editor</button>}
        </div>
      ) : (
        <>
          <div className="haru-tool-detail-row"><span>Tool</span><code>{tool.name}</code></div>
          {Object.keys(input).length > 0 && <pre className="haru-tool-input">{formatInput(input)}</pre>}
        </>
      )}
      {output && genUiSources.length === 0 && !salvagedFence && (
        <pre className="haru-terminal-output">{output}</pre>
      )}
      {url && (
        <div className="haru-tool-source">
          <InlineCitation url={url} />
        </div>
      )}
    </div>
  );

  if (batchMerged) {
    const workers = swarmSnapshotToWorkers(batchMerged, tool.name);
    const batchSummary =
      workers.length > 0
        ? summarizeDelegation(workers.map((worker) => resolveDelegateStatus(worker).status))
        : summarizeSwarmCounts(
            batchMerged.counts ?? { total: 0, queued: 0, running: 0, done: 0, failed: 0, cancelled: 0 },
          );
    const batchActive =
      batchSummary.running > 0 || batchSummary.paused > 0 || batchSummary.queued > 0;
    const totalLabel = `${batchSummary.total} ${batchSummary.total === 1 ? 'worker' : 'workers'}`;
    return (
      <Trace className="haru-tool-trace haru-delegation-group">
        <TraceCollapsible>
          <TraceCollapsibleTrigger
            className="haru-tool-trigger haru-delegation-trigger"
            aria-label={`${batchSummary.verb}${batchSummary.isSwarm ? ' Swarm' : ''} ${totalLabel}, ${batchSummary.meta}`}
            title={presentation.title}
          >
            <TraceLine status={batchSummary.failed > 0 ? 'error' : batchActive ? 'running' : undefined}>
              <span className={`haru-tool-verb${batchActive ? ' haru-shimmer' : ''}`}>
                {batchSummary.verb}
              </span>
              {batchSummary.isSwarm && <span className="haru-delegation-swarm">Swarm</span>}
              <span className="haru-tool-target">{totalLabel}</span>
              <span
                className="haru-delegation-state"
                data-failed={batchSummary.failed > 0 || undefined}
              >
                {batchSummary.meta}
              </span>
            </TraceLine>
          </TraceCollapsibleTrigger>
          <TraceCollapsibleContent>{details}</TraceCollapsibleContent>
        </TraceCollapsible>
      </Trace>
    );
  }

  if (presentation.kind === 'delegate' && delegateWorker) {
    const statusInfo = resolveDelegateStatus(delegateWorker, liveRun);
    const active =
      statusInfo.status === 'running' || statusInfo.status === 'dispatched' || statusInfo.status === 'paused';
    const steps = Array.from(
      new Set(
        [
          ...(tool.subSteps ?? []),
          ...(liveRun?.currentTool ? [liveRun.currentTool] : []),
          ...(liveRun?.currentFile ? [liveRun.currentFile.split(/[\\/]/).pop() || ''] : []),
          ...(liveRun ? [`${liveRun.turnsUsed} turn${liveRun.turnsUsed === 1 ? '' : 's'}`] : []),
        ].filter(Boolean),
      ),
    );

    return (
      <Trace className="haru-tool-trace haru-delegate-row">
        <TraceCollapsible>
          <TraceCollapsibleTrigger className="haru-tool-trigger" title={presentation.title}>
            <TraceLine status={statusInfo.status === 'failed' ? 'error' : active ? 'running' : undefined}>
              <span className={`haru-tool-verb${active ? ' haru-shimmer' : ''}`}>
                {active ? 'Delegating' : 'Delegated'}
              </span>
              <span className="haru-tool-target" title={delegateWorker.goal}>{delegateWorker.goal}</span>
              <span className="haru-delegation-role">{liveRun?.kind || delegateWorker.role}</span>
              {delegateWorker.model && <span className="haru-tool-params">{delegateWorker.model}</span>}
              <span
                className="haru-delegation-state"
                data-failed={statusInfo.status === 'failed' || undefined}
              >
                {statusInfo.label}
              </span>
            </TraceLine>
          </TraceCollapsibleTrigger>
          <TraceCollapsibleContent>
            {details}
            {steps.length > 0 && (
              <div className="haru-delegate-steps">
                {steps.slice(-4).map((step, i) => (
                  <span key={`${step}-${i}`} className="haru-delegate-step-chip">{step}</span>
                ))}
              </div>
            )}
          </TraceCollapsibleContent>
        </TraceCollapsible>
      </Trace>
    );
  }

  return (
    <Trace className="haru-tool-trace">
      <TraceCollapsible>
        <TraceCollapsibleTrigger className="haru-tool-trigger" title={presentation.title}>
          <TraceLine status={status === 'running' ? 'running' : status === 'error' ? 'error' : undefined}>
            <span className="haru-tool-verb">{presentation.verb}</span>
            {presentation.target && (
              <span
                className={`haru-tool-target${status === 'running' ? ' haru-shimmer' : ''}`}
                title={presentation.target}
              >
                {presentation.target}
              </span>
            )}
            {presentation.params && (
              <span className="haru-tool-params" title={presentation.params}>
                {presentation.params}
              </span>
            )}
            {failed && <span className="haru-tool-failed-badge">Failed</span>}
          </TraceLine>
        </TraceCollapsibleTrigger>
        {errorReason && <div className="haru-tool-error-reason">{errorReason}</div>}
        <TraceCollapsibleContent>{details}</TraceCollapsibleContent>
      </TraceCollapsible>
      {shotPath && <ScreenshotPreview path={shotPath} />}
      {genUiSources.map((source, index) => (
        <GenUiWidget key={`genui-${index}`} source={source} closed />
      ))}
      {salvagedFence && (
        <div className="haru-tool-diagram-note" role="note">
          <span>
            Diagram{salvagedFence.title ? ` “${salvagedFence.title}”` : ''} saved as artifact
            {salvagedFence.artifactId ? ` ${salvagedFence.artifactId}` : ''} · open it in Artifacts.
          </span>
        </div>
      )}
    </Trace>
  );
}

interface ToolPresentation {
  kind: 'terminal' | 'read' | 'search' | 'edit' | 'web' | 'memory' | 'delegate' | 'skill' | 'generic';
  verb: string;
  target: string;
  params: string;
  title: string;
  url?: string | null;
}

const PATH_KEYS = ['path', 'file', 'file_path', 'target_file', 'relative_path'];
const QUERY_KEYS = ['query', 'pattern', 'search', 'q', 'glob'];
const COMMAND_KEYS = ['command', 'cmd', 'script', 'shell_command', 'command_line'];
const URL_KEYS = ['url', 'href', 'target_url'];

const BROWSER_VERBS: Record<string, string> = {
  browser_open: 'Opened',
  browser_tabs: 'Tabs',
  browser_snapshot: 'Snapshot',
  browser_screenshot: 'Captured',
  browser_click: 'Clicked',
  browser_type: 'Typed',
  browser_press: 'Pressed',
  browser_hover: 'Hovered',
  browser_select: 'Selected',
  browser_check: 'Checked',
  browser_scroll: 'Scrolled',
  browser_evaluate: 'Evaluated',
  browser_wait: 'Waited',
  browser_find: 'Found',
  browser_console: 'Console',
  browser_network: 'Network',
  browser_upload: 'Uploaded',
  browser_dialog: 'Dialog',
  browser_pick: 'Picked',
  browser_close: 'Closed',
};

export function isShellTool(name: string): boolean {
  const lower = name.toLowerCase();
  return lower === 'bash' || lower === 'shell' || lower === 'terminal' ||
    lower.endsWith('_terminal') || lower.endsWith('_command') || COMMAND_KEYS.includes(lower);
}

function describeTool(name: string, input: Record<string, unknown>): ToolPresentation {
  const lower = name.toLowerCase();
  const path = text(input, PATH_KEYS);
  const query = text(input, QUERY_KEYS);
  const command = text(input, COMMAND_KEYS);
  const url = text(input, URL_KEYS);
  const prompt = text(input, ['prompt', 'task', 'description', 'objective']);
  const base = path ? baseName(path) : '';
  const shortPath = path ? shortenPath(path) : '';

  const make = (
    kind: ToolPresentation['kind'],
    verb: string,
    target: string,
    params = '',
    cite = url || null,
  ): ToolPresentation => ({
    kind,
    verb,
    target,
    params,
    title: [verb, target, params].filter(Boolean).join(' '),
    url: cite,
  });

  if (lower === 'diagram') {
    const op = typeof input.op === 'string' ? input.op : 'create';
    const subject = text(input, ['title', 'database', 'artifact_id', 'id']) ?? 'diagram';
    const verb =
      op === 'list' ? 'Listed'
        : op === 'get' ? 'Read'
          : op === 'introspect' ? 'Scanned'
            : op === 'update' ? 'Redrew'
              : op === 'database' ? 'Mapped' : 'Drew';
    return make('generic', verb, truncate(subject, 72), op);
  }

  if (isShellTool(lower)) {
    return make(
      'terminal',
      'Shell',
      truncate(command || name, 88),
      pickParams(input, ['cwd', 'dir', 'timeout', 'timeout_secs', 'background']),
    );
  }

  if (lower.includes('grep')) {
    const params = shortPath && query
      ? `pattern=${truncate(query, 78)}`
      : pickParams(input, ['glob', 'case_sensitive', 'include', 'exclude', 'path']);
    return make('search', 'Grep', shortPath || (query ? `“${truncate(query, 64)}”` : 'project'), params);
  }

  if (lower.includes('search') && !lower.includes('memory')) {
    return make(
      'search',
      'Searched',
      query ? `“${truncate(query, 64)}”` : 'the project',
      pickParams(input, ['path', 'dir', 'glob', 'limit', 'include', 'exclude']),
    );
  }

  if (lower.startsWith('browser_') || lower.includes('browse') || lower.includes('fetch')) {
    const verb = BROWSER_VERBS[lower] ?? (lower.includes('fetch') ? 'Fetch' : lower.includes('search') ? 'Searched' : 'Browsed');
    const target = url
      ? displayUrl(url)
      : text(input, ['selector', 'text', 'query', 'key', 'tab_id']) || shortPath || 'page';
    return make(
      'web',
      verb,
      truncate(target, 78),
      compactParams(input, new Set([...URL_KEYS, 'selector', 'text', 'query', 'key', 'tab_id', 'timeout_ms'])),
    );
  }

  if (lower.includes('memory') || lower.includes('remember') || lower.includes('recall')) {
    const verb = lower.includes('save') || lower.includes('note') || lower.includes('remember') ? 'Remembered' : 'Recalled';
    return make('memory', verb, query ? `“${truncate(query, 64)}”` : base || shortPath || 'memory');
  }

  if (lower === 'skill') {
    const skillName = text(input, ['name', 'skill', 'skill_name']);
    return make('skill', 'Loaded skill', skillName || 'procedure', '');
  }

  if (lower === 'check_diagnostics') {
    return make('read', 'Checked diagnostics', base || shortPath || 'checkout', '');
  }

  if (lower.startsWith('lsp_')) {
    const verb =
      lower === 'lsp_definition'
        ? 'Definition'
        : lower === 'lsp_references'
          ? 'References'
          : lower === 'lsp_hover'
            ? 'Hovered'
            : 'Symbols';
    const position = typeof input.line === 'number' ? `:${input.line}` : '';
    const target = base || shortPath || 'symbol';
    return make('read', verb, `${target}${position}`, pickParams(input, ['line', 'character']));
  }

  if (lower === 'swarm_batch' || lower === 'haru.swarm') {
    const op = text(input, ['op']) || (Array.isArray(input.items) ? 'submit' : 'batch');
    const key = text(input, ['key']);
    return make('delegate', 'Swarm', key || op, pickParams(input, ['concurrency', 'max_retries', 'item', 'limit']));
  }

  if (lower.includes('delegate') || lower.includes('swarm') || lower.includes('sub_agent') || lower.includes('subagent')) {
    return make('delegate', 'Delegated', prompt ? truncate(prompt, 66) : name);
  }

  if (
    lower.includes('write') ||
    lower.includes('edit') ||
    lower.includes('patch') ||
    lower.includes('create') ||
    lower.includes('apply')
  ) {
    const verb = lower.includes('patch')
      ? 'Patched'
      : lower.includes('create')
        ? 'Created'
        : lower.includes('write')
          ? 'Wrote'
          : 'Edited';
    return make(
      'edit',
      verb,
      base || shortPath || name,
      pickParams(input, ['replace_all', 'start_line', 'end_line', 'line']),
    );
  }

  if (lower.includes('read') || lower.includes('view') || lower.includes('file') || lower.includes('open') || path) {
    const range = pickParams(input, ['offset', 'limit', 'start_line', 'end_line', 'line', 'range']);
    const paths = lower === 'batch_read' ? input.files : input.paths;
    const count = Array.isArray(paths) ? paths.length : 0;
    return make(
      'read',
      'Read',
      base || shortPath || (count > 0 ? `${Math.min(count, lower === 'batch_read' ? 6 : count)} files` : name),
      range,
    );
  }

  return make(
    'generic',
    titleCase(name.replace(/[_-]+/g, ' ')),
    base || shortPath || (query ? `“${truncate(query, 56)}”` : command ? truncate(command, 64) : url ? displayUrl(url) : ''),
    compactParams(input, new Set([...PATH_KEYS, ...QUERY_KEYS, ...COMMAND_KEYS, ...URL_KEYS])),
  );
}

function text(input: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const value = input[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
    if (typeof value === 'number') return String(value);
  }
  return '';
}

function pickParams(input: Record<string, unknown>, keys: string[]): string {
  const parts: string[] = [];
  for (const key of keys) {
    const value = input[key];
    if (value === undefined || value === null || value === '') continue;
    if (typeof value === 'object') continue;
    parts.push(`${key}=${truncate(String(value), 40)}`);
  }
  return parts.join(' ');
}

function compactParams(input: Record<string, unknown>, skip: Set<string> = new Set()): string {
  const parts: string[] = [];
  for (const [key, value] of Object.entries(input)) {
    if (skip.has(key)) continue;
    if (value === undefined || value === null || value === '') continue;
    if (typeof value === 'object') {
      if (Array.isArray(value) && value.length > 0 && value.every((entry) => typeof entry !== 'object')) {
        parts.push(`${key}=${truncate(value.join(','), 40)}`);
      }
      continue;
    }
    parts.push(`${key}=${truncate(String(value), 40)}`);
    if (parts.length >= 3) break;
  }
  return parts.join(' ');
}

function baseName(path: string): string {
  const parts = path.split(/[/\\]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

function shortenPath(path: string): string {
  const parts = path.split(/[/\\]/).filter(Boolean);
  if (parts.length <= 2) return path;
  return `…/${parts.slice(-2).join('/')}`;
}

function displayUrl(raw: string): string {
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return truncate(raw, 48);
    const path = parsed.pathname === '/' ? '' : parsed.pathname;
    return `${parsed.hostname.replace(/^www\./i, '')}${path}`;
  } catch {
    return truncate(raw, 48);
  }
}

function firstUrlFromOutput(output: string): string | null {
  const match = output.match(/https?:\/\/[^\s"'<>)\]]+/i);
  return match ? match[0].replace(/[.,;:]+$/, '') : null;
}

const MAX_INPUT_VALUE = 4_000;
const MAX_INPUT_TEXT = 8_000;

function renderInputValue(value: unknown): string {
  if (typeof value === 'string') return value.slice(0, MAX_INPUT_VALUE);
  try {
    const json = JSON.stringify(value, null, 2);
    return (json ?? String(value)).slice(0, MAX_INPUT_VALUE);
  } catch {
    // Circular or otherwise unserialisable tool arguments must not crash the
    // transcript row.
    return '[unreadable value]';
  }
}

function formatInput(input: Record<string, unknown>): string {
  const lines: string[] = [];
  for (const [key, value] of Object.entries(input)) {
    lines.push(`${key}: ${renderInputValue(value)}`);
  }
  const text = lines.join('\n');
  return text.length > MAX_INPUT_TEXT
    ? `${text.slice(0, MAX_INPUT_TEXT)}\n… input truncated`
    : text;
}

function sanitizeOutput(output: string, maxChars = 32_000): string {
  const ansi = new RegExp(`${String.fromCharCode(27)}\\[[0-?]*[ -/]*[@-~]`, 'g');
  const clean = output
    .replace(ansi, '')
    .replace(/\r\n/g, '\n')
    .replace(/\r/g, '\n')
    .replace(/[ \t]+$/gm, '')
    .trim();
  if (clean.length <= maxChars) return clean;
  return `${clean.slice(0, maxChars)}\n… output truncated (${clean.length.toLocaleString()} chars)`;
}

function titleCase(value: string): string {
  const clean = value.trim();
  if (!clean) return 'Used';
  return clean.charAt(0).toUpperCase() + clean.slice(1);
}

function truncate(value: string, max: number): string {
  const oneLine = value.replace(/\s+/g, ' ').trim();
  return oneLine.length > max ? `${oneLine.slice(0, max - 1)}…` : oneLine;
}

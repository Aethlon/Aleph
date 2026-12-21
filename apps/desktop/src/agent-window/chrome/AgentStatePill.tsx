import AgentBot, { type AgentBotState } from '../../components/agentic/AgentBot';
import type { RunRecovery } from '../canvas/RunStatus';

/**
 * Plain-language verbs for the tools that show up in the transcript. Raw tool
 * ids (`run_command`, `view_file`) are useful in a trace but read like machine
 * noise in a status line, so the pill translates the common ones and falls
 * back to the tool name for anything new.
 */
const TOOL_PHRASES: Record<string, string> = {
  run_command: 'running a command',
  run_background: 'running a command',
  view_file: 'reading a file',
  view_file_range: 'reading a file',
  batch_read: 'reading files',
  write_to_file: 'writing a file',
  apply_patch: 'editing files',
  patch: 'editing files',
  edit_file: 'editing files',
  search: 'searching the codebase',
  grep: 'searching the codebase',
  glob: 'searching the codebase',
  search_code: 'searching the codebase',
  search_web: 'searching the web',
  web_search: 'searching the web',
  agent_web_search: 'searching the web',
  web_fetch: 'reading a page',
  read_file: 'reading a file',
  list_directory: 'listing files',
  delegate: 'delegating work',
  delegate_task: 'delegating work',
  worker_done: 'collecting a sub-agent result',
};

const RECOVERY_LABELS: Record<RunRecovery['kind'], string> = {
  provider: 'Retrying the model request',
  waiting: 'Waiting for the model',
  streaming: 'Receiving the model response',
  stall: 'The provider stopped sending data; retrying',
  context: 'Reducing context for the next attempt',
  checking: 'Checking changes',
  repair: 'Fixing failed checks',
  goal: 'Checking the thread goal',
  loop: 'Trying a different approach',
};

function describeTool(tool: string): string {
  const key = tool.trim().toLowerCase();
  const known = TOOL_PHRASES[key];
  if (known) return known;
  if (key.startsWith('browser_')) return 'using the browser';
  if (key.startsWith('lsp_')) return 'checking the code';
  if (key.startsWith('swarm_') || key.startsWith('delegate')) return 'orchestrating sub-agents';
  if (key.startsWith('vanta')) return 'consulting Vanta';
  if (key.startsWith('memory') || key.startsWith('save_memory')) return 'recalling memory';
  if (key.startsWith('git_')) return 'looking at git';
  return `using ${key.replace(/[_-]+/g, ' ')}`;
}

/**
 * The foreground agent's current status, including recovery and stalls.
 */
export default function AgentStatePill({
  running,
  starting,
  pendingPlan,
  thinking,
  tool,
  recovery = null,
  stalled = false,
  showMascot = true,
}: {
  running: boolean;
  starting: boolean;
  pendingPlan: boolean;
  thinking: boolean;
  tool?: string | null;
  recovery?: RunRecovery | null;
  stalled?: boolean;
  showMascot?: boolean;
}) {
  if (!running && !starting && !pendingPlan) return null;

  // A plan gate keeps the session marked running while it waits for the user,
  // so the gate wins over every other state in the label.
  const waiting = pendingPlan;
  const softPhase = recovery?.kind === 'waiting' || recovery?.kind === 'streaming';
  const attention = stalled || (Boolean(recovery) && !softPhase) || waiting;
  const label = stalled
    ? 'No update in a while'
    : recovery
      ? RECOVERY_LABELS[recovery.kind]
      : starting
        ? 'Agent is starting'
        : waiting
          ? 'Agent is waiting for you'
          : tool
            ? `Agent is ${describeTool(tool)}`
            : thinking
              ? 'Agent is thinking'
              : 'Agent is working';

  const botState: AgentBotState = stalled
    ? 'failed'
    : recovery && !softPhase
      ? 'blocked'
      : waiting
        ? 'blocked'
        : starting || (thinking && !tool)
          ? 'thinking'
          : 'working';

  return (
    <div
      className={`haw-agent-state-pill${attention ? ' is-waiting' : ''}`}
      role="status"
      aria-live="polite"
    >
      {showMascot && <span className="haw-agent-state-visual" aria-hidden="true">
        <AgentBot state={botState} size="sm" />
      </span>}
      <span className="haw-agent-state-label">{label}</span>
      {recovery?.attempt !== undefined && recovery.maxAttempts !== undefined && (
        <span className="haw-agent-state-meta">
          Attempt {recovery.attempt} of {recovery.maxAttempts}
        </span>
      )}
    </div>
  );
}

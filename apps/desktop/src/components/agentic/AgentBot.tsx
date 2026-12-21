import { motion, useReducedMotion } from 'framer-motion';
import './agent-bot.css';

export type AgentBotState = 'idle' | 'thinking' | 'working' | 'success' | 'blocked' | 'failed';

const bots = {
  vanta: { name: 'Vanta', role: 'Lead agent' },
  pip: { name: 'Pip', role: 'Code explorer' },
  byte: { name: 'Byte', role: 'Developer' },
  mochi: { name: 'Mochi', role: 'UI designer' },
  patch: { name: 'Patch', role: 'Debugger' },
  sentry: { name: 'Sentry', role: 'Security' },
  orbit: { name: 'Orbit', role: 'Researcher' },
  rune: { name: 'Rune', role: 'Architect' },
  echo: { name: 'Echo', role: 'Documentation' },
  tick: { name: 'Tick', role: 'Testing' },
  flux: { name: 'Flux', role: 'Optimization' },
  dock: { name: 'Dock', role: 'DevOps' },
} as const;

type AgentBotId = keyof typeof bots;

const roleBots = new Map<string, AgentBotId>([
  ['read', 'pip'], ['explore', 'pip'], ['code-review', 'pip'], ['pr-review', 'pip'], ['pr-reviewer', 'pip'],
  ['edit', 'byte'], ['create', 'byte'], ['developer', 'byte'], ['design', 'mochi'], ['ui-designer', 'mochi'],
  ['bug', 'patch'], ['bug-hunter', 'patch'], ['debug', 'patch'], ['security', 'sentry'],
  ['research', 'orbit'], ['knowledge', 'orbit'], ['plan', 'rune'], ['architecture', 'rune'],
  ['docs', 'echo'], ['documentation', 'echo'], ['verify', 'tick'], ['test', 'tick'], ['testing', 'tick'],
  ['optimize', 'flux'], ['optimization', 'flux'], ['devops', 'dock'],
]);

export function agentBotFor(kind?: string) {
  const role = kind?.trim().toLowerCase().replace(/[\s_]+/g, '-') ?? '';
  const id = Object.prototype.hasOwnProperty.call(bots, role) ? role as AgentBotId : roleBots.get(role) ?? (kind ? 'byte' : 'vanta');
  return { id, ...bots[id] };
}

export function agentBotRunState(status: string): AgentBotState {
  switch (status) {
    case 'pending': case 'queued': return 'idle';
    case 'retrying': case 'blocked': case 'paused': return 'blocked';
    case 'completed': case 'done': case 'ok': case 'success': return 'success';
    // A run the person stopped is not a failed run: the face goes calm
    // instead of showing the failure state.
    case 'cancelled': case 'canceled': case 'stopped': case 'aborted': return 'idle';
    case 'failed': case 'error': return 'failed';
    default: return 'working';
  }
}

export default function AgentBot({ kind, state = 'idle', size = 'xs' }: {
  kind?: string;
  state?: AgentBotState;
  size?: 'xs' | 'sm';
}) {
  const bot = agentBotFor(kind);
  const reducedMotion = useReducedMotion();
  return (
    <span className="haru-agent-bot" data-bot={bot.id} data-state={state} data-size={size} aria-hidden="true">
      <motion.span
        className="haru-agent-bot-body"
        animate={reducedMotion ? undefined : { y: state === 'working' ? [0, -2, 0] : 0 }}
        transition={state === 'working' && !reducedMotion ? { duration: 1.2, repeat: Infinity } : { duration: 0.16 }}
      >
        <span className="haru-agent-bot-shell" />
        <span className="haru-agent-bot-visor">
          <motion.span className="haru-agent-bot-eyes"
            animate={reducedMotion ? undefined : { x: state === 'thinking' ? [-1, 1, -1] : 0 }}
            transition={state === 'thinking' && !reducedMotion ? { duration: 1.2, repeat: Infinity } : { duration: 0.16 }}
          />
        </span>
        <span className="haru-agent-bot-mark" />
      </motion.span>
    </span>
  );
}

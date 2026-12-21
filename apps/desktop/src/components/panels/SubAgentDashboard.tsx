import { useEffect, useState } from 'react';
import { onSubAgentProgress } from '../../lib/agent/subagent/orchestrator';
import type { SubAgentProgress } from '../../lib/agent/subagent/types';
import { Loader } from '../../packages/motion';

interface SubAgentDashboardProps {
  maxHeight?: string;
}

export function SubAgentDashboard({ maxHeight = '300px' }: SubAgentDashboardProps) {
  const [agents, setAgents] = useState<Map<string, SubAgentProgress>>(new Map());

  useEffect(() => {
    const unsub = onSubAgentProgress((progress: SubAgentProgress) => {
      setAgents((prev) => {
        const next = new Map(prev);
        if (progress.status === 'completed' || progress.status === 'failed') {
          next.set(progress.taskId, progress);
        } else {
          next.set(progress.taskId, progress);
        }
        return next;
      });
    });
    return unsub;
  }, []);

  const agentList = Array.from(agents.values()).sort((a, b) => b.timeMs - a.timeMs);
  const running = agentList.filter((a) => a.status === 'running').length;
  const completed = agentList.filter((a) => a.status === 'completed').length;
  const failed = agentList.filter((a) => a.status === 'failed').length;

  return (
    <div className="subagent-dashboard" style={{ maxHeight }}>
      <div className="subagent-dashboard-header">
        <h3>Sub-Agents</h3>
        <div className="subagent-stats">
          <span className="subagent-stat running">{running} running</span>
          <span className="subagent-stat completed">{completed} done</span>
          {failed > 0 && <span className="subagent-stat failed">{failed} failed</span>}
        </div>
      </div>
      <div className="subagent-grid">
        {agentList.length === 0 && (
          <div className="subagent-empty">No sub-agents spawned yet</div>
        )}
        {agentList.map((agent) => (
          <SubAgentCard key={agent.taskId} agent={agent} />
        ))}
      </div>
    </div>
  );
}

function SubAgentCard({ agent }: { agent: SubAgentProgress }) {
  const [expanded, setExpanded] = useState(false);
  const elapsed = agent.timeMs > 0 ? `${(agent.timeMs / 1000).toFixed(1)}s` : '—';

  return (
    <div
      className={`subagent-card subagent-${agent.status} ${expanded ? 'expanded' : ''}`}
      onClick={() => setExpanded((p) => !p)}
    >
      <div className="subagent-card-header">
        <span className={`subagent-status-dot subagent-dot-${agent.status}`} />
        <span className="subagent-kind-badge">{agent.kind}</span>
        <span className="subagent-card-title">{agent.description.slice(0, 50)}</span>
        {agent.status === 'running' && <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--accent)' }} />}
      </div>
      <div className="subagent-card-meta">
        <span>Turns: {agent.turnsUsed}</span>
        <span>Time: {elapsed}</span>
      </div>
      {expanded && agent.error && (
        <pre className="subagent-error">{agent.error}</pre>
      )}
      {expanded && agent.currentTool && (
        <div className="subagent-current-tool">Tool: {agent.currentTool}</div>
      )}
      <div className="subagent-progress-bar">
        <div
          className={`subagent-progress-fill subagent-fill-${agent.status}`}
          style={{ width: `${Math.min(agent.turnsUsed * 5, 100)}%` }}
        />
      </div>
    </div>
  );
}

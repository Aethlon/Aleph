import { useEffect, useMemo, useState, type ReactNode } from 'react';
import {
  ArrowLeftIcon,
  BookmarkSimpleIcon,
  CaretRightIcon,
  ChatsCircleIcon,
  CodeIcon,
  PuzzlePieceIcon,
  SlidersHorizontalIcon,
  TargetIcon,
  WrenchIcon,
  XIcon,
} from '@phosphor-icons/react';
import { Popover, PopoverContent, PopoverTrigger } from '../../packages/ui/primitives/popover';
import type { ConversationItem } from '../conversations/useConversations';
import { harnessCheckpointList, type ThreadCheckpoint } from '../../lib/api/checkpoints';
import { listSkills, type SkillInfo } from '../../lib/api/skills';
import { listLspServers, type LspServerInfo } from '../../lib/api/lspAdmin';
import { listMcpServerDetails, type McpServerDetail } from '../../lib/api/mcp';
import { componentList, type ComponentInfo } from '../../lib/api/components';
import { harnessDynamicGoalGet, type DynamicGoal } from '../evo/api';
import { useAgentRunStore } from '../../store/agentRunStore';
import './session-details.css';

type DetailView = 'checkpoints' | 'goal' | 'skills' | 'lsp' | 'mcp' | 'widgets' | 'agents';

interface DetailOption {
  id: DetailView;
  label: string;
  summary: string;
  count: number;
  icon: typeof BookmarkSimpleIcon;
}

/**
 * One compact surface for the thread's runtime inventory. It opens on a list
 * of destinations, not a wall of rows: choosing one replaces the list with that
 * inventory and a back control. The header keeps the model/session identity
 * measurable at a glance while the body stays a single purpose.
 */
export default function SessionDetailsPopover({
  conversation,
  onOpenReview,
  onCreateCheckpoint,
}: {
  conversation: ConversationItem;
  onOpenReview: () => void;
  onCreateCheckpoint?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [view, setView] = useState<DetailView | null>(null);
  const [checkpoints, setCheckpoints] = useState<ThreadCheckpoint[]>([]);
  const [dynamicGoal, setDynamicGoal] = useState<DynamicGoal | null>(null);
  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [lspServers, setLspServers] = useState<LspServerInfo[]>([]);
  const [mcpServers, setMcpServers] = useState<McpServerDetail[]>([]);
  const [components, setComponents] = useState<ComponentInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const runs = useAgentRunStore((state) => state.runs);

  useEffect(() => {
    if (!open) {
      setView(null);
      return;
    }
    let alive = true;
    setLoading(true);
    const dir = conversation.dir;
    void Promise.all([
      harnessCheckpointList(conversation.threadId).catch(() => [] as ThreadCheckpoint[]),
      harnessDynamicGoalGet(conversation.threadId).catch(() => null),
      dir ? listSkills(dir).catch(() => [] as SkillInfo[]) : Promise.resolve([] as SkillInfo[]),
      listLspServers(dir).catch(() => [] as LspServerInfo[]),
      listMcpServerDetails().catch(() => [] as McpServerDetail[]),
      dir ? componentList(dir).catch(() => [] as ComponentInfo[]) : Promise.resolve([] as ComponentInfo[]),
    ]).then(([checkpointList, goal, skillList, lspList, mcpList, componentListResult]) => {
      if (!alive) return;
      setCheckpoints(checkpointList);
      setDynamicGoal(goal ?? null);
      setSkills(skillList);
      setLspServers(lspList);
      setMcpServers(mcpList);
      setComponents(componentListResult);
      setLoading(false);
    });
    return () => {
      alive = false;
    };
  }, [open, conversation.dir, conversation.threadId]);

  const runningLsp = lspServers.filter((server) => server.running);
  const connectedMcp = mcpServers.filter((server) => server.connected);
  const sessionRuns = useMemo(() => {
    const ids = new Set(conversation.sessionIds.length > 0
      ? conversation.sessionIds
      : [conversation.sessionId]);
    return runs
      .filter((run) => Boolean(run.parentSessionId && ids.has(run.parentSessionId)))
      .sort((a, b) => {
        const rank = (status: string) => status === 'running' ? 0 : status === 'pending' ? 1 : 2;
        return rank(a.status) - rank(b.status) || b.startedAt - a.startedAt;
      });
  }, [runs, conversation.sessionId, conversation.sessionIds]);
  const activeRuns = sessionRuns.filter((run) => run.status === 'running' || run.status === 'pending');
  const shortId = conversation.sessionId.slice(0, 8);

  const options: DetailOption[] = [
    {
      id: 'checkpoints',
      label: 'Checkpoints',
      summary: checkpoints.length === 0
        ? 'No restore points yet'
        : `${checkpoints[0].label || 'Latest restore point'} · ${checkpoints[0].changed_files} files`,
      count: checkpoints.length,
      icon: BookmarkSimpleIcon,
    },
    {
      id: 'goal',
      label: 'Dynamic goal',
      summary: dynamicGoal?.objective || 'No dynamic goal recorded',
      count: dynamicGoal ? dynamicGoal.revision : 0,
      icon: TargetIcon,
    },
    {
      id: 'skills',
      label: 'Skills',
      summary: `${skills.filter((skill) => skill.builtin).length} built-in · ${skills.filter((skill) => !skill.builtin).length} project`,
      count: skills.length,
      icon: PuzzlePieceIcon,
    },
    {
      id: 'lsp',
      label: 'Language servers',
      summary: `${runningLsp.length} running · ${lspServers.length - runningLsp.length} idle`,
      count: lspServers.length,
      icon: CodeIcon,
    },
    {
      id: 'mcp',
      label: 'MCP servers',
      summary: `${connectedMcp.length} connected · ${mcpServers.reduce((total, server) => total + server.tool_count, 0)} tools`,
      count: mcpServers.length,
      icon: WrenchIcon,
    },
    {
      id: 'widgets',
      label: 'Widgets',
      summary: components.length === 0 ? 'No agent components yet' : 'Agent-designed components',
      count: components.length,
      icon: SlidersHorizontalIcon,
    },
    {
      id: 'agents',
      label: 'Sub-agents',
      summary: activeRuns.length === 0
        ? sessionRuns.length === 0 ? 'No workers in this session' : `${sessionRuns.length} workers this session`
        : `${activeRuns.length} running now`,
      count: activeRuns.length || sessionRuns.length,
      icon: ChatsCircleIcon,
    },
  ];

  const current = view ? options.find((option) => option.id === view) : null;

  const row = (label: string, detail: string, tone?: 'ok' | 'muted') => (
    <div className="haw-sd-row" data-tone={tone}>
      <span>{label}</span>
      <span>{detail}</span>
    </div>
  );

  const detailBody = (): ReactNode => {
    switch (view) {
      case 'checkpoints':
        return (
          <>
            {checkpoints.length === 0 ? (
              <div className="haw-sd-empty">No restore points yet. Create one before a risky change.</div>
            ) : checkpoints.map((checkpoint) => (
              <div className="haw-sd-row" key={checkpoint.id}>
                <span>{checkpoint.label || 'Checkpoint'}</span>
                <span>{checkpoint.changed_files} files</span>
              </div>
            ))}
            <div className="haw-sd-actions">
              {onCreateCheckpoint && (
                <button
                  type="button"
                  className="haw-sd-action"
                  disabled={conversation.running}
                  onClick={() => {
                    onCreateCheckpoint();
                    setOpen(false);
                  }}
                >
                  Create
                </button>
              )}
              <button
                type="button"
                className="haw-sd-action"
                onClick={() => {
                  onOpenReview();
                  setOpen(false);
                }}
              >
                Review
              </button>
            </div>
          </>
        );
      case 'goal':
        return !dynamicGoal ? (
          <div className="haw-sd-empty">No dynamic goal recorded for this thread yet.</div>
        ) : (
          <>
            <div className="haw-sd-goal-objective">{dynamicGoal.objective || 'No objective recorded.'}</div>
            {dynamicGoal.focus && row('Focus', dynamicGoal.focus)}
            {dynamicGoal.progress.length > 0 && row('Progress', dynamicGoal.progress.slice(-3).join(' · '))}
            {dynamicGoal.superseded && (
              <div className="haw-sd-empty">Superseded by a newer steer.</div>
            )}
          </>
        );
      case 'skills':
        return skills.length === 0
          ? <div className="haw-sd-empty">No skills installed for this project.</div>
          : skills.map((skill) => row(skill.name, skill.builtin ? 'built-in' : 'project'));
      case 'lsp':
        return lspServers.length === 0
          ? <div className="haw-sd-empty">No language servers configured.</div>
          : lspServers.map((server) => row(server.name, server.running ? 'running' : 'idle', server.running ? 'ok' : 'muted'));
      case 'mcp':
        return mcpServers.length === 0
          ? <div className="haw-sd-empty">No MCP servers configured.</div>
          : mcpServers.map((server) => row(server.name, server.connected ? `${server.tool_count} tools` : 'offline', server.connected ? 'ok' : 'muted'));
      case 'widgets':
        return components.length === 0
          ? <div className="haw-sd-empty">No agent components yet.</div>
          : components.map((component) => row(component.name, `${component.file_count} files`));
      case 'agents':
        return sessionRuns.length === 0
          ? <div className="haw-sd-empty">No sub-agents have run in this session.</div>
          : sessionRuns.map((run) => row(
            run.goal,
            run.status === 'running'
              ? run.currentTool ? `${run.currentTool} · ${run.turnsUsed} turns` : `${run.turnsUsed} turns`
              : run.status,
            run.status === 'running' ? 'ok' : 'muted',
          ));
      default:
        return null;
    }
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className={`haw-icon-btn haw-session-details-toggle${open ? ' is-open' : ''}`}
          aria-label="Session details"
          title="Session details"
        >
          <SlidersHorizontalIcon size={17} weight={open ? 'fill' : 'regular'} />
          {(runningLsp.length > 0 || connectedMcp.length > 0 || activeRuns.length > 0) && (
            <span className="haw-session-details-dot" aria-hidden="true" />
          )}
        </button>
      </PopoverTrigger>
      <PopoverContent className="haw-session-details-pop" sideOffset={8} align="end">
        <header className="haw-sd-head">
          <div className="haw-sd-head-copy">
            {current ? (
              <button
                type="button"
                className="haw-sd-back"
                onClick={() => setView(null)}
                aria-label="Back to session details"
              >
                <ArrowLeftIcon size={14} weight="bold" />
                <span>{current.label}</span>
              </button>
            ) : (
              <>
                <strong>Session details</strong>
                <span className="haw-sd-sub">
                  {conversation.model || 'model'} · {shortId}
                </span>
              </>
            )}
            {current && (
              <span className="haw-sd-sub">
                {current.count} {current.id === 'lsp' ? 'servers' : current.id === 'agents' ? 'workers' : 'items'}
              </span>
            )}
          </div>
          <button
            type="button"
            className="haw-sd-icon-btn"
            onClick={() => setOpen(false)}
            aria-label="Close session details"
            title="Close"
          >
            <XIcon size={14} weight="bold" />
          </button>
        </header>

        {current ? (
          <div className="haw-sd-detail">
            {detailBody()}
          </div>
        ) : (
          <div className="haw-sd-menu">
            <div className="haw-sd-group-label">Extensions</div>
            {options.map((option) => (
              <button
                key={option.id}
                type="button"
                className="haw-sd-option"
                title={option.summary}
                onClick={() => setView(option.id)}
              >
                <span className="haw-sd-option-icon">
                  <option.icon size={17} weight="regular" />
                </span>
                <strong className="haw-sd-option-label">{option.label}</strong>
                <span className="haw-sd-option-count">{option.count}</span>
                <CaretRightIcon size={13} weight="bold" className="haw-sd-option-caret" />
              </button>
            ))}
          </div>
        )}

        {loading && <div className="haw-sd-loading">Refreshing session inventory…</div>}
      </PopoverContent>
    </Popover>
  );
}

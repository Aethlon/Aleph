import { useEffect, useState } from 'react';
import { TrendUpIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { evoEpisodes, evoStatus, type EvoStrategy } from './api';
import { useEvoStore } from './evoStore';

/**
 * Quiet strategy attribution chip for the conversation header. It shows the
 * strategy recorded on the run's episode when one exists, otherwise the active
 * strategy for the project scope. Clicking opens the EVO panel.
 */
export default function EvoStrategyChip({
  dir,
  threadId,
  sessionIds,
}: {
  dir: string | null | undefined;
  threadId: string;
  sessionIds: string[];
}) {
  const scopeDir = (dir ?? '').trim();
  const revision = useEvoStore((state) => state.revision);
  const openPanel = useEvoStore((state) => state.openPanel);
  const [strategy, setStrategy] = useState<EvoStrategy | null>(null);
  const [fromRun, setFromRun] = useState(false);
  const sessionKey = sessionIds.join('|');

  useEffect(() => {
    if (!scopeDir) {
      setStrategy(null);
      return;
    }
    let cancelled = false;
    void Promise.all([
      evoStatus(scopeDir).catch(() => null),
      evoEpisodes(scopeDir, 50).catch(() => []),
    ]).then(([status, episodes]) => {
      if (cancelled || !status) return;
      const ids = new Set(sessionKey.split('|').filter(Boolean));
      const matched = (Array.isArray(episodes) ? episodes : []).find((episode) =>
        ids.has(episode.session_id),
      );
      const matchedStrategy = matched
        ? status.strategies.find((item) => item.id === matched.strategy_id) ??
          (status.active.id === matched.strategy_id ? status.active : null)
        : null;
      if (matchedStrategy) {
        setStrategy(matchedStrategy);
        setFromRun(true);
      } else {
        setStrategy(status.active ?? null);
        setFromRun(false);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [scopeDir, revision, sessionKey, threadId]);

  if (!strategy) return null;

  return (
    <button
      type="button"
      className="haw-evo-chip-btn"
      title={
        fromRun
          ? `EVO strategy used for this run: ${strategy.name} v${strategy.version}`
          : `Active EVO strategy for this project: ${strategy.name} v${strategy.version}`
      }
      aria-label={`Open EVO strategy ${strategy.name} v${strategy.version}`}
      onClick={() =>
        openPanel({
          dir: scopeDir,
          threadId,
          focus: null,
        })
      }
    >
      <PhosphorIcon icon={TrendUpIcon} size={12} strokeWidth={1.8} color="currentColor" />
      <span>
        EVO · {strategy.name} v{strategy.version}
      </span>
    </button>
  );
}

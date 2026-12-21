import React, { useEffect, useState, useCallback } from 'react';
import { memoryApi, EpisodicRecord } from '../../lib/api/memory';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ClockCounterClockwiseIcon as HistoryIcon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  XCircleIcon as CancelCircleIcon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';

interface Props {
  dir: string;
}

export const EpisodicMemoryView: React.FC<Props> = ({ dir }) => {
  const [episodes, setEpisodes] = useState<EpisodicRecord[]>([]);
  const [loading, setLoading] = useState(true);

  const loadEpisodes = useCallback(async () => {
    setLoading(true);
    try {
      const res = await memoryApi.getV2Episodes(dir);
      setEpisodes(res || []);
    } catch (e) {
      console.error('Failed to load episodes:', e);
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    loadEpisodes();
  }, [loadEpisodes]);

  const list = useBoundedList(episodes);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)' }}>
      <div className="haru-memory-heading">
        <span className="haru-memory-heading-icon" style={{ color: 'var(--success)' }}>
          <PhosphorIcon icon={HistoryIcon} size={18} strokeWidth={1.6} />
        </span>
        <span className="haru-memory-heading-text">
          <h2 className="haru-memory-heading-title">Episodic Memory</h2>
          <p className="haru-memory-heading-note">
            Execution history, tool outcomes, and lessons learned
          </p>
        </span>
      </div>

      {loading ? (
        <div className="haru-memory-loading">
          <Loader variant="dots" />
        </div>
      ) : episodes.length === 0 ? (
        <div className="haru-empty">
          <p className="haru-empty-sentence">No memory yet</p>
          <p className="haru-empty-hint">
            Run an agent to populate project memory.
          </p>
        </div>
      ) : (
        <div className="haru-memory-list">
          {list.visible.map((ep) => (
            <div
              key={ep.id}
              className="haru-memory-card"
              style={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' }}
            >
              <div className="haru-memory-chips" style={{ flexWrap: 'nowrap', minWidth: 0 }}>
                <span className="haru-memory-search-icon" style={{ color: ep.success ? 'var(--success)' : 'var(--error)' }}>
                  <PhosphorIcon icon={ep.success ? CheckmarkCircle01Icon : CancelCircleIcon} size={14} strokeWidth={1.8} />
                </span>
                <div style={{ minWidth: 0 }}>
                  <div className="haru-memory-card-title" style={{ fontFamily: 'var(--font-mono)' }}>{ep.tool_name}</div>
                  {ep.input_summary && (
                    <div className="haru-memory-card-meta">{ep.input_summary}</div>
                  )}
                </div>
              </div>
              <div className="haru-memory-chips" style={{ flexWrap: 'nowrap', flexShrink: 0 }}>
                <span className="haru-memory-card-meta">{ep.duration_ms}ms</span>
                <span className="haru-memory-card-meta">{new Date(ep.created_at * 1000).toLocaleTimeString()}</span>
              </div>
            </div>
          ))}
          <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
        </div>
      )}
    </div>
  );
};

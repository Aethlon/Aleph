import React, { useEffect, useState, useCallback } from 'react';
import { memoryApi, DecisionNode } from '../../lib/api/memory';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  GitCommitIcon,
  StackIcon as Layers01Icon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';

interface Props {
  dir: string;
}

export const DecisionGraphView: React.FC<Props> = ({ dir }) => {
  const [decisions, setDecisions] = useState<DecisionNode[]>([]);
  const [loading, setLoading] = useState(true);

  const loadDecisions = useCallback(async () => {
    setLoading(true);
    try {
      const res = await memoryApi.getV2DecisionGraph(dir);
      setDecisions(res || []);
    } catch (e) {
      console.error('Failed to load decision graph:', e);
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    loadDecisions();
  }, [loadDecisions]);

  const list = useBoundedList(decisions);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)' }}>
      <div className="haru-memory-heading">
        <span className="haru-memory-heading-icon" style={{ color: 'var(--accent)' }}>
          <PhosphorIcon icon={Layers01Icon} size={18} strokeWidth={1.6} />
        </span>
        <span className="haru-memory-heading-text">
          <h2 className="haru-memory-heading-title">Decision Graph</h2>
          <p className="haru-memory-heading-note">
            Architectural decisions, trade-offs & commit anchors
          </p>
        </span>
      </div>

      {loading ? (
        <div className="haru-memory-loading">
          <Loader variant="dots" />
        </div>
      ) : decisions.length === 0 ? (
        <div className="haru-empty">
          <p className="haru-empty-sentence">No memory yet</p>
          <p className="haru-empty-hint">
            Run an agent to populate project memory.
          </p>
        </div>
      ) : (
        <div className="haru-memory-list">
          {list.visible.map((d) => (
            <div key={d.id} className="haru-memory-card">
              <div className="haru-memory-card-head">
                <span className="haru-memory-card-title" style={{ color: 'var(--accent)' }}>{d.decision}</span>
                <span
                  className="haru-memory-fact"
                  style={{ background: 'color-mix(in srgb, var(--accent) 12%, transparent)', color: 'var(--accent)' }}
                >
                  Confidence: {(d.confidence * 100).toFixed(0)}%
                </span>
              </div>
              <p className="haru-memory-card-body">Reason: {d.reason}</p>
              {d.alternatives && (
                <div
                  className="haru-memory-card-body"
                  style={{ background: 'var(--bg-deep)', borderRadius: 'var(--row-radius)', padding: 'var(--row-gap)' }}
                >
                  <span style={{ color: 'var(--text-faint)' }}>Alternatives:</span> {d.alternatives}
                </div>
              )}
              {d.commit_hash && (
                <div className="haru-memory-chips" style={{ flexWrap: 'nowrap' }}>
                  <span className="haru-memory-search-icon" style={{ color: 'var(--text-faint)' }}>
                    <PhosphorIcon icon={GitCommitIcon} size={12} strokeWidth={1.8} />
                  </span>
                  <span className="haru-memory-card-meta">{d.commit_hash}</span>
                </div>
              )}
            </div>
          ))}
          <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
        </div>
      )}
    </div>
  );
};

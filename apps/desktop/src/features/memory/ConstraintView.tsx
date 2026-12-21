import React, { useEffect, useState, useCallback } from 'react';
import { memoryApi, MemoryConstraint } from '../../lib/api/memory';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ShieldIcon as Shield02Icon,
  LockIcon,
  WarningIcon as Alert01Icon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';

interface Props {
  dir: string;
}

export const ConstraintView: React.FC<Props> = ({ dir }) => {
  const [constraints, setConstraints] = useState<MemoryConstraint[]>([]);
  const [loading, setLoading] = useState(true);

  const loadConstraints = useCallback(async () => {
    setLoading(true);
    try {
      const res = await memoryApi.getV2Constraints(dir);
      setConstraints(res || []);
    } catch (e) {
      console.error('Failed to load constraints:', e);
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    loadConstraints();
  }, [loadConstraints]);

  const list = useBoundedList(constraints);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)' }}>
      <div className="haru-memory-heading">
        <span className="haru-memory-heading-icon" style={{ color: 'var(--warning)' }}>
          <PhosphorIcon icon={Shield02Icon} size={18} strokeWidth={1.6} />
        </span>
        <span className="haru-memory-heading-text">
          <h2 className="haru-memory-heading-title">Constraint Memory</h2>
          <p className="haru-memory-heading-note">
            Rules enforced during code generation and agent diffs
          </p>
        </span>
      </div>

      {loading ? (
        <div className="haru-memory-loading">
          <Loader variant="dots" />
        </div>
      ) : constraints.length === 0 ? (
        <div className="haru-empty">
          <p className="haru-empty-sentence">No memory yet</p>
          <p className="haru-empty-hint">
            Run an agent to populate project memory.
          </p>
        </div>
      ) : (
        <div className="haru-memory-list">
          {list.visible.map((c) => {
            const hard = c.severity === 'hard';
            const tone = hard ? 'var(--error)' : 'var(--warning)';
            return (
              <div key={c.id} className="haru-memory-card" style={{ flexDirection: 'row', alignItems: 'flex-start' }}>
                <span className="haru-memory-search-icon" style={{ color: tone, marginTop: 2 }}>
                  <PhosphorIcon icon={hard ? LockIcon : Alert01Icon} size={14} strokeWidth={1.8} />
                </span>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--row-gap)', flex: 1, minWidth: 0 }}>
                  <div className="haru-memory-card-head">
                    <span className="haru-memory-card-title" style={{ fontFamily: 'var(--font-mono)', fontWeight: 600 }}>{c.rule}</span>
                    <span
                      className="haru-memory-fact"
                      style={{
                        textTransform: 'uppercase',
                        fontWeight: 700,
                        background: `color-mix(in srgb, ${tone} 12%, transparent)`,
                        color: tone,
                      }}
                    >
                      {c.severity}
                    </span>
                  </div>
                  <p className="haru-memory-card-body">{c.reason}</p>
                  <span className="haru-memory-card-meta">Scope: {c.scope}</span>
                </div>
              </div>
            );
          })}
          <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
        </div>
      )}
    </div>
  );
};

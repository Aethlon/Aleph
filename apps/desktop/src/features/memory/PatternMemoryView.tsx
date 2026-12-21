import React, { useEffect, useState, useCallback } from 'react';
import { memoryApi, CodePattern } from '../../lib/api/memory';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CodeIcon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';

interface Props {
  dir: string;
}

export const PatternMemoryView: React.FC<Props> = ({ dir }) => {
  const [patterns, setPatterns] = useState<CodePattern[]>([]);
  const [loading, setLoading] = useState(true);

  const loadPatterns = useCallback(async () => {
    setLoading(true);
    try {
      const res = await memoryApi.getV2Patterns(dir);
      setPatterns(res || []);
    } catch (e) {
      console.error('Failed to load patterns:', e);
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    loadPatterns();
  }, [loadPatterns]);

  const list = useBoundedList(patterns);

  return (
    /* The gutter and block gap come from `.haru-memory-body`; the header is the
       shared heading block and the grid is `--memory-card-gap`. */
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)' }}>
      <div className="haru-memory-heading">
        <span className="haru-memory-heading-icon" style={{ color: 'var(--info)' }}>
          <PhosphorIcon icon={CodeIcon} size={18} strokeWidth={1.6} />
        </span>
        <span className="haru-memory-heading-text">
          <h2 className="haru-memory-heading-title">Pattern Memory</h2>
          <p className="haru-memory-heading-note">
            Auto-detected coding conventions & pattern rules
          </p>
        </span>
      </div>

      {loading ? (
        <div className="haru-memory-loading">
          <Loader variant="dots" />
        </div>
      ) : patterns.length === 0 ? (
        <div className="haru-empty">
          <p className="haru-empty-sentence">No memory yet</p>
          <p className="haru-empty-hint">
            Run an agent to populate project memory.
          </p>
        </div>
      ) : (
        <div className="haru-memory-grid">
          {list.visible.map((p) => (
            <div key={p.id} className="haru-memory-card">
              <div className="haru-memory-card-head">
                <span className="haru-memory-card-title" style={{ fontFamily: 'var(--font-mono)', color: 'var(--info)' }}>
                  {p.name}
                </span>
                <span
                  className="haru-memory-fact"
                  style={{ background: 'color-mix(in srgb, var(--info) 12%, transparent)', color: 'var(--info)' }}
                >
                  {p.category}
                </span>
              </div>
              <p className="haru-memory-card-body">{p.description}</p>
              {p.example_snippet && (
                <pre
                  style={{
                    fontSize: 'var(--font-3xs)',
                    padding: 'var(--row-gap)',
                    background: 'var(--bg-deep)',
                    borderRadius: 'var(--row-radius)',
                    color: 'var(--text-muted)',
                    overflowX: 'auto',
                    fontFamily: 'var(--font-mono)',
                    margin: 0,
                  }}
                >
                  {p.example_snippet}
                </pre>
              )}
              <div className="haru-memory-chips">
                <span className="haru-memory-card-meta">Confidence: {(p.confidence * 100).toFixed(0)}%</span>
                <span className="haru-memory-card-meta">Scope: {p.scope}</span>
              </div>
            </div>
          ))}
          <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
        </div>
      )}
    </div>
  );
};

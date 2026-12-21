import React from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  EyeIcon,
} from '@phosphor-icons/react';
import './memory.css';

interface Props {
  dir?: string;
}

export const ReasoningTrace: React.FC<Props> = () => {
  const sampleBreakdown = [
    { factor: 'Importance', weight: 0.15, score: 0.85 },
    { factor: 'Recency', weight: 0.10, score: 0.90 },
    { factor: 'Dependency Distance', weight: 0.10, score: 0.75 },
    { factor: 'Domain Relevance', weight: 0.10, score: 0.95 },
    { factor: 'Pattern Match', weight: 0.10, score: 0.80 },
    { factor: 'Constraint Overlap', weight: 0.10, score: 1.00 },
    { factor: 'Confidence', weight: 0.10, score: 0.90 },
    { factor: 'Usage Frequency', weight: 0.10, score: 0.70 },
    { factor: 'Similarity Score', weight: 0.10, score: 0.88 },
    { factor: 'Git Churn Signal', weight: 0.05, score: 0.60 },
  ];

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)' }}>
      <div className="haru-memory-heading">
        <span className="haru-memory-heading-icon" style={{ color: 'var(--info)' }}>
          <PhosphorIcon icon={EyeIcon} size={18} strokeWidth={1.6} />
        </span>
        <span className="haru-memory-heading-text">
          <h2 className="haru-memory-heading-title">Reasoning Trace &amp; 10-Factor Ranking</h2>
          <p className="haru-memory-heading-note">
            Transparent score decomposition for active evidence package
          </p>
        </span>
      </div>

      <div className="haru-memory-card">
        <div className="haru-memory-card-head">
          <span className="haru-memory-card-title">Active Context Lens</span>
          <span
            className="haru-memory-fact"
            style={{ background: 'color-mix(in srgb, var(--info) 12%, transparent)', color: 'var(--info)' }}
          >
            Executor Lens
          </span>
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 'var(--memory-card-gap)' }}>
          {/* `.haru-section`: the shell's uppercase micro-label on `--section-h` */}
          <div className="haru-section" style={{ padding: 0 }}>
            <span className="haru-section-title">10-Factor Score Decomposition</span>
          </div>
          <div className="haru-memory-grid">
            {sampleBreakdown.map((item) => (
              <div key={item.factor} className="haru-memory-card" style={{ background: 'var(--bg-deep)', flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' }}>
                <span className="haru-memory-card-body">{item.factor}</span>
                <div className="haru-memory-chips" style={{ flexWrap: 'nowrap' }}>
                  <span className="haru-memory-card-meta">w={(item.weight).toFixed(2)}</span>
                  <span className="haru-memory-fact" style={{ color: 'var(--info)', fontWeight: 600 }}>{(item.score * 100).toFixed(0)}%</span>
                </div>
              </div>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
};

import { StackIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { StateBlock } from '../../ui/patterns/StateBlock';
import { formatTokens } from '../shared/format';
import ContextMeter from './ContextMeter';
import '../agent-ui-controls.css';

/**
 * ContextUsage — the numeric readout of one request.
 *
 * Only numbers the caller actually has are listed: a missing value is omitted,
 * never shown as 0. Total is the supplied total, or the honest sum of prompt +
 * completion when both exist. A meter appears only with a known limit.
 */
export interface ContextUsageProps {
  promptTokens?: number | null;
  completionTokens?: number | null;
  totalTokens?: number | null;
  cachedTokens?: number | null;
  reasoningTokens?: number | null;
  cost?: number | null;
  model?: string | null;
  provider?: string | null;
  limit?: number | null;
  estimated?: boolean;
  className?: string;
}

function Row({ label, value }: { label: string; value: string }) {
  return (
    <>
      <dt style={{ color: 'var(--text-dim)', margin: 0 }}>{label}</dt>
      <dd style={{ margin: 0, color: 'var(--text-muted)', fontFamily: 'var(--font-mono)' }}>{value}</dd>
    </>
  );
}

function show(value: number | null | undefined): string | null {
  if (value === null || value === undefined || !Number.isFinite(value)) return null;
  return formatTokens(value) ?? String(value);
}

export default function ContextUsage({
  promptTokens,
  completionTokens,
  totalTokens,
  cachedTokens,
  reasoningTokens,
  cost,
  model,
  provider,
  limit,
  estimated = false,
  className,
}: ContextUsageProps) {
  const prompt = show(promptTokens);
  const completion = show(completionTokens);
  const computedTotal =
    totalTokens ??
    (promptTokens !== null &&
    promptTokens !== undefined &&
    completionTokens !== null &&
    completionTokens !== undefined
      ? promptTokens + completionTokens
      : null);
  const total = show(computedTotal);
  const cached = show(cachedTokens);
  const reasoning = show(reasoningTokens);
  const costLabel =
    cost !== null && cost !== undefined && Number.isFinite(cost)
      ? cost < 0.01
        ? `$${cost.toFixed(4)}`
        : `$${cost.toFixed(2)}`
      : null;

  const hasNumbers = Boolean(prompt || completion || total || cached || reasoning || costLabel);
  const hasHeader = Boolean(model || provider);

  if (!hasNumbers && !hasHeader && !limit) {
    return (
      <div className={`haru-au${className ? ` ${className}` : ''}`}>
        <StateBlock
          icon={<PhosphorIcon icon={StackIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="No usage reported yet."
        />
      </div>
    );
  }

  const usedForMeter = promptTokens ?? computedTotal;

  return (
    <div className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`} style={{ gap: 6 }}>
      {hasHeader ? (
        <div className="haru-au-inline">
          {model ? (
            <span className="haru-au-truncate" style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 500 }}>
              {model}
            </span>
          ) : null}
          {provider ? <span className="haru-au-badge">{provider}</span> : null}
          {estimated ? (
            <span className="haru-au-meter-value" title="The context window is an estimate">
              estimated
            </span>
          ) : null}
        </div>
      ) : null}

      {usedForMeter !== null && usedForMeter !== undefined ? (
        <ContextMeter used={usedForMeter} limit={limit} estimated={estimated} label="" showValue={false} />
      ) : null}

      <dl
        className="haru-au-stack"
        style={{
          display: 'grid',
          gridTemplateColumns: 'auto minmax(0, 1fr)',
          gap: '2px 12px',
          margin: 0,
          fontSize: 'var(--font-2xs)',
        }}
      >
        {prompt ? <Row label="Input tokens" value={prompt} /> : null}
        {completion ? <Row label="Output tokens" value={completion} /> : null}
        {total ? <Row label="Total request" value={total} /> : null}
        {cached ? <Row label="Cached" value={cached} /> : null}
        {reasoning ? <Row label="Reasoning" value={reasoning} /> : null}
        {costLabel ? <Row label="Cost" value={costLabel} /> : null}
        {limit ? <Row label={estimated ? 'Estimated window' : 'Model window'} value={formatTokens(limit) ?? String(limit)} /> : null}
      </dl>
    </div>
  );
}

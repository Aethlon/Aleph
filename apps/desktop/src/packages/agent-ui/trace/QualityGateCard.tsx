import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  ArrowUpRightIcon,
  ShieldCheckIcon,
  WarningIcon,
} from '@phosphor-icons/react';
import type { RuntimeEventView } from '../events/types';
import RuntimeJsonDetails from './RuntimeJsonDetails';
import { formatRuntimeDuration, formatRuntimeTime, runtimeTimeTitle } from './runtimeFormat';

/**
 * A Quality Gate pass as a real card: verdict, counts, duration and the link
 * to the Quality review tab when the surface can open it.
 *
 * The counts come from the event the backend actually emitted
 * (`quality.check.completed`), or from the ARK finding list when the payload
 * is the typed `QualityGatePayload`. Nothing is inferred that was not sent.
 */
export default function QualityGateCard({
  event,
  onOpenQuality,
}: {
  event: RuntimeEventView;
  onOpenQuality?: () => void;
}) {
  const quality = event.quality;
  if (!quality) return null;
  const time = formatRuntimeTime(event.ts);
  const title = runtimeTimeTitle(event.ts);
  const duration = formatRuntimeDuration(quality.durationMs);
  return (
    <div
      className="haru-runtime-quality"
      data-passed={quality.passed}
      role="group"
      aria-label={`Quality gate ${quality.passed ? 'passed' : 'failed'}`}
    >
      <div className="haru-runtime-quality-head">
        <span className="haru-runtime-icon" aria-hidden="true">
          <PhosphorIcon
            icon={quality.passed ? ShieldCheckIcon : WarningIcon}
            size={13}
            strokeWidth={1.8}
            color="currentColor"
          />
        </span>
        <span className="haru-runtime-quality-verdict">
          {quality.passed ? 'Quality gate passed' : 'Quality gate failed'}
        </span>
        <span className="haru-runtime-quality-gate" title={quality.gate}>
          {quality.gate}
        </span>
        {time && (
          <time className="haru-runtime-time" dateTime={title}>
            {time}
          </time>
        )}
      </div>
      <div className="haru-runtime-quality-stats">
        <span>{quality.findings} findings</span>
        <span>{quality.newFindings} new</span>
        {quality.baselined > 0 && <span>{quality.baselined} baselined</span>}
        <span>{quality.strict} strict</span>
        <span>{quality.advisory} advisory</span>
        {quality.affectedTests > 0 && <span>{quality.affectedTests} affected tests</span>}
        {duration && <span>{duration}</span>}
        {quality.truncated && <span className="haru-runtime-quality-truncated">truncated</span>}
      </div>
      <div className="haru-runtime-quality-actions">
        {onOpenQuality && (
          <button type="button" className="haru-runtime-quality-link" onClick={onOpenQuality}>
            Open Quality in Review
            <PhosphorIcon icon={ArrowUpRightIcon} size={11} strokeWidth={1.9} color="currentColor" />
          </button>
        )}
        <RuntimeJsonDetails payload={event.payload} />
      </div>
    </div>
  );
}

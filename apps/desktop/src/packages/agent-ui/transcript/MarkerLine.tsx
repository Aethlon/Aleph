import type { ThreadMarker } from '../../../lib/api/markers';
import { markerLine } from './markerFormat';
import './transcript-lines.css';

/**
 * A thread marker as one muted line - `Model switched  gpt-5 → claude-sonnet-4`
 * or `Instructions updated  core/codemode`. Time and secondary detail stay in
 * the tooltip; artifacts and workspace checkpoints keep their own cards.
 */
export default function MarkerLine({ marker }: { marker: ThreadMarker }) {
  const view = markerLine(marker);
  if (!view) return null;
  return (
    <div className="haru-marker-line" data-tone={view.tone} title={view.title}>
      <span className="haru-marker-line-label">{view.label}</span>
      {view.detail && <span className="haru-marker-line-detail">{view.detail}</span>}
    </div>
  );
}

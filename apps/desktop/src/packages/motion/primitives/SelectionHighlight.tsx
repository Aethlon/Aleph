/**
 * SelectionHighlight - animated wash behind a selected range.
 *
 * The caller owns hit-testing (a text selection, a canvas marquee, a list
 * range) and passes the rectangle; this primitive owns the fade so every
 * selection looks the same. Coordinates are relative to the positioned
 * ancestor.
 */
import { AnimatePresence, motion } from 'framer-motion';
import { DURATION } from '../transitions';
import { useMotionPreference } from '../preferences';

export interface SelectionRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface SelectionHighlightProps {
  /** The selected rectangle, or null when nothing is selected. */
  rect: SelectionRect | null;
  /** Corner radius in pixels. Defaults to 4. */
  radius?: number;
  className?: string;
}

export function SelectionHighlight({ rect, radius = 4, className }: SelectionHighlightProps) {
  const { reduced, scale } = useMotionPreference();
  return (
    <AnimatePresence>
      {rect && (
        <motion.div
          key="selection"
          className={className}
          aria-hidden="true"
          data-testid="haru-selection-highlight"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: reduced ? 0 : DURATION.fast * scale }}
          style={{
            position: 'absolute',
            left: rect.left,
            top: rect.top,
            width: rect.width,
            height: rect.height,
            borderRadius: radius,
            background: 'var(--overlay-active)',
            pointerEvents: 'none',
          }}
        />
      )}
    </AnimatePresence>
  );
}

export default SelectionHighlight;

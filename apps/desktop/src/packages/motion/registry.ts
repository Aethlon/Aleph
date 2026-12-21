/**
 * Canonical motion inventory.
 *
 * Maps every motion effect HARU recognises to where it lives and whether it
 * is a real package primitive (`exists`), an existing implementation outside
 * the package (`alias`), or not implemented yet (`missing`). Paths are
 * relative to `frontend/src`.
 */
export type MotionStatus = 'exists' | 'alias' | 'missing';

export interface MotionRegistryEntry {
  /** Canonical effect name. */
  name: string;
  /** Implementation file, or the alias target for `alias` entries. */
  file: string;
  status: MotionStatus;
  /** Why an entry is aliased or missing. */
  note?: string;
}

export const MOTION_REGISTRY = [
  { name: 'MotionProvider', file: 'packages/motion/preferences.tsx', status: 'exists' },
  { name: 'ReducedMotionBoundary', file: 'packages/motion/ReducedMotionBoundary.tsx', status: 'exists' },
  { name: 'Fade', file: 'packages/motion/primitives/Fade.tsx', status: 'exists' },
  { name: 'Slide', file: 'packages/motion/primitives/Slide.tsx', status: 'exists' },
  { name: 'Scale', file: 'packages/motion/primitives/Scale.tsx', status: 'exists' },
  { name: 'Collapse', file: 'packages/motion/primitives/Collapse.tsx', status: 'exists' },
  { name: 'Presence', file: 'packages/motion/primitives/Presence.tsx', status: 'exists' },
  { name: 'AnimateHeight', file: 'packages/motion/primitives/AnimateHeight.tsx', status: 'exists' },
  { name: 'LayoutTransition', file: 'packages/motion/primitives/LayoutTransition.tsx', status: 'exists' },
  { name: 'SharedIndicator', file: 'packages/motion/primitives/SharedIndicator.tsx', status: 'exists' },
  { name: 'Stagger', file: 'packages/motion/primitives/Stagger.tsx', status: 'exists' },
  {
    name: 'Shimmer',
    file: 'components/agentic/Shimmer.tsx',
    status: 'alias',
    note: 'Existing shimmer lives in the agentic layer; migrate when that component moves.',
  },
  {
    name: 'Pulse',
    file: 'packages/motion/styles/progress-dots.css',
    status: 'alias',
    note: 'The running pulse is CSS in progress-dots.css; no separate React primitive is needed.',
  },
  { name: 'Loader', file: 'packages/motion/primitives/Loader.tsx', status: 'exists' },
  {
    name: 'ProgressDots',
    file: 'packages/motion/primitives/Loader.tsx',
    status: 'alias',
    note: 'Thin wrapper over Loader variant="dots"; migrate call sites to Loader.',
  },
  { name: 'AnimatedNumber', file: 'packages/motion/primitives/AnimatedNumber.tsx', status: 'exists' },
  { name: 'AnimatedIcon', file: 'packages/motion/primitives/AnimatedIcon.tsx', status: 'exists' },
  { name: 'AnimatedCursor', file: 'packages/motion/primitives/AnimatedCursor.tsx', status: 'exists' },
  { name: 'CursorTrail', file: 'packages/motion/primitives/CursorTrail.tsx', status: 'exists' },
  { name: 'SelectionHighlight', file: 'packages/motion/primitives/SelectionHighlight.tsx', status: 'exists' },
  {
    name: 'LatticeLoader',
    file: 'packages/motion/primitives/Loader.tsx',
    status: 'alias',
    note: 'Thin wrapper over Loader variant="lattice"; migrate call sites to Loader.',
  },
] as const satisfies readonly MotionRegistryEntry[];

export function motionRegistryEntry(name: string): MotionRegistryEntry | undefined {
  return MOTION_REGISTRY.find((entry) => entry.name === name);
}

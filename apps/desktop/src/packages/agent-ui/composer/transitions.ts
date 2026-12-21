import type { Transition } from 'framer-motion';

/**
 * Shared composer transitions.
 *
 * These live in their own module so a small control (ThinkingPicker) can use
 * the same timing without importing the whole model picker tree. ModelPicker
 * re-exports them for existing callers.
 */
export const snap: Transition = { type: 'tween', ease: [0.4, 0, 0.2, 1], duration: 0.15 };
export const smooth: Transition = { type: 'tween', ease: [0.16, 1, 0.3, 1], duration: 0.24 };

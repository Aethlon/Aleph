import { type CSSProperties } from 'react';
import { StateBlock } from './StateBlock';

export interface LoadingStateProps {
  /** One plain sentence, for example "Loading runs…". */
  title?: string;
  hint?: string;
  style?: CSSProperties;
}

/** Canonical loading state: the shared running indicator plus one sentence. */
export function LoadingState({ title = 'Loading…', hint, style }: LoadingStateProps) {
  return (
    <StateBlock
      icon={null}
      sentence={title}
      hint={hint}
      busy
      style={style}
    />
  );
}

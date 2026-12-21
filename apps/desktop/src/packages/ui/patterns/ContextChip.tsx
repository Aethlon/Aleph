import { type CSSProperties, type ReactNode } from 'react';
import { XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';

export type ContextChipKind = 'file' | 'selection' | 'symbol' | 'url' | 'note';

export interface ContextChipProps {
  label: string;
  kind?: ContextChipKind;
  icon?: ReactNode;
  onRemove?: () => void;
  title?: string;
  style?: CSSProperties;
}

const KIND_LABEL: Record<ContextChipKind, string> = {
  file: 'File',
  selection: 'Selection',
  symbol: 'Symbol',
  url: 'Link',
  note: 'Note',
};

/** A piece of attached context in the composer or an input row. */
export function ContextChip({ label, kind = 'file', icon, onRemove, title, style }: ContextChipProps) {
  return (
    <span
      title={title ?? `${KIND_LABEL[kind]}: ${label}`}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 4,
        maxWidth: 240,
        height: 20,
        padding: '0 4px 0 6px',
        borderRadius: 'var(--radius-sm)',
        background: 'var(--bg-hover)',
        color: 'var(--text-muted)',
        fontFamily: 'var(--font-sans)',
        fontSize: 'var(--font-3xs)',
        ...style,
      }}
    >
      {icon ? <span aria-hidden style={{ display: 'flex', color: 'var(--text-dim)' }}>{icon}</span> : null}
      <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{label}</span>
      {onRemove ? (
        <button
          type="button"
          aria-label={`Remove ${label}`}
          onClick={onRemove}
          style={{ display: 'flex', color: 'var(--text-dim)', background: 'transparent', border: 0, padding: 1, cursor: 'pointer' }}
        >
          <PhosphorIcon icon={XIcon} size={10} strokeWidth={2} color="currentColor" />
        </button>
      ) : null}
    </span>
  );
}

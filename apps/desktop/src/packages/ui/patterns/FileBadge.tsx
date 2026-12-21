import { type CSSProperties } from 'react';

export type FileKind = 'code' | 'config' | 'doc' | 'image' | 'data' | 'archive' | 'other';

const KIND_BY_EXT: Record<string, FileKind> = {
  ts: 'code', tsx: 'code', js: 'code', jsx: 'code', rs: 'code', py: 'code', go: 'code', java: 'code', css: 'code', html: 'code', sql: 'code',
  json: 'config', toml: 'config', yaml: 'config', yml: 'config', ini: 'config', env: 'config',
  md: 'doc', txt: 'doc', pdf: 'doc',
  png: 'image', jpg: 'image', jpeg: 'image', gif: 'image', svg: 'image', webp: 'image', ico: 'image',
  csv: 'data', tsv: 'data', parquet: 'data', db: 'data',
  zip: 'archive', gz: 'archive', tar: 'archive', rar: 'archive',
};

const TONE: Record<FileKind, string> = {
  code: 'var(--info)',
  config: 'var(--warning)',
  doc: 'var(--text-muted)',
  image: 'var(--accent)',
  data: 'var(--success)',
  archive: 'var(--error)',
  other: 'var(--text-dim)',
};

export interface FileBadgeProps {
  name: string;
  kind?: FileKind;
  size?: 'sm' | 'md';
  style?: CSSProperties;
}

/** Compact file-type badge: the extension in a tone-coded chip. */
export function FileBadge({ name, kind, size = 'md', style }: FileBadgeProps) {
  const extension = name.includes('.') ? name.split('.').pop()!.toLowerCase() : '';
  const resolved = kind ?? KIND_BY_EXT[extension] ?? 'other';
  const tone = TONE[resolved];
  return (
    <span
      title={name}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        justifyContent: 'center',
        minWidth: size === 'sm' ? 22 : 28,
        height: size === 'sm' ? 15 : 18,
        padding: '0 4px',
        borderRadius: 'var(--radius-sm)',
        background: `color-mix(in srgb, ${tone} 14%, transparent)`,
        color: tone,
        fontFamily: 'var(--font-mono)',
        fontSize: size === 'sm' ? 'var(--font-3xs)' : 'var(--font-2xs)',
        textTransform: 'uppercase',
        letterSpacing: '0.03em',
        ...style,
      }}
    >
      {extension || 'file'}
    </span>
  );
}

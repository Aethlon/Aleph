import { type CSSProperties, type ReactNode } from 'react';
import { XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';

export type BannerTone = 'neutral' | 'info' | 'success' | 'warning' | 'error';

export interface NotificationBannerProps {
  title: ReactNode;
  description?: ReactNode;
  tone?: BannerTone;
  action?: ReactNode;
  onDismiss?: () => void;
  icon?: ReactNode;
  style?: CSSProperties;
}

const TONE: Record<BannerTone, string> = {
  neutral: 'var(--text-muted)',
  info: 'var(--info)',
  success: 'var(--success)',
  warning: 'var(--warning)',
  error: 'var(--error)',
};

/** Inline notice. A tinted wash carries the tone; no boxed border stack. */
export function NotificationBanner({ title, description, tone = 'neutral', action, onDismiss, icon, style }: NotificationBannerProps) {
  return (
    <div
      role={tone === 'error' ? 'alert' : 'status'}
      style={{
        display: 'flex',
        alignItems: 'flex-start',
        gap: 8,
        padding: '8px 10px',
        borderRadius: 'var(--radius-sm)',
        background: `color-mix(in srgb, ${TONE[tone]} 10%, transparent)`,
        color: 'var(--text-main)',
        fontFamily: 'var(--font-sans)',
        ...style,
      }}
    >
      {icon ? <span aria-hidden style={{ display: 'flex', color: TONE[tone], flex: '0 0 auto' }}>{icon}</span> : null}
      <div style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0, flex: 1 }}>
        <span style={{ fontSize: 'var(--font-xs)', fontWeight: 500 }}>{title}</span>
        {description ? (
          <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', lineHeight: 1.5 }}>{description}</span>
        ) : null}
      </div>
      {action ? <div style={{ flex: '0 0 auto' }}>{action}</div> : null}
      {onDismiss ? (
        <button
          type="button"
          aria-label="Dismiss"
          onClick={onDismiss}
          style={{ display: 'flex', color: 'var(--text-dim)', background: 'transparent', border: 0, padding: 2, cursor: 'pointer' }}
        >
          <PhosphorIcon icon={XIcon} size={12} strokeWidth={1.8} color="currentColor" />
        </button>
      ) : null}
    </div>
  );
}

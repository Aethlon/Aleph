import * as React from 'react';
import { type CSSProperties } from 'react';
import { CheckIcon, CopyIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';

export interface CopyButtonProps {
  value: string;
  label?: string;
  copiedLabel?: string;
  disabled?: boolean;
  style?: CSSProperties;
}

/** Copy-to-clipboard action with a short, self-resetting confirmation. */
export function CopyButton({ value, label = 'Copy', copiedLabel = 'Copied', disabled = false, style }: CopyButtonProps) {
  const [copied, setCopied] = React.useState(false);
  const timer = React.useRef<ReturnType<typeof setTimeout> | null>(null);

  React.useEffect(() => () => {
    if (timer.current) clearTimeout(timer.current);
  }, []);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
    } catch {
      const area = document.createElement('textarea');
      area.value = value;
      area.style.position = 'fixed';
      area.style.opacity = '0';
      document.body.appendChild(area);
      area.select();
      document.execCommand?.('copy');
      area.remove();
    }
    setCopied(true);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopied(false), 1400);
  };

  return (
    <button
      type="button"
      onClick={() => void copy()}
      disabled={disabled}
      aria-live="polite"
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 4,
        height: 22,
        padding: '0 6px',
        borderRadius: 'var(--radius-sm)',
        background: 'transparent',
        color: copied ? 'var(--success)' : 'var(--text-muted)',
        fontFamily: 'var(--font-sans)',
        fontSize: 'var(--font-2xs)',
        cursor: disabled ? 'not-allowed' : 'pointer',
        opacity: disabled ? 0.5 : 1,
        ...style,
      }}
    >
      <PhosphorIcon icon={copied ? CheckIcon : CopyIcon} size={12} strokeWidth={1.8} color="currentColor" />
      {copied ? copiedLabel : label}
    </button>
  );
}

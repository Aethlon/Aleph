import { useState } from 'react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  EyeIcon,
  EyeSlashIcon as ViewOffIcon,
} from '@phosphor-icons/react';

interface SecureInputProps extends React.InputHTMLAttributes<HTMLInputElement> {
  label?: string;
  accentColor: string;
}

export default function SecureInput({ label, accentColor, style, ...props }: SecureInputProps) {
  const [show, setShow] = useState(false);
  const [focused, setFocused] = useState(false);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 6, width: '100%' }}>
      {label && (
        <label style={{
          fontSize: 'var(--font-3xs)',
          fontWeight: 300,
          color: 'var(--text-muted)',
          letterSpacing: '0.05em',
          textTransform: 'uppercase'
        }}>
          {label}
        </label>
      )}
      <div style={{
        display: 'flex',
        alignItems: 'center',
        background: 'var(--bg-surface)',
        border: '1px solid',
        borderColor: focused ? `${accentColor}80` : 'var(--border)',
        borderRadius: 'var(--radius-sm)',
        padding: '2px 10px 2px 2px',
        transition: 'all 0.15s ease',
        boxShadow: focused ? `0 0 12px ${accentColor}15` : 'none',
      }}>
        <input
          type={show ? 'text' : 'password'}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
          style={{
            flex: 1,
            background: 'transparent',
            border: 'none',
            outline: 'none',
            color: 'var(--text-main)',
            fontSize: 'var(--font-sm)',
            padding: '8px 10px',
            fontFamily: 'var(--font-sans)',
            ...style
          }}
          {...props}
        />
        <button
          type="button"
          onClick={() => setShow(!show)}
          style={{
            background: 'transparent',
            border: 'none',
            cursor: 'pointer',
            padding: 4,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            color: 'var(--text-dim)',
            transition: 'color 0.15s',
          }}
          onMouseOver={e => e.currentTarget.style.color = accentColor}
          onMouseOut={e => e.currentTarget.style.color = 'var(--text-dim)'}
        >
          <PhosphorIcon icon={show ? ViewOffIcon : EyeIcon} size={16} strokeWidth={1.5} color="currentColor" />
        </button>
      </div>
    </div>
  );
}

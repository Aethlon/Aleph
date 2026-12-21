import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../../store';
import { FONTS } from '../../../components/agentic/constants';
import { providerSetModel } from '../../../lib/api/providers';
import { useProviderModels } from '../../../lib/providerModels';
import { snap, smooth } from './transitions';

/**
 * Thinking level as its own control. The model picker used to bury the level
 * in its footer, which made it invisible once the menu closed. This is a
 * compact, borderless drop-up that offers exactly the levels the selected
 * model advertises, plus Default (let the provider decide).
 */

export const LEVEL_LABEL: Record<string, string> = {
  low: 'Low',
  medium: 'Medium',
  high: 'High',
  xhigh: 'Max',
  max: 'Max',
  minimal: 'Minimal',
};

export function thinkingLevelLabel(level: string): string {
  return LEVEL_LABEL[level] ?? level.charAt(0).toUpperCase() + level.slice(1);
}

export interface ThinkingOption {
  key: string;
  label: string;
  mode: string;
  level: string;
}

/**
 * One source of truth for the reasoning levels offered on a model. Both the
 * standalone ThinkingPicker menu and the model picker's Reasoning column use
 * this, so the two surfaces can never drift.
 */
export function thinkingOptionsFor(
  model?: { thinking_levels?: string[] } | null,
): ThinkingOption[] {
  const levels = (model?.thinking_levels ?? []).filter(
    (level) => !['none', 'off', 'on'].includes(level),
  );
  const fallback = levels.length > 0 ? levels : ['low', 'medium', 'high', 'max'];
  return [
    { key: 'default', label: 'Default', mode: '', level: '' },
    ...fallback.map((level) => ({
      key: level,
      label: thinkingLevelLabel(level),
      mode: 'on',
      level,
    })),
    ...(levels.length === 0 ? [{ key: 'off', label: 'Off', mode: 'off', level: 'none' }] : []),
  ];
}

/** Which reasoning option the stored profile currently represents. */
export function currentThinkingKey(
  profile?: { aiThinkingMode?: string; aiThinkingLevel?: string } | null,
): string {
  if (profile?.aiThinkingMode === 'off') return 'off';
  if (profile?.aiThinkingMode === 'on' && profile?.aiThinkingLevel) {
    return profile.aiThinkingLevel;
  }
  return 'default';
}

export default function ThinkingPicker({ compact = false }: { compact?: boolean }) {
  const profile = useStore((s) => s.profile);
  const setProfile = useStore((s) => s.setProfile);
  const provider = profile?.aiEditApiProvider || 'openai';
  const { models } = useProviderModels(provider);
  const active = models.find((model) => model.id === profile?.aiModel);
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const menuId = useId();

  const supports = active?.supports_thinking ?? false;
  const options = thinkingOptionsFor(active);
  const currentKey = currentThinkingKey(profile);
  const current = options.find((option) => option.key === currentKey) ??
    options[0] ?? { key: 'default', label: 'Default', mode: '', level: '' };

  const persist = useCallback(
    (mode: string, level: string) => {
      setProfile({ aiThinkingMode: mode, aiThinkingLevel: level });
      providerSetModel(provider, profile?.aiModel ?? '', mode, level).catch(() => {});
      window.dispatchEvent(
        new CustomEvent('haru:model-changed', {
          detail: {
            model: profile?.aiModel,
            thinkingMode: mode,
            thinkingLevel: level,
          },
        }),
      );
    },
    [profile?.aiModel, provider, setProfile],
  );

  const close = useCallback((returnFocus = false) => {
    setOpen(false);
    if (returnFocus) triggerRef.current?.focus();
  }, []);

  useEffect(() => {
    if (!open) return;
    const outside = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) setOpen(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      close(true);
    };
    document.addEventListener('mousedown', outside);
    document.addEventListener('keydown', escape);
    return () => {
      document.removeEventListener('mousedown', outside);
      document.removeEventListener('keydown', escape);
    };
  }, [open, close]);

  // A menu opens with focus on the current choice, like a native select.
  useEffect(() => {
    if (!open) return;
    const options = menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]');
    const checked = Array.from(options ?? []).find((option) => option.getAttribute('aria-checked') === 'true');
    (checked ?? options?.[0])?.focus();
  }, [open]);

  const onMenuKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const options = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [],
    );
    if (options.length === 0) return;
    const index = options.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const delta = event.key === 'ArrowDown' ? 1 : -1;
      options[(index + delta + options.length) % options.length]?.focus();
    } else if (event.key === 'Home' || event.key === 'End') {
      event.preventDefault();
      options[event.key === 'Home' ? 0 : options.length - 1]?.focus();
    } else if (event.key === 'Tab') {
      close();
    }
  };

  if (!supports) return null;

  return (
    <div ref={rootRef} style={{ position: 'relative', display: 'inline-flex', minWidth: 0 }}>
      <motion.button
        ref={triggerRef}
        type="button"
        whileTap={{ scale: 0.985 }}
        transition={snap}
        onClick={() => setOpen((value) => !value)}
        aria-label={`Thinking level: ${current.label}`}
        aria-expanded={open}
        aria-haspopup="menu"
        aria-controls={open ? menuId : undefined}
        title={`Thinking level: ${current.label}`}
        className="haw-thinking-trigger"
        data-open={open || undefined}
        style={{
          display: 'inline-flex',
          alignItems: 'center',
          gap: 4,
          height: compact ? 30 : 34,
          padding: '0 5px',
          maxWidth: 130,
          minWidth: 0,
          border: 'none',
          borderRadius: 'var(--radius-input)',
          background: 'transparent',
          color: open ? 'var(--text-main)' : 'var(--text-dim)',
          cursor: 'pointer',
          fontSize: compact ? 'var(--font-2xs)' : 'var(--font-xs)',
          fontFamily: FONTS.sans,
        }}
      >
        <span style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          {current.label}
        </span>
        <PhosphorIcon
          icon={ArrowDown01Icon}
          size={10}
          strokeWidth={1.8}
          color="var(--text-faint)"
          style={{ transform: open ? 'rotate(180deg)' : 'none', transition: 'transform 0.16s ease', flexShrink: 0 }}
        />
      </motion.button>

      <AnimatePresence>
        {open && (
          <motion.div
            ref={menuRef}
            id={menuId}
            initial={{ opacity: 0, y: 8, scale: 0.985 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 6, scale: 0.99 }}
            transition={smooth}
            role="menu"
            aria-label="Choose thinking level"
            onKeyDown={onMenuKeyDown}
            className="haw-thinking-menu"
            style={{
              position: 'absolute',
              left: 0,
              bottom: 'calc(100% + 8px)',
              width: 190,
              zIndex: 260,
              /* Same popover language as the model picker
                 (.haru-model-picker-popover): hairline border, 8px card
                 radius, panel surface and the modal elevation. */
              padding: 4,
              borderRadius: 'var(--radius-input)',
              border: '1px solid var(--border-subtle)',
              background: 'var(--bg-panel)',
              boxShadow: 'var(--elevation-modal)',
              maxHeight: 'min(320px, 50vh)',
              overflowX: 'hidden',
              overflowY: 'auto',
            }}
          >
            <div className="haw-thinking-head" role="presentation">Thinking level</div>
            {options.map((option) => {
              const selected = option.key === current.key;
              return (
                <button
                  key={option.key}
                  type="button"
                  role="menuitemradio"
                  aria-checked={selected}
                  onClick={() => {
                    persist(option.mode, option.level);
                    close(true);
                  }}
                  className="haw-thinking-option"
                  data-selected={selected || undefined}
                  style={{
                    // Same selected wash as the model picker's selected row.
                    background: selected ? 'var(--overlay-active)' : undefined,
                  }}
                >
                  <span className="haw-thinking-check">
                    {selected && (
                      <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={2} color="var(--accent)" />
                    )}
                  </span>
                  <span style={{ color: selected ? 'var(--text-main)' : undefined }}>{option.label}</span>
                </button>
              );
            })}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

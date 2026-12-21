import { useState, useSyncExternalStore } from 'react';
import { Popover, PopoverContent, PopoverTrigger } from './ui/popover';

export interface CrewAvatarOption {
  id: string;
  label: string;
}

/**
 * The purple Crew mascot collection (10 static sprites). The source sheet was
 * split into individual transparent 256px WebP icons under /bots.
 */
export const crewPurpleAvatars: readonly CrewAvatarOption[] = [
  { id: 'crew-purple-mage', label: 'Mage' },
  { id: 'crew-purple-scholar', label: 'Scholar' },
  { id: 'crew-purple-scout', label: 'Scout' },
  { id: 'crew-purple-detective', label: 'Detective' },
  { id: 'crew-purple-planner', label: 'Planner' },
  { id: 'crew-purple-coder', label: 'Coder' },
  { id: 'crew-purple-builder', label: 'Builder' },
  { id: 'crew-purple-scientist', label: 'Scientist' },
  { id: 'crew-purple-artist', label: 'Artist' },
  { id: 'crew-purple-analyst', label: 'Analyst' },
];

export const crew = crewPurpleAvatars.map((option) => option.id);
const legacyCrew = ['cetus-idle', 'akari-idle', 'kitsu-idle', 'prism-idle', 'nova-idle', 'ember-idle'];
const legacyExpressions = ['nova-happy', 'nova-jump', 'nova-sleep', 'nova-smile', 'nova-spin'];
const choices = [...crew, ...legacyCrew, ...legacyExpressions];
const legacy: Record<string, string> = {
  'mochi-idle': 'kitsu-idle',
  'puff-idle': 'akari-idle',
  'sprout-idle': 'prism-idle',
  idle: 'cetus-idle',
  sleep: 'cetus-idle',
  happy: 'cetus-idle',
  bounce: 'cetus-idle',
};
export function isCrewPurpleAvatar(value: string | null | undefined): boolean {
  return Boolean(value && value.startsWith('crew-purple-'));
}
function normalizeAvatar(value: string | null | undefined): string | null {
  if (!value) return null;
  const mapped = legacy[value] ?? value;
  return choices.includes(mapped) ? mapped : null;
}

/** Image URL for one avatar id; purple sprites are static, older ones animate. */
export function avatarImageSrc(value: string | null | undefined, still = false): string {
  const raw = value?.trim();
  if (!raw) return `/bots/${crew[0]}.webp`;
  if (isCrewPurpleAvatar(raw)) return `/bots/${raw}.webp`;
  // Animated expressions (nova-working, cetus-working, ...) are derived stems
  // rather than picker choices, so keep them verbatim.
  return `/bots/${raw}${still ? '-still' : ''}.webp`;
}

export function normalizeCrewAvatar(value: string | null | undefined): string {
  return normalizeAvatar(value) ?? crew[0];
}
const changed = 'haru:bot-avatar-changed';

export function saveBotAvatar(id: string, choice: string) {
  try {
    localStorage.setItem(`haru:bot-avatar:${id}`, choice);
    window.dispatchEvent(new Event(changed));
  } catch { /* A disabled local store should not prevent bot creation. */ }
}

function subscribe(refresh: () => void) {
  window.addEventListener(changed, refresh);
  window.addEventListener('storage', refresh);
  return () => {
    window.removeEventListener(changed, refresh);
    window.removeEventListener('storage', refresh);
  };
}

/**
 * Keep the same resting expression across windows and list reordering.
 * A persisted profile avatar wins; localStorage remains the fallback for old
 * profiles and for browsers without the backend field.
 */
export function BotAvatar({ id, avatar, running = false, size = 32, editName, onChange }: {
  id: string;
  avatar?: string;
  running?: boolean;
  size?: number;
  editName?: string;
  onChange?: (choice: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const key = `haru:bot-avatar:${id}`;
  const saved = useSyncExternalStore(subscribe, () => {
    try { return localStorage.getItem(key); } catch { return null; }
  });
  let hash = 0;
  for (const char of id) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  const persisted = normalizeAvatar(avatar);
  const fallback = normalizeAvatar(saved) ?? (id === 'empty' ? 'nova-happy' : crew[hash % crew.length]);
  const resting = persisted ?? fallback;
  const expression = running && resting.endsWith('-idle')
    ? resting.replace('-idle', '-working')
    : running && resting.startsWith('nova-') ? 'nova-working' : resting;
  const image = (
    <picture aria-hidden="true" style={{ display: 'block', flexShrink: 0, width: size, height: size }}>
      <source media="(prefers-reduced-motion: reduce)" srcSet={avatarImageSrc(expression, true)} />
      <img src={avatarImageSrc(expression)} alt="" width={size} height={size} />
    </picture>
  );
  if (!editName) return image;
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button type="button" aria-label={`Change avatar for ${editName}`} title="Change avatar" style={{ padding: 0, border: 0, background: 'transparent', cursor: 'pointer', borderRadius: 8 }}>{image}</button>
      </PopoverTrigger>
      <PopoverContent aria-label="Choose bot avatar" style={{ width: 'min(360px, 90vw)', padding: 10 }}>
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(5, 1fr)', gap: 4 }}>
          {crewPurpleAvatars.map(option => {
            const active = resting === option.id;
            return (
              <button
                key={option.id}
                type="button"
                aria-label={option.label}
                title={`${option.label} avatar`}
                aria-pressed={active}
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  alignItems: 'center',
                  gap: 2,
                  padding: '4px 2px 3px',
                  border: `1px solid ${active ? 'color-mix(in srgb, var(--accent) 55%, var(--border-subtle))' : 'transparent'}`,
                  borderRadius: 8,
                  background: active ? 'var(--overlay-active)' : 'transparent',
                  color: 'var(--text-muted)',
                  fontFamily: 'var(--font-sans)',
                  fontSize: 9.5,
                  cursor: 'pointer',
                }}
                onClick={() => {
                  if (onChange) onChange(option.id);
                  else saveBotAvatar(id, option.id);
                  setOpen(false);
                }}
              >
                <img src={avatarImageSrc(option.id)} width={54} height={54} alt="" />
                <span>{option.label}</span>
              </button>
            );
          })}
        </div>
      </PopoverContent>
    </Popover>
  );
}

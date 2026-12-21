// Settings rail: back, search and the grouped section list.
import { motion } from 'framer-motion';
import type { KeyboardEvent as ReactKeyboardEvent, RefObject } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { ArrowLeftIcon as ArrowLeft01Icon } from '@phosphor-icons/react';
import { easeSmooth } from './shared';
import type { SettingsTabGroupId, SettingsTabId } from './settingsNav';
import type { SettingsTabEntry } from './registry';
import SettingsSearch from './SettingsSearch';

export interface SettingsNavGroup {
  id: SettingsTabGroupId;
  label: string;
  tabs: SettingsTabEntry[];
}

export interface SettingsSidebarProps {
  embedded: boolean;
  tab: SettingsTabId;
  onSelect: (tab: SettingsTabId) => void;
  onClose: () => void;
  query: string;
  onQueryChange: (query: string) => void;
  groups: SettingsNavGroup[];
  visibleCount: number;
  firstVisible?: SettingsTabId;
  navRef: RefObject<HTMLElement | null>;
}

export default function SettingsSidebar({
  embedded,
  tab,
  onSelect,
  onClose,
  query,
  onQueryChange,
  groups,
  visibleCount,
  firstVisible,
  navRef,
}: SettingsSidebarProps) {
  const onNavKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (!['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    const items = Array.from(
      navRef.current?.querySelectorAll<HTMLElement>('.haru-settings-nav-item') ?? [],
    );
    if (items.length === 0) return;
    event.preventDefault();
    const index = items.indexOf(document.activeElement as HTMLElement);
    let next = 0;
    if (event.key === 'End') next = items.length - 1;
    else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') next = index <= 0 ? items.length - 1 : index - 1;
    else if (event.key !== 'Home') next = (index + 1) % items.length;
    items[next]?.focus();
  };

  return (
    <div className="haru-settings-rail">
      <div className="haru-settings-rail-top" data-tauri-drag-region>
        <button
          type="button"
          className="haru-settings-back haru-no-drag"
          aria-label={embedded ? 'Back to chat' : 'Back to app'}
          title={embedded ? 'Back to chat' : 'Back to app'}
          onClick={onClose}
        >
          <PhosphorIcon icon={ArrowLeft01Icon} size={15} strokeWidth={1.6} color="currentColor" />
          <span>{embedded ? 'Back to chat' : 'Back to app'}</span>
        </button>
      </div>

      <SettingsSearch
        query={query}
        onChange={onQueryChange}
        onArrowDown={() => navRef.current?.querySelector<HTMLElement>('.haru-settings-nav-item')?.focus()}
        onEnter={() => {
          if (firstVisible) onSelect(firstVisible);
        }}
      />

      <motion.nav
        ref={navRef}
        className="haru-settings-nav"
        aria-label="Settings sections"
        onKeyDown={onNavKeyDown}
        initial={{ opacity: 0, x: -8 }}
        animate={{ opacity: 1, x: 0 }}
        transition={{ ...easeSmooth, delay: 0.03 }}
      >
        {groups.map((group) => (
          <div
            className="haru-settings-nav-group"
            key={group.id}
            role="group"
            aria-labelledby={`haru-settings-group-${group.id}`}
          >
            <div id={`haru-settings-group-${group.id}`} className="haru-settings-nav-group-label">
              {group.label}
            </div>
            {group.tabs.map((entry) => {
              const isActive = tab === entry.id;
              return (
                <button
                  key={entry.id}
                  type="button"
                  className={`haru-settings-nav-item${isActive ? ' active' : ''}`}
                  onClick={() => onSelect(entry.id)}
                  aria-current={isActive ? 'page' : undefined}
                  title={entry.label}
                >
                  <PhosphorIcon
                    icon={entry.icon}
                    size={16}
                    strokeWidth={1.5}
                    color="currentColor"
                    filled={isActive}
                  />
                  <span className="haru-settings-nav-label">{entry.label}</span>
                </button>
              );
            })}
          </div>
        ))}
        {visibleCount === 0 && (
          <div className="haru-settings-nav-empty">No settings match “{query.trim()}”.</div>
        )}
      </motion.nav>
    </div>
  );
}

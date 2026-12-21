// SettingsShell - full-page settings shell.
//
// Borderless by design: one flat page, a 236px section list and a fluid detail
// pane separated by a hairline. Elevation is reserved for the transient
// popovers inside individual tabs, never for the page itself.
import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import { motion } from 'framer-motion';
import { useStore } from '../../store';
import { easeSmooth, easeExit } from './shared';
import {
  filterSettingsTabs,
  SETTINGS_TAB_GROUPS,
  useRequestedSettingsTab,
} from './settingsNav';
import { settingsTab, visibleSettingsTabs } from './registry';
import SettingsSidebar from './SettingsSidebar';
import SettingsPage from './SettingsPage';
import '../../components/settings/layout/index.css';

export default function SettingsShell({
  onClose,
  embedded = false,
}: {
  onClose: () => void;
  /** Render inside the agent work area instead of as a full-screen page. */
  embedded?: boolean;
}) {
  const setProfile = useStore((s) => s.setProfile);

  // AppShell owns show/hide and forwards no detail on `haru:open-settings`, so a
  // tab request (e.g. "Open Editor Settings") is parked in settingsNav and
  // consumed here on mount.
  const [tab, setTab] = useRequestedSettingsTab('general');
  const [query, setQuery] = useState('');
  const detailRef = useRef<HTMLDivElement | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const navRef = useRef<HTMLElement | null>(null);
  const restoreFocusRef = useRef<HTMLElement | null>(null);

  const visibleTabs = filterSettingsTabs(visibleSettingsTabs(), query);
  const groups = SETTINGS_TAB_GROUPS.map((group) => ({
    ...group,
    tabs: group.tabs
      .map((id) => visibleTabs.find((entry) => entry.id === id))
      .filter((entry): entry is (typeof visibleTabs)[number] => Boolean(entry)),
  })).filter((group) => group.tabs.length > 0);
  const firstVisible = visibleTabs[0]?.id;
  const activeTab = settingsTab(tab);

  useEffect(() => {
    restoreFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const active = navRef.current?.querySelector<HTMLElement>('.haru-settings-nav-item.active');
    active?.focus();
    return () => {
      restoreFocusRef.current?.focus?.();
    };
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      // A dialog opened by a section (server editor, SFTP, …) owns Escape. The
      // settings page itself is also aria-modal, so exclude it explicitly.
      if (document.querySelector('[aria-modal="true"]:not([data-haru-settings-root])')) return;
      event.preventDefault();
      onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const onScreenKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== 'Tab') return;
    const focusable = Array.from(
      rootRef.current?.querySelectorAll<HTMLElement>(
        'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ) ?? [],
    ).filter((node) => node.getClientRects().length > 0);
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    const active = document.activeElement;
    if (event.shiftKey && (active === first || !rootRef.current?.contains(active))) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && (active === last || !rootRef.current?.contains(active))) {
      event.preventDefault();
      first.focus();
    }
  };

  useEffect(() => {
    detailRef.current?.scrollTo({ top: 0 });
    navRef.current
      ?.querySelector<HTMLElement>('.haru-settings-nav-item.active')
      ?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  }, [tab]);

  // The nav turns into a horizontal strip on narrow windows. Keep the active
  // section in view when the window is resized after it was selected.
  useEffect(() => {
    const onResize = () => {
      const nav = navRef.current;
      const active = nav?.querySelector<HTMLElement>('.haru-settings-nav-item.active');
      if (!nav || !active) return;
      const area = nav.getBoundingClientRect();
      const item = active.getBoundingClientRect();
      if (item.left < area.left || item.right > area.right) {
        active.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
      }
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  return (
    <motion.div
      ref={rootRef}
      className={`haru-settings-screen${embedded ? ' is-embedded' : ''}`}
      role="dialog"
      aria-modal="true"
      aria-labelledby="haru-settings-title"
      data-haru-settings-root
      onKeyDown={onScreenKeyDown}
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0, transition: easeExit }}
      transition={easeSmooth}
    >
      <SettingsSidebar
        embedded={embedded}
        tab={tab}
        onSelect={setTab}
        onClose={onClose}
        query={query}
        onQueryChange={setQuery}
        groups={groups}
        visibleCount={visibleTabs.length}
        firstVisible={firstVisible}
        navRef={navRef}
      />
      <SettingsPage
        tab={activeTab}
        embedded={embedded}
        setProfile={setProfile}
        detailRef={detailRef}
      />
    </motion.div>
  );
}

import { useEffect, useMemo } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  ChatCircleIcon,
  SidebarSimpleIcon as PanelLeftIcon,
} from '@phosphor-icons/react';
import WindowButtons from './WindowButtons';
import AppTopBar from '../../packages/workbench/shell/AppTopBar';
import { useAgentWindowStore } from '../agentStore';
import { useAgentPrefs } from '../prefs';
import {
  RAIL_PAGE_ID,
  RAIL_TOGGLE_ID,
  closeRailPage,
  setRailPageOpen,
  useNarrowRail,
  useRailPageOpen,
} from '../layout';
import { getActiveSurface } from '../../lib/surface';

/**
 * Frame controls.
 *
 * Desktop: a compact top bar with navigation (search, sidebar toggle, back /
 * forward), the current tab and a new-thread action, with the native window
 * buttons on the right. The sidebar toggle shows and hides the rail.
 *
 * Narrow: no chrome surface at all — a thin transparent drag strip and one
 * floating icon toggle the full-screen rail page over the canvas.
 */

export default function Chrome() {
  const narrow = useNarrowRail();
  const railPageOpen = useRailPageOpen();
  const settingsOpen = useAgentWindowStore((s) => s.settingsOpen);
  const view = useAgentWindowStore((s) => s.view);
  const sessions = useAgentWindowStore((s) => s.sessions);
  const navIndex = useAgentWindowStore((s) => s.navIndex);
  const navLength = useAgentWindowStore((s) => s.navStack.length);
  const railCollapsed = useAgentPrefs((s) => s.railCollapsed);
  const setRailCollapsed = useAgentPrefs((s) => s.setRailCollapsed);
  const split = useAgentWindowStore((s) => s.split);

  const secondaryTitle = useMemo(() => {
    const id = split.secondaryConversationId;
    if (!id) return 'Thread';
    const session = sessions.find((item) => (item.thread_id || item.session_id) === id);
    const full =
      session?.prompt?.split('\n').map((line) => line.trim()).find(Boolean) || 'Thread';
    return full.length > 34 ? `${full.slice(0, 33).trimEnd()}…` : full;
  }, [sessions, split.secondaryConversationId]);

  const toggleRail = () => {
    setRailPageOpen(!railPageOpen, { restoreFocus: railPageOpen });
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (getActiveSurface() !== 'agent') return;
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === 'n') {
        e.preventDefault();
        closeRailPage();
        const state = useAgentWindowStore.getState();
        if (state.view !== 'home') state.setView('home');
        state.setComposeOpen(true);
        state.focusComposer();
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, []);

  if (narrow) {
    return (
      <>
        <div
          className="haru-agent-narrow-drag-strip"
          data-tauri-drag-region
          aria-hidden="true"
        />
        {!settingsOpen && (
          <button
            id={RAIL_TOGGLE_ID}
            type="button"
            className={`haru-agent-rail-toggle haru-agent-floating-rail-toggle haru-no-drag${railPageOpen ? ' is-active' : ''}`}
            onClick={toggleRail}
            title={railPageOpen ? 'Close sidebar' : 'Open sidebar'}
            aria-label={railPageOpen ? 'Close sidebar' : 'Open sidebar'}
            aria-pressed={railPageOpen}
            aria-controls={RAIL_PAGE_ID}
          >
            <PhosphorIcon
              icon={PanelLeftIcon}
              size={23}
              strokeWidth={1.6}
              color="currentColor"
              filled={railPageOpen}
            />
          </button>
        )}
      </>
    );
  }

  return (
    <div className="haru-agent-chrome" data-rail-collapsed={railCollapsed ? 'true' : undefined}>
      <AppTopBar
        as="div"
        className="haru-agent-menubar"
        ariaLabel="Agent window chrome"
        dragRegion
        leftClassName="haru-agent-left-controls haru-no-drag"
        left={
          <>
            <button
              id={RAIL_TOGGLE_ID}
              type="button"
              className={`haru-agent-rail-toggle${railCollapsed ? '' : ' is-active'}`}
              onClick={() => setRailCollapsed(!railCollapsed)}
              title={railCollapsed ? 'Show sidebar' : 'Hide sidebar'}
              aria-label={railCollapsed ? 'Show sidebar' : 'Hide sidebar'}
              aria-pressed={!railCollapsed}
              aria-controls={RAIL_PAGE_ID}
            >
              <PhosphorIcon
                icon={PanelLeftIcon}
                size={17}
                strokeWidth={1.6}
                color="currentColor"
                filled={!railCollapsed}
              />
            </button>
            <button
              type="button"
              className="haru-agent-navbtn"
              aria-label="Back"
              title="Back"
              disabled={navIndex <= 0}
              onClick={() => useAgentWindowStore.getState().goBack()}
            >
              <PhosphorIcon icon={ArrowLeftIcon} size={15} strokeWidth={1.8} color="currentColor" />
            </button>
            <button
              type="button"
              className="haru-agent-navbtn"
              aria-label="Forward"
              title="Forward"
              disabled={navIndex >= navLength - 1}
              onClick={() => useAgentWindowStore.getState().goForward()}
            >
              <PhosphorIcon icon={ArrowRightIcon} size={15} strokeWidth={1.8} color="currentColor" />
            </button>
            {view === 'conversation' && split.active && split.secondaryConversationId && (
              <div className="haru-agent-tab-group">
                <button
                  type="button"
                  className={`haru-agent-tab haru-agent-tab--split${split.focusedPane === 'secondary' ? ' is-focused' : ''}`}
                  title={secondaryTitle}
                  aria-label={`Split thread: ${secondaryTitle}`}
                  onClick={() => useAgentWindowStore.getState().focusSplitPane('secondary')}
                >
                  <PhosphorIcon icon={ChatCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
                  <span>{secondaryTitle}</span>
                </button>
              </div>
            )}
          </>
        }
        right={<WindowButtons />}
        rightClassName="haru-agent-right-controls haru-no-drag"
      />
    </div>
  );
}

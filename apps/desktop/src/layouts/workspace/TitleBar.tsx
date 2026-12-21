import { memo, useEffect, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  SquaresFourIcon as DashboardSquare02Icon,
  RowsIcon as LayoutBottomIcon,
  SidebarIcon as LayoutLeftIcon,
  ChatCircleIcon as Message01Icon,
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';
import { FONTS } from '../../components/agentic/constants';
import { Loader } from '../../packages/motion';
import WindowControls from '../../packages/workbench/adapters/WindowControls';
import { AppTopBar, SurfaceSwitch } from '../../packages/workbench';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import { harnessProjectThread } from '../../lib/api/harness';
import { useThreadActivity } from '../../lib/agent/thread/threadActivity';
import ProjectSwitcher from '../../packages/workbench/adapters/ProjectSwitcher';

interface TitleBarProps {
  onBackToProjects: () => void;
  /** Whether a left-hand side view (files/git/memory) is showing. */
  leftPanelOpen: boolean;
  onToggleLeftPanel: () => void;
}

function TitleBar({ onBackToProjects, leftPanelOpen, onToggleLeftPanel }: TitleBarProps) {
  const pilotChatBusy = useStore((s) => s.pilotChatBusy);
  const harnessSessionId = useStore((s) => s.harnessSessionId);
  const terminalVisible = useStore((s) => s.terminalVisible);
  const setTerminalVisible = useStore((s) => s.setTerminalVisible);
  const rightPanelOpen = useStore((s) => s.rightPanelOpen);
  const setRightPanelOpen = useStore((s) => s.setRightPanelOpen);

  const [taskCount, setTaskCount] = useState(0);

  const currentDir = useHaruStore((s) => s.currentProject?.path);
  const canonicalRunning = useThreadActivity(
    (s) => Boolean(currentDir) && s.projectDir === currentDir && s.running,
  );
  const showingWorking = canonicalRunning || (pilotChatBusy && !!harnessSessionId);

  useEffect(() => {
    if (!currentDir) return;
    let cancelled = false;
    void (async () => {
      try {
        const sections = await harnessProjectThread(currentDir);
        if (!cancelled) setTaskCount(sections?.length || 0);
      } catch { /* ignore */ }
    })();
    return () => {
      cancelled = true;
    };
  }, [currentDir]);

  return (
    <AppTopBar
      as="header"
      className="haru-titlebar"
      ariaLabel="Workspace title bar"
      dragRegion
      left={
        <>
          <button
            type="button"
            className="haru-titlebar-toggle haru-dashboard-trigger haru-no-drag"
            title="Project dashboard"
            aria-label="Project dashboard"
            onClick={onBackToProjects}
          >
            <PhosphorIcon icon={DashboardSquare02Icon} size={17} strokeWidth={1.5} color="currentColor" />
          </button>

          <ProjectSwitcher onBackToProjects={onBackToProjects} />

          {taskCount > 0 && (
            <span
              title={`${taskCount} task${taskCount !== 1 ? 's' : ''} in this project`}
              style={{
                display: 'inline-flex', alignItems: 'center', gap: 5, fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)',
                color: 'var(--accent)',
                background: 'color-mix(in srgb, var(--accent) 10%, transparent)',
                padding: '1px 7px', borderRadius: 'var(--radius-pill)', flexShrink: 0, lineHeight: 1.4,
              }}
            >
              {taskCount}
            </span>
          )}
        </>
      }
      center={
        <button
          type="button"
          className="haru-titlebar-search"
          onClick={() => window.dispatchEvent(new CustomEvent('haru:quick-open'))}
          title="Search files (Ctrl+P)"
          aria-label="Search files"
        >
          <PhosphorIcon icon={Search01Icon} size={15} strokeWidth={1.5} color="var(--text-dim)" />
          <span>Search files</span>
          <kbd>Ctrl P</kbd>
        </button>
      }
      centerClassName="haru-titlebar-search-wrap haru-no-drag"
      right={
        <div className="haru-titlebar-right haru-no-drag">
          <SurfaceSwitch current="ide" className="haru-titlebar-window-switch" />

          {showingWorking && (
            <span className="haru-titlebar-working" aria-label="Agent working">
              <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--accent)' }} />
              working
            </span>
          )}

          <div className="haru-titlebar-toggles">
            <button
              type="button"
              className="haru-titlebar-toggle"
              title={leftPanelOpen ? 'Hide side panel' : 'Show side panel'}
              aria-label={leftPanelOpen ? 'Hide side panel' : 'Show side panel'}
              aria-pressed={leftPanelOpen}
              onClick={onToggleLeftPanel}
            >
              <PhosphorIcon icon={LayoutLeftIcon} size={18} strokeWidth={1.5} color="currentColor" />
            </button>
            <button
              type="button"
              className="haru-titlebar-toggle"
              title={terminalVisible ? 'Hide terminal' : 'Show terminal'}
              aria-label={terminalVisible ? 'Hide terminal' : 'Show terminal'}
              aria-pressed={terminalVisible}
              onClick={() => setTerminalVisible(!terminalVisible)}
            >
              <PhosphorIcon icon={LayoutBottomIcon} size={18} strokeWidth={1.5} color="currentColor" />
            </button>
            <button
              type="button"
              className="haru-titlebar-toggle"
              title={rightPanelOpen ? 'Hide agent panel' : 'Show agent panel'}
              aria-label={rightPanelOpen ? 'Hide agent panel' : 'Show agent panel'}
              aria-pressed={rightPanelOpen}
              onClick={() => setRightPanelOpen(!rightPanelOpen)}
            >
              <PhosphorIcon icon={Message01Icon} size={18} strokeWidth={1.5} color="currentColor" />
            </button>
          </div>

          <WindowControls />
        </div>
      }
    />
  );
}

export default memo(TitleBar);

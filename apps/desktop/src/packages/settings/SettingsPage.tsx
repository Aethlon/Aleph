// Settings detail pane: page header plus the registered section body.
import { Component, Suspense, type ReactNode, type RefObject } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import WindowControls from '../../components/WindowControls';
import UpdateChecker from '../../components/UpdateChecker';
import { Separator } from '../../components/ui/separator';
import { easeSmooth } from './shared';
import type { SettingsTabEntry, SettingsTabRenderProps } from './registry';

/** Static placeholder while a code-split tab chunk loads. */
function TabFallback() {
  return (
    <div aria-busy="true" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
      {[72, '45%', 110, '60%', 88].map((w, i) => (
        <div
          key={i}
          style={{
            width: w,
            height: 16,
            borderRadius: '6px',
            background: 'var(--bg-card)',
          }}
        />
      ))}
    </div>
  );
}

class SettingsTabBoundary extends Component<
  { children: ReactNode; resetKey: string },
  { error: Error | null }
> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidUpdate(previous: { resetKey: string }) {
    if (previous.resetKey !== this.props.resetKey && this.state.error) {
      this.setState({ error: null });
    }
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="haru-settings-tab-error" role="alert">
        <strong>This section could not be rendered.</strong>
        <span>{this.state.error.message}</span>
        <button type="button" onClick={() => this.setState({ error: null })}>
          Try again
        </button>
      </div>
    );
  }
}

export interface SettingsPageProps {
  tab: SettingsTabEntry;
  embedded: boolean;
  setProfile: SettingsTabRenderProps['setProfile'];
  detailRef: RefObject<HTMLDivElement | null>;
}

export default function SettingsPage({ tab, embedded, setProfile, detailRef }: SettingsPageProps) {
  return (
    <div className="haru-settings-detail">
      <header className="haru-settings-pagebar" data-tauri-drag-region>
        <div className="haru-settings-pagebar-inner">
          <div className="haru-settings-heading">
            <span className="haru-settings-heading-root">Settings</span>
            <span className="haru-settings-heading-sep" aria-hidden="true">/</span>
            <h1 id="haru-settings-title" className="haru-settings-page-title">{tab.label}</h1>
          </div>
          {!embedded && (
            <div className="haru-settings-pagebar-actions haru-no-drag">
              <UpdateChecker />
              <WindowControls />
            </div>
          )}
        </div>
      </header>
      <Separator className="haru-settings-pagebar-rule" />
      <div className="haru-settings-detail-inner" ref={detailRef}>
        <SettingsTabBoundary resetKey={tab.id}>
          <AnimatePresence mode="wait">
            <motion.div
              key={tab.id}
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -8 }}
              transition={easeSmooth}
            >
              <Suspense fallback={<TabFallback />}>
                {tab.render({ setProfile })}
              </Suspense>
            </motion.div>
          </AnimatePresence>
        </SettingsTabBoundary>
      </div>
    </div>
  );
}

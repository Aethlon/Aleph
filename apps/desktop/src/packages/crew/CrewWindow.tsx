/**
 * The Crew window shell: a borderless titlebar (drag region + the shared window
 * controls) over the Crew view, with a render boundary so one bad payload can
 * never blank the whole window.
 */

import { Component, type ReactNode } from 'react';
import WindowControls from '../../components/WindowControls';
import { WarningIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { CrewView } from './CrewView';
import { CREW_MEMBERS } from './members';

class CrewBoundary extends Component<{ children: ReactNode }, { error: string | null }> {
  state = { error: null as string | null };

  static getDerivedStateFromError(error: Error) {
    return { error: error.message };
  }

  render() {
    if (this.state.error === null) return this.props.children;
    return (
      <div className="crew-state" role="alert">
        <span className="crew-state-icon" data-tone="error" aria-hidden="true">
          <PhosphorIcon icon={WarningIcon} size={22} strokeWidth={1.6} color="currentColor" />
        </span>
        <p className="crew-state-sentence">Crew hit a problem while drawing this view.</p>
        <p className="crew-state-hint">{this.state.error}</p>
        <button type="button" className="crew-btn" onClick={() => this.setState({ error: null })}>
          Try again
        </button>
      </div>
    );
  }
}

export function CrewWindow() {
  return (
    <div className="crew-window">
      <header className="crew-titlebar" data-tauri-drag-region>
        <span className="crew-titlebar-mark" aria-hidden="true">
          {CREW_MEMBERS.map((member) => (
            <span key={member.id} data-member={member.id} />
          ))}
        </span>
        <span className="crew-titlebar-title" data-tauri-drag-region>
          Aleph Crew
        </span>
        <span className="crew-titlebar-spacer" data-tauri-drag-region />
        <div className="crew-no-drag">
          <WindowControls />
        </div>
      </header>
      <main className="crew-window-body">
        <CrewBoundary>
          <CrewView />
        </CrewBoundary>
      </main>
    </div>
  );
}

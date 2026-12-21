import AgentWorkspace from './AgentWorkspace';
import Chrome from './chrome/Chrome';
import SyncNoteToast from './SyncNoteToast';
import EvoPanelHost from './evo/EvoPanelHost';
import ThemeSyncMount from '../components/ThemeSyncMount';

/**
 * The ADE's entry surface.
 *
 * The ADE and the IDE are separate native windows: `agent.html` hosts only the
 * agent surface and `index.html` hosts only the IDE. This component is kept as
 * the ADE's named entry (the `SurfaceHost` workbench adapter re-exports it) but
 * no longer mounts a second surface, imports the IDE entry, or hides anything
 * with `inert`/`display:none`. Switching windows is `lib/windowAgent`'s job.
 */
export default function SurfaceHost() {
  return (
    <div className="haru-agent-shell">
      <ThemeSyncMount />
      <Chrome />
      <SyncNoteToast />
      <EvoPanelHost />
      <main className="haru-agent-body">
        <AgentWorkspace />
      </main>
    </div>
  );
}

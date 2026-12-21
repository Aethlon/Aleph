/**
 * Production-entry guard for the separate-window contract.
 *
 * The ADE (`agent.html` → `boot.tsx`) and the IDE (`index.html` → `main.tsx`)
 * are separate documents in separate native windows. A refactor that
 * re-introduced the dual-surface host would still pass most component tests,
 * so the entries, the startup window set and the window switch are asserted
 * directly here.
 */
import { describe, expect, it } from 'vitest';
import surfaceHostSrc from '../../../agent-window/SurfaceHost.tsx?raw';
import bootSrc from '../../../agent-window/boot.tsx?raw';
import windowSwitchSrc from '../../../components/WindowSwitch.tsx?raw';
import agentHtml from '../../../../agent.html?raw';
import indexHtml from '../../../../index.html?raw';
import tauriConfRaw from '../../../../src-tauri/tauri.conf.json?raw';
import workbenchIndexSrc from '../index.ts?raw';

interface TauriWindowConfig {
  label: string;
  create?: boolean;
}

const tauriConf = JSON.parse(tauriConfRaw) as { app: { windows: TauriWindowConfig[] } };
const createdAtStartup = tauriConf.app.windows
  .filter((window) => window.create !== false)
  .map((window) => window.label);

describe('production entry - separate IDE and agent windows', () => {
  it('opens only the ADE at startup', () => {
    expect(createdAtStartup).toEqual(['agent']);
    expect(tauriConf.app.windows.find((window) => window.label === 'main')?.create).toBe(false);
  });

  it('renders the agent surface directly, with no dual mount or IDE import', () => {
    expect(surfaceHostSrc).not.toMatch(/import\('\.\.\/App'\)|from '\.\.\/App'/);
    expect(surfaceHostSrc).not.toMatch(/SurfacePane|initialSurface|surfaceSwitch|PENDING_SURFACE/);
    expect(bootSrc).not.toMatch(/consumePendingSurface|setActiveSurface/);
    // Booting the ADE must never create a window: `main` exists only after a
    // switch or an explicit project handoff.
    expect(bootSrc).not.toMatch(/WebviewWindow|createWindow|new Window\(|window\.open\(/);
  });

  it('keeps the IDE entry in index.html and the ADE entry in agent.html', () => {
    expect(indexHtml).toMatch(/src="\/src\/main\.tsx"/);
    expect(agentHtml).toMatch(/src="\/src\/agent-window\/boot\.tsx"/);
    expect(agentHtml).not.toMatch(/main\.tsx/);
  });

  it('switches windows through the launchers, never an in-document flip', () => {
    expect(windowSwitchSrc).toMatch(/openMainWindow/);
    expect(windowSwitchSrc).toMatch(/openAgentWindow/);
    expect(windowSwitchSrc).toMatch(/openProjectInMainWindow/);
    expect(windowSwitchSrc).not.toMatch(/switchHaruSurface|useSurfaceSwitch/);
  });

  it('keeps the workbench barrel free of the adapter graph', () => {
    expect(workbenchIndexSrc).not.toMatch(/from '\.\/adapters/);
    expect(workbenchIndexSrc).not.toMatch(/agent-window|command-palette|ProjectSwitcher/);
  });
});

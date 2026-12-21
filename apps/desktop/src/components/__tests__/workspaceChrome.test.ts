import { describe, expect, it } from 'vitest';
import { tokensCss } from '../../packages/ui/tokens/__tests__/tokenSource';
import workspaceCss from '../../styles/workspace.css?raw';
import settingsCss from '../settings/settings.css?raw';
import materialIconsSrc from '../panels/MaterialIcons.tsx?raw';
import leftSidebarSrc from '../../layouts/workspace/LeftSidebar.tsx?raw';
import activityBarSrc from '../../packages/workbench/navigation/ActivityBar.tsx?raw';
import appShellSrc from '../../layouts/AppShell.tsx?raw';
import haruCss from '../../haru.css?raw';
import databasePanelSrc from '../../features/database/DatabasePanel.tsx?raw';
import projectContextSrc from '../panels/ProjectContextPanel.tsx?raw';
import slidePanelViewerSrc from '../SlidePanelViewer.tsx?raw';
import windowSwitchCss from '../window-switch.css?raw';

function rule(css: string, selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return css.match(new RegExp(`${escaped}\\s*\\{([^}]*)\\}`, 'm'))?.[1] ?? '';
}

describe('borderless workspace chrome', () => {
  it('keeps the header and footer flat on the rail surface', () => {
    const titlebar = rule(workspaceCss, '.haru-titlebar');
    expect(titlebar).toMatch(/background:\s*var\(--bg-surface\)/);
    expect(titlebar).toMatch(/border-radius:\s*0/);
    expect(titlebar).not.toMatch(/var\(--dock-shadow\)/);
    expect(titlebar).toMatch(/inset 0 -1px 0 var\(--border-subtle\)/);

    const statusbar = rule(workspaceCss, '.haru-statusbar');
    expect(statusbar).toMatch(/background:\s*var\(--bg-surface\)/);
    expect(statusbar).toMatch(/border-radius:\s*0/);
    expect(statusbar).not.toMatch(/var\(--dock-shadow\)/);
    expect(statusbar).toMatch(/inset 0 1px 0 var\(--border-subtle\)/);
  });

  it('is full-bleed and divides panes with hairlines, not cards', () => {
    const workspace = rule(workspaceCss, '.haru-workspace');
    expect(workspace).toMatch(/padding:\s*0/);
    expect(workspace).toMatch(/gap:\s*0/);

    expect(workspaceCss).toMatch(/\.haru-shell-pane\s*\{[^}]*box-shadow:\s*none/);
    expect(workspaceCss).toMatch(/\.haru-resize-handle\[data-orientation='horizontal'\]::before/);
    expect(workspaceCss).toMatch(/background:\s*var\(--border-subtle\)/);
  });

  it('renders expanded views over the editor while keeping the header/footer', () => {
    const expanded = rule(workspaceCss, '.haru-expanded-view');
    expect(expanded).toMatch(/position:\s*absolute/);
    expect(expanded).toMatch(/inset:\s*0/);
    expect(expanded).toMatch(/background:\s*var\(--bg-base\)/);
    expect(expanded).toMatch(/z-index:\s*6/);
  });

  it('uses a slim darker settings rail and a centred detail column', () => {
    const rail = rule(settingsCss, '.haru-settings-rail');
    expect(rail).toMatch(/width:\s*236px/);
    expect(rail).toMatch(/background:\s*var\(--bg-deep\)/);
    expect(settingsCss).toMatch(/\.haru-settings-nav-group-label\s*\{/);
    const nav = rule(settingsCss, '.haru-settings-nav');
    expect(nav).toMatch(/box-shadow:\s*none/);
    expect(nav).toMatch(/border-right:\s*none/);
    const detail = rule(settingsCss, '.haru-settings-detail-inner');
    expect(detail).toMatch(/max-width:\s*900px/);
    expect(detail).toMatch(/margin:\s*0 auto/);
    expect(detail).toMatch(/overflow-y:\s*auto/);
    expect(settingsCss).not.toMatch(/\.haru-settings-screen\s*\{[^}]*border:/);
  });

  it('uses 1.5px strokes for the tree and rail icon vocabulary', () => {
    expect(materialIconsSrc).not.toMatch(/strokeWidth=\{1\.8\}/);
    expect(materialIconsSrc.match(/strokeWidth=\{1\.5\}/g)?.length).toBeGreaterThanOrEqual(2);
    expect(leftSidebarSrc).toContain('ActivityBarGroup');
    expect(activityBarSrc).toMatch(/size=\{21\}\s+strokeWidth=\{1\.5\}/);
  });

  it('makes the editor canvas one flat surface with the shell', () => {
    const center = rule(workspaceCss, '.haru-center-pane');
    expect(center).toMatch(/background:\s*var\(--bg-surface\)/);
    const panel = rule(workspaceCss, '.haru-editor-panel');
    expect(panel).toMatch(/padding:\s*0/);
    expect(panel).toMatch(/background:\s*var\(--bg-surface\)/);
    const tab = rule(workspaceCss, '.haru-editor-tab');
    expect(tab).toMatch(/border-radius:\s*0/);
    expect(tab).toMatch(/background:\s*var\(--bg-surface\)/);
    const monacoBg = rule(workspaceCss, '.haru-editor-tab .monaco-editor .margin');
    expect(monacoBg).toMatch(/background-color:\s*var\(--bg-surface\) !important/);

    const rail = rule(workspaceCss, '.haru-sidebar');
    expect(rail).toMatch(/padding:\s*0\.5rem 0/);
    expect(rail).toMatch(/align-items:\s*center/);
    // The merged-panel override must keep the same vertical rhythm.
    expect(rule(workspaceCss, '.haru-tool-panel .haru-sidebar')).toMatch(/padding:\s*0\.5rem 0/);

    const item = rule(workspaceCss, '.haru-sidebar-item');
    expect(item).toMatch(/width:\s*var\(--rail-item\)/);
    expect(tokensCss).toMatch(/--rail-item:\s*2\.75rem/);
  });

  it('keeps the file tree on the sidebar surface, apart from the editor canvas', () => {
    expect(rule(workspaceCss, '.haru-tool-panel')).toMatch(/background:\s*var\(--sidebar-bg\)/);
    expect(rule(workspaceCss, '.haru-side-content')).toMatch(/background:\s*var\(--sidebar-bg\)/);
    expect(rule(workspaceCss, '.haru-center-pane')).toMatch(/background:\s*var\(--bg-surface\)/);
    expect(workspaceCss).toMatch(/\.haru-file-row\[aria-selected='true'\]\s*\{[^}]*color-mix/);
    expect(workspaceCss).toMatch(/\.haru-file-row:hover \.haru-badge/);
  });

  it('keeps the active editor tab a quiet wash instead of a ringed card', () => {
    expect(slidePanelViewerSrc).toContain("background: isActive ? 'var(--overlay-active)' : 'transparent'");
    expect(slidePanelViewerSrc).toContain("boxShadow: 'none'");
  });

  it('marks the current window without a bright ring', () => {
    const current = rule(windowSwitchCss, '.haru-window-switch-item.is-current');
    expect(current).toMatch(/color:\s*var\(--accent\)/);
    expect(current).not.toMatch(/box-shadow/);
  });

  it('keeps a gap between panel toggles and window controls', () => {
    const controls = rule(workspaceCss, '.haru-titlebar .haru-window-controls');
    expect(controls).toMatch(/margin-left:\s*2rem/);
    const windowSwitch = rule(workspaceCss, '.haru-titlebar-right .haru-titlebar-window-switch');
    expect(windowSwitch).toMatch(/margin-right:\s*0\.75rem/);
  });

  it('centres the header search absolutely', () => {
    const wrap = rule(workspaceCss, '.haru-titlebar-search-wrap');
    expect(wrap).toMatch(/position:\s*absolute/);
    expect(wrap).toMatch(/left:\s*50%/);
    expect(wrap).toMatch(/transform:\s*translate\(-50%, -50%\)/);
    expect(wrap).toMatch(/clamp\(11rem, 22vw, 20rem\)/);
  });

  it('places views by type: sidebar-only or full-only', () => {
    expect(appShellSrc).toContain("activePanel === 'database' || activePanel === 'docker'");
    expect(appShellSrc).not.toContain('setPanelMode');
    expect(appShellSrc).toMatch(/fullView && activePanel/);
    // Files quick actions are wired to the tree panel.
    expect(appShellSrc).toContain('haru:new-file');
    expect(appShellSrc).toContain('haru:new-folder');
    expect(appShellSrc).toContain('haru:refresh-file-tree');
  });

  it('keeps the database schema viewer as a first-class mode', () => {
    expect(databasePanelSrc).toContain("import SchemaDiagram from './SchemaDiagram'");
    expect(databasePanelSrc).toContain("useState<'schema' | 'sql'>('schema')");
    expect(databasePanelSrc).toContain('Schema viewer');
  });

  it('keeps a practical expanded-terminal floor without changing collapse or maximize', () => {
    const terminal = appShellSrc.match(/<SplitPanePanel[\s\S]*?id="terminal-panel"[\s\S]*?<\/SplitPanePanel>/)?.[0] ?? '';
    expect(terminal, 'terminal panel is missing').toContain('id="terminal-panel"');
    expect(terminal).toMatch(/collapsedSize=\{0\}/);
    expect(terminal).toMatch(/minSize=\{136\}/);
    expect(terminal).toMatch(/defaultSize=\{200\}/);
    // Fullscreen still expands past the normal floor and restores the dock to 220.
    expect(appShellSrc).toMatch(/terminal\.resize\(Math\.max\(320, total\)\)/);
    expect(appShellSrc).toMatch(/if \(terminalVisible\) terminal\.resize\(220\)/);
  });

  it('keeps the bottom status bar on one line with priority hiding', () => {
    const bar = rule(workspaceCss, '.haru-statusbar');
    expect(bar).toMatch(/flex-wrap:\s*nowrap/);
    expect(bar).toMatch(/overflow:\s*hidden/);
    expect(bar).toMatch(/white-space:\s*nowrap/);
    expect(workspaceCss).toContain('.haru-status-dir');
    expect(workspaceCss).toMatch(/@media \(max-width: 1500px\)\s*\{[\s\S]*?\.haru-status-hints,/);
    expect(workspaceCss).toMatch(/@media \(max-width: 1500px\)\s*\{[\s\S]*?\.haru-status-cached,/);
    expect(workspaceCss).toMatch(/@media \(max-width: 1500px\)\s*\{[\s\S]*?\.haru-status-msgs-sep,/);
    expect(workspaceCss).toMatch(/@media \(max-width: 1280px\)\s*\{[\s\S]*?\.haru-status-shell,/);
    expect(workspaceCss).toMatch(/@media \(max-width: 1000px\)\s*\{[\s\S]*?\.haru-status-indexer,/);
    expect(workspaceCss).toMatch(/@media \(max-width: 1000px\)\s*\{[\s\S]*?\.haru-status-cursor,/);
    expect(workspaceCss).toMatch(/@media \(max-width: 1000px\)\s*\{[\s\S]*?\.haru-statusbar \.haru-status-language\s*\{/);
  });

  it('keeps the Explorer title ahead of its secondary index label', () => {
    const title = rule(workspaceCss, '.haru-section-title');
    expect(title).toMatch(/flex:\s*0 0 auto/);
    expect(title).toMatch(/max-width:\s*85%/);
    const meta = rule(workspaceCss, '.haru-section-meta');
    expect(meta).toMatch(/flex:\s*1 1 auto/);
    const metaText = rule(workspaceCss, '.haru-section-meta-text');
    expect(metaText).toMatch(/text-overflow:\s*ellipsis/);
    expect(metaText).toMatch(/overflow:\s*hidden/);
    expect(projectContextSrc).toContain('className="haru-section-meta-text"');
    expect(workspaceCss).toMatch(/@container side-panel \(max-width: 300px\)[\s\S]*?\.haru-section-meta-text\s*\{\s*display:\s*none/);
  });

  it('makes the IDE hub a full window that shares the agent Home frame', () => {
    const frame = rule(haruCss, '.haru-dashboard-frame');
    expect(frame).toMatch(/border:\s*none/);
    expect(frame).toMatch(/border-radius:\s*0/);
    expect(frame).toMatch(/background:\s*transparent/);
    const dashboard = rule(haruCss, '.haru-dashboard');
    expect(dashboard).toMatch(/overflow:\s*hidden/);
    expect(dashboard).toMatch(/padding:\s*0/);
  });
});

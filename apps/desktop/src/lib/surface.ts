/**
 * Which surface this webview hosts.
 *
 * Each native window hosts exactly one surface: `agent.html` (the ADE) is
 * `agent`, `index.html` (the IDE) is `ide`. The value is derived from the
 * document's own pathname, so it is correct without any cross-window switch.
 *
 * This module is intentionally tiny and React-free: global keyboard handlers,
 * event bridges and tests can ask "is this surface active?" synchronously
 * without subscribing to a store or importing the IDE graph. `setActiveSurface`
 * exists for tests and for a document that wants to override the pathname
 * default; production boot does not need to call it.
 */
export type HaruSurfaceName = 'agent' | 'ide';

function initialSurface(): HaruSurfaceName {
  if (typeof window === 'undefined') return 'agent';
  const pathname = window.location?.pathname ?? '';
  return /agent\.html$/i.test(pathname) ? 'agent' : 'ide';
}

let activeSurface: HaruSurfaceName = initialSurface();

export function getActiveSurface(): HaruSurfaceName {
  return activeSurface;
}

export function setActiveSurface(surface: HaruSurfaceName): void {
  activeSurface = surface;
}

export function isSurfaceActive(surface: HaruSurfaceName): boolean {
  return activeSurface === surface;
}

/**
 * The legacy standalone IDE document (`/` or `/index.html`), not an
 * auxiliary window such as `vanta-viewer.html`. Only this entry owns the IDE
 * surface itself; an auxiliary window must ask the primary agent window.
 */
export function isStandaloneIdeEntry(): boolean {
  if (typeof window === 'undefined') return false;
  return /^\/(?:index\.html)?$/i.test(window.location?.pathname ?? '');
}

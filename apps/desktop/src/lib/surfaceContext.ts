import { createContext, useContext } from 'react';
import type { HaruSurfaceName } from './surface';
import type { OpenProjectPayload } from './windowAgent';

/**
 * In-window surface switch, provided by the primary `agent` window host.
 *
 * A separate IDE window (the legacy `main` entry) has no provider, so
 * WindowSwitch falls back to the cross-window request path there.
 */
export interface SurfaceSwitchApi {
  surface: HaruSurfaceName;
  switchTo(target: HaruSurfaceName, openProject?: OpenProjectPayload): Promise<boolean>;
}

const SurfaceSwitchContext = createContext<SurfaceSwitchApi | null>(null);

export const SurfaceSwitchProvider = SurfaceSwitchContext.Provider;

export function useSurfaceSwitch(): SurfaceSwitchApi | null {
  return useContext(SurfaceSwitchContext);
}

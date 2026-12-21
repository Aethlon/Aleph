import type { LayoutPreset, SurfaceId } from '../types';
import { ADE_LAYOUT } from '../layouts/ade.layout';
import { IDE_LAYOUT } from '../layouts/ide.layout';

/**
 * Minimal typed registry for the two shells and the panels they expose.
 *
 * It is deliberately data-only: descriptors are registered once at module load
 * and read by the shells. Adding a surface or a named panel is a registration,
 * not a new branch in a shell component.
 */

export interface SurfaceDescriptor {
  id: SurfaceId;
  label: string;
  layout: LayoutPreset;
}

export interface PanelDescriptor {
  id: string;
  label: string;
  surface: SurfaceId;
  /** Region (resizable group) the panel belongs to. */
  region: string;
}

function panelKey(surface: SurfaceId, region: string, id: string): string {
  return `${surface}:${region}:${id}`;
}

export class WorkbenchRegistry {
  private readonly surfaces = new Map<SurfaceId, SurfaceDescriptor>();
  private readonly panels = new Map<string, PanelDescriptor>();

  registerSurface(descriptor: SurfaceDescriptor): this {
    this.surfaces.set(descriptor.id, descriptor);
    return this;
  }

  registerPanel(descriptor: PanelDescriptor): this {
    this.panels.set(panelKey(descriptor.surface, descriptor.region, descriptor.id), descriptor);
    return this;
  }

  surface(id: SurfaceId): SurfaceDescriptor | null {
    return this.surfaces.get(id) ?? null;
  }

  listSurfaces(): SurfaceDescriptor[] {
    return [...this.surfaces.values()];
  }

  panel(surface: SurfaceId, region: string, id: string): PanelDescriptor | null {
    return this.panels.get(panelKey(surface, region, id)) ?? null;
  }

  listPanels(surface?: SurfaceId): PanelDescriptor[] {
    const all = [...this.panels.values()];
    return surface ? all.filter((panel) => panel.surface === surface) : all;
  }
}

function registerPreset(registry: WorkbenchRegistry, layout: LayoutPreset): WorkbenchRegistry {
  registry.registerSurface({ id: layout.surface, label: layout.id, layout });
  for (const region of layout.regions) {
    for (const panel of region.panels) {
      registry.registerPanel({
        id: panel.id,
        label: panel.label,
        surface: layout.surface,
        region: region.id,
      });
    }
  }
  return registry;
}

/** The process-wide registry. Both shells share it. */
export const workbenchRegistry = registerPreset(
  registerPreset(new WorkbenchRegistry(), IDE_LAYOUT),
  ADE_LAYOUT,
);

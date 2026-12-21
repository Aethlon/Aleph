/**
 * Shared vocabulary for HARU's workbench.
 *
 * A *surface* is a top-level shell (the IDE or the agent window / ADE). A
 * surface owns one or more *regions* (a resizable panel group). A region owns
 * *panels* (the individual resizable children). Layout presets describe that
 * tree once, so the IDE and the ADE can share the same persistence, registry
 * and navigation infrastructure while keeping different shapes.
 *
 * Everything here is pure data: no React, no DOM, no storage access.
 */

export type SurfaceId = 'ide' | 'agent';

export type Orientation = 'horizontal' | 'vertical';

export type SizeUnit = 'px' | 'percent';

export interface SizeSpec {
  unit: SizeUnit;
  /** Pixels for `px`, a 0-100 share for `percent`. */
  value: number;
}

export interface PanelSpec {
  /** Stable id. It is also the id used by react-resizable-panels. */
  id: string;
  label: string;
  defaultSize?: SizeSpec;
  minSize?: SizeSpec;
  maxSize?: SizeSpec;
  collapsible?: boolean;
  collapsedSize?: SizeSpec;
}

export interface RegionSpec {
  /** Stable group id, e.g. `haru-main-layout`. */
  id: string;
  orientation: Orientation;
  panels: PanelSpec[];
}

export interface LayoutPreset {
  id: string;
  surface: SurfaceId;
  /** Bumped when the persisted layout shape for this preset changes. */
  version: number;
  regions: RegionSpec[];
}

export function px(value: number): SizeSpec {
  return { unit: 'px', value };
}

export function percent(value: number): SizeSpec {
  return { unit: 'percent', value };
}

export function regionById(preset: LayoutPreset, id: string): RegionSpec | undefined {
  return preset.regions.find((region) => region.id === id);
}

export function panelById(region: RegionSpec, id: string): PanelSpec | undefined {
  return region.panels.find((panel) => panel.id === id);
}

/** Panel ids in a region, used to validate a persisted layout. */
export function panelIds(region: RegionSpec): string[] {
  return region.panels.map((panel) => panel.id);
}

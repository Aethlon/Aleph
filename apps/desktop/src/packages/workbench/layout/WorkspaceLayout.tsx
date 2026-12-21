import type { ReactNode } from 'react';
import type { LayoutPreset, RegionSpec } from '../types';

/**
 * Renders a `LayoutPreset` as an ordered stack of regions.
 *
 * It is intentionally a renderer, not a resizable implementation: a region's
 * consumer decides whether it is a `SplitPane`, a CSS column or something else.
 * That keeps one preset usable by the shell (resizable) and by tests or
 * read-only views (plain DOM), and it means adding a region is a preset edit,
 * not a new branch in a shell component.
 */
export interface WorkspaceLayoutProps {
  preset: LayoutPreset;
  /** Render one region. Receives the spec and its index in the preset. */
  renderRegion: (region: RegionSpec, index: number) => ReactNode;
  className?: string;
  /** Per-region wrapper class. */
  regionClassName?: string;
}

export default function WorkspaceLayout({
  preset,
  renderRegion,
  className,
  regionClassName = 'haru-workbench-region',
}: WorkspaceLayoutProps) {
  return (
    <div
      className={`haru-workbench-layout${className ? ` ${className}` : ''}`}
      data-preset={preset.id}
      data-surface={preset.surface}
    >
      {preset.regions.map((region, index) => (
        <div
          key={region.id}
          className={regionClassName}
          data-region={region.id}
          data-orientation={region.orientation}
        >
          {renderRegion(region, index)}
        </div>
      ))}
    </div>
  );
}

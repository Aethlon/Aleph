import type { ComponentProps } from 'react';
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from '../../ui/primitives/resizable';

/**
 * The one split-pane primitive both surfaces use.
 *
 * It is a typed pass-through over `react-resizable-panels` v4 (through the
 * shadcn-style wrapper): the group, its panels and its hairline handles. No
 * layout policy lives here - sizes come from a `LayoutPreset` and persistence
 * from `persistence/layoutStorage` - so the IDE and the ADE can share the
 * mechanics without sharing their geometry.
 */
export type SplitPaneProps = ComponentProps<typeof ResizablePanelGroup>;
export type SplitPanePanelProps = ComponentProps<typeof ResizablePanel>;
export type SplitPaneHandleProps = ComponentProps<typeof ResizableHandle>;

export function SplitPane({ className, ...props }: SplitPaneProps) {
  return <ResizablePanelGroup className={className} {...props} />;
}

export function SplitPanePanel({ className, ...props }: SplitPanePanelProps) {
  return <ResizablePanel className={className} {...props} />;
}

export function SplitPaneHandle({ className, ...props }: SplitPaneHandleProps) {
  return <ResizableHandle className={className} {...props} />;
}

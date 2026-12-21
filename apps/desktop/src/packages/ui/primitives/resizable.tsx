// shadcn-style resizable wrapper, adapted to react-resizable-panels v4 API
// (Group / Panel / Separator). Borderless: the handle is invisible until
// hovered/active, then shows a 3px accent line (opencode resize-handle pattern).
import * as React from "react";
import * as ResizablePrimitive from "react-resizable-panels";

import { cn } from "../../../lib/utils";

type ResizablePanelGroupProps = React.ComponentProps<typeof ResizablePrimitive.Group>;

const ResizablePanelGroup = ({
  className,
  ...props
}: ResizablePanelGroupProps) => (
  <ResizablePrimitive.Group
    className={cn("flex h-full w-full", className)}
    {...props}
  />
);

type ResizablePanelProps = React.ComponentProps<typeof ResizablePrimitive.Panel>;

const ResizablePanel = ({ className, ...props }: ResizablePanelProps) => (
  <ResizablePrimitive.Panel
    className={cn("min-h-0 min-w-0", className)}
    {...props}
  />
);

const ResizableHandle = ({
  orientation = "horizontal",
  className,
  ...props
}: React.ComponentProps<typeof ResizablePrimitive.Separator> & {
  orientation?: "horizontal" | "vertical";
}) => (
  <ResizablePrimitive.Separator
    data-orientation={orientation}
    className={cn(
      "haru-resize-handle group relative flex items-center justify-center",
      "bg-[var(--border-subtle)] transition-colors duration-150 touch-none",
      "data-[orientation=vertical]:h-px data-[orientation=vertical]:w-full data-[orientation=vertical]:cursor-row-resize",
      "data-[orientation=horizontal]:h-full data-[orientation=horizontal]:w-px data-[orientation=horizontal]:cursor-col-resize",
      "hover:bg-[color-mix(in_srgb,var(--accent)_55%,transparent)]",
      "active:bg-[color-mix(in_srgb,var(--accent)_80%,transparent)]",
      "focus-visible:outline-none",
      className,
    )}
    {...props}
  >
    <span
      data-orientation={orientation}
      className={cn(
        "haru-resize-indicator rounded-full bg-transparent transition-colors duration-150",
        "group-hover:bg-[color-mix(in_srgb,var(--accent)_55%,transparent)]",
        "group-active:bg-[color-mix(in_srgb,var(--accent)_80%,transparent)]",
        "data-[orientation=vertical]:h-[2px] data-[orientation=vertical]:w-10",
        "data-[orientation=horizontal]:h-10 data-[orientation=horizontal]:w-[2px]",
      )}
    />
  </ResizablePrimitive.Separator>
);

export { ResizablePanelGroup, ResizablePanel, ResizableHandle };

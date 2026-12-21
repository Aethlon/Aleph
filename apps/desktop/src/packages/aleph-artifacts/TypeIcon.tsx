import type { Icon } from '@phosphor-icons/react';
import {
  BrowserIcon,
  ChartBarIcon,
  CubeIcon,
  FileTextIcon,
  FlowArrowIcon,
  PencilSimpleLineIcon,
  NotebookIcon,
  SquaresFourIcon,
  WrenchIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import type { ArtifactType } from '../../lib/api/artifacts';

const TYPE_ICONS: Record<ArtifactType, Icon> = {
  canvas: SquaresFourIcon,
  prototype: BrowserIcon,
  visualization: ChartBarIcon,
  notebook: NotebookIcon,
  workflow: FlowArrowIcon,
  tool: WrenchIcon,
  document: FileTextIcon,
  excalidraw: PencilSimpleLineIcon,
  custom: CubeIcon,
};

export function TypeIcon({
  type,
  size = 16,
  strokeWidth = 1.6,
}: {
  type: ArtifactType;
  size?: number;
  strokeWidth?: number;
}) {
  return (
    <PhosphorIcon
      icon={TYPE_ICONS[type] ?? CubeIcon}
      size={size}
      strokeWidth={strokeWidth}
      color="currentColor"
    />
  );
}

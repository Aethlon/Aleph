import type { ArtifactDetail } from '../../lib/api/artifacts';

export interface RendererProps {
  artifact: ArtifactDetail;
  source: string;
  state: Record<string, unknown>;
  readOnly: boolean;
  saving: boolean;
  onChangeSource: (value: string) => void;
  onSaveSource: () => void | Promise<void>;
  onSaveState: (nextState: Record<string, unknown>) => void | Promise<void>;
}

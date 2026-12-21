import { describe, expect, it, vi } from 'vitest';

// The barrel re-exports the trace status components, which reach monacoSetup ->
// the real monaco-editor entry. jsdom cannot load it (clipboard probes), so the
// setup seam is stubbed for this import-surface test only.
vi.mock('../../../lib/editor/monacoSetup', () => ({
  extForName: () => 'txt',
}));

import * as agentUi from '../index';

// Every component that landed in this wave must be reachable from the package
// barrel, not only from its deep file path. A missing re-export is invisible to
// tsc when call sites still import deeply, so this pins the public surface.
const LANDED_COMPONENTS = [
  'ConversationCanvas',
  'TranscriptState',
  'CopyMessage',
  'ComposerTextarea',
  'ReasoningHeader',
  'ReasoningBody',
  'ReasoningCollapse',
  'ToolDiff',
  'BrowserScreenshot',
  'ToolCallHeader',
  'SubagentProgress',
  'DagRow',
  'CheckpointBar',
  'CheckpointList',
  'CheckpointRestore',
  'CheckpointBadge',
  'CheckpointDiff',
  'ArtifactList',
  'ArtifactPreview',
  'ArtifactActions',
  'ContextMeter',
  'ContextUsage',
  'ContextLegend',
  'ContextWarning',
  'AttachmentChip',
  'AttachmentList',
  'AttachmentPreview',
  'QuoteCard',
  'SuggestionRunner',
] as const;

describe('@haru/agent-ui barrel', () => {
  it('exports every newly landed component', () => {
    const barrel = agentUi as unknown as Record<string, unknown>;
    for (const name of LANDED_COMPONENTS) {
      expect(barrel[name], name).toBeTypeOf('function');
    }
  });
});

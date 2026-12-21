/**
 * @haru/agent-ui inventory registry.
 *
 * Every agent-UI name the product knows about appears exactly once, mapped to
 * the file that owns it and an honest status:
 *
 *  - `exists`  the canonical implementation lives inside this package;
 *  - `alias`   the name resolves to an existing module (a shim, a named export
 *              in another file, or a surface composition that has not moved);
 *  - `missing` no implementation yet - `MISSING.md` explains what is absent.
 *
 * The registry is data, not a stub factory: a `missing` entry does not create a
 * file. Paths are relative to `frontend/src`.
 */

export type AgentUiStatus = 'exists' | 'alias' | 'missing';

export type AgentUiArea =
  | 'conversation'
  | 'transcript'
  | 'composer'
  | 'message'
  | 'reasoning'
  | 'trace'
  | 'tool-call'
  | 'subagent'
  | 'approval'
  | 'checkpoint'
  | 'artifacts'
  | 'model-picker'
  | 'context-meter'
  | 'attachments'
  | 'suggestions';

export interface AgentUiInventoryEntry {
  name: string;
  area: AgentUiArea;
  /** Module that owns the name, or null when nothing exists yet. */
  file: string | null;
  status: AgentUiStatus;
  note?: string;
}

export const AGENT_UI_INVENTORY: readonly AgentUiInventoryEntry[] = [
  // conversation
  { name: 'ConversationView', area: 'conversation', file: 'agent-window/canvas/ConversationView.tsx', status: 'alias', note: 'ADE composition; loop logic is out of package scope.' },
  { name: 'ChatMinimap', area: 'conversation', file: 'packages/agent-ui/conversation/ChatMinimap.tsx', status: 'exists' },
  { name: 'ThreadHeader', area: 'conversation', file: 'packages/agent-ui/subagent/TaskSections.tsx', status: 'alias' },
  { name: 'ThreadFooter', area: 'conversation', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'ScrollToLatest', area: 'conversation', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'QueueList', area: 'conversation', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'EmptyThread', area: 'conversation', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'ConversationCanvas', area: 'conversation', file: 'packages/agent-ui/conversation/ConversationCanvas.tsx', status: 'exists' },

  // transcript
  { name: 'ThreadTranscript', area: 'transcript', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'exists' },
  { name: 'MessageList', area: 'transcript', file: 'components/agentic/MessageList.tsx', status: 'alias', note: 'Legacy store-backed list; not yet rebased on the canonical thread.' },
  { name: 'TranscriptRow', area: 'transcript', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'DateDivider', area: 'transcript', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'TypingIndicator', area: 'transcript', file: 'components/agentic/Shimmer.tsx', status: 'alias' },
  { name: 'LiveText', area: 'transcript', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'TranscriptAlert', area: 'transcript', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'TranscriptEmpty', area: 'transcript', file: 'packages/agent-ui/transcript/ThreadTranscript.tsx', status: 'alias' },
  { name: 'TranscriptState', area: 'transcript', file: 'packages/agent-ui/transcript/TranscriptState.tsx', status: 'exists' },

  // composer
  { name: 'CommandInputWidget', area: 'composer', file: 'packages/agent-ui/composer/CommandInputWidget.tsx', status: 'exists' },
  { name: 'QuestionWidget', area: 'composer', file: 'packages/agent-ui/composer/QuestionWidget.tsx', status: 'exists' },
  { name: 'ModelPicker', area: 'composer', file: 'packages/agent-ui/composer/ModelPicker.tsx', status: 'exists' },
  { name: 'ThinkingPicker', area: 'composer', file: 'packages/agent-ui/composer/ThinkingPicker.tsx', status: 'exists' },
  { name: 'ComposerShell', area: 'composer', file: 'agent-window/composer/ComposerShell.tsx', status: 'alias', note: 'ADE composition; imports the package controls.' },
  { name: 'SlashActions', area: 'composer', file: 'packages/agent-ui/composer/useSlashActions.ts', status: 'exists' },
  { name: 'MentionEngine', area: 'composer', file: 'packages/agent-ui/composer/useMentions.ts', status: 'exists' },
  { name: 'ContextPills', area: 'composer', file: 'packages/agent-ui/composer/useMentions.ts', status: 'alias' },
  { name: 'SendButton', area: 'composer', file: 'packages/agent-ui/composer/CommandInputWidget.tsx', status: 'alias' },
  { name: 'StopButton', area: 'composer', file: 'packages/agent-ui/composer/CommandInputWidget.tsx', status: 'alias' },
  { name: 'ComposerFeedback', area: 'composer', file: 'packages/agent-ui/composer/CommandInputWidget.tsx', status: 'alias' },
  { name: 'ComposerTextarea', area: 'composer', file: 'packages/agent-ui/composer/ComposerTextarea.tsx', status: 'exists' },

  // message
  { name: 'ErrorMessageCard', area: 'message', file: 'packages/agent-ui/message/ErrorMessageCard.tsx', status: 'exists' },
  { name: 'MessageBubble', area: 'message', file: 'components/message.tsx', status: 'alias' },
  { name: 'UserMessage', area: 'message', file: 'components/message.tsx', status: 'alias' },
  { name: 'AssistantMessage', area: 'message', file: 'components/message.tsx', status: 'alias' },
  { name: 'SystemMessage', area: 'message', file: 'components/message.tsx', status: 'alias' },
  { name: 'MessageMeta', area: 'message', file: 'components/message.tsx', status: 'alias' },
  { name: 'MessageActions', area: 'message', file: 'components/message.tsx', status: 'alias' },
  { name: 'CopyMessage', area: 'message', file: 'packages/agent-ui/message/CopyMessage.tsx', status: 'exists', note: 'Chat keeps one copy action at the end of the final turn.' },

  // reasoning
  { name: 'ReasoningTrace', area: 'reasoning', file: 'packages/agent-ui/reasoning/trace.ts', status: 'exists' },
  { name: 'ThinkingShimmer', area: 'reasoning', file: 'components/agentic/Shimmer.tsx', status: 'alias' },
  { name: 'ThinkingLevel', area: 'reasoning', file: 'packages/agent-ui/composer/ThinkingPicker.tsx', status: 'alias' },
  { name: 'ReasoningHeader', area: 'reasoning', file: 'packages/agent-ui/reasoning/ReasoningHeader.tsx', status: 'exists' },
  { name: 'ReasoningBody', area: 'reasoning', file: 'packages/agent-ui/reasoning/ReasoningBody.tsx', status: 'exists' },
  { name: 'ReasoningCollapse', area: 'reasoning', file: 'packages/agent-ui/reasoning/ReasoningCollapse.tsx', status: 'exists' },

  // trace
  { name: 'RunStatus', area: 'trace', file: 'packages/agent-ui/trace/RunStatus.tsx', status: 'exists' },
  { name: 'BottomStatus', area: 'trace', file: 'packages/agent-ui/trace/BottomStatus.tsx', status: 'exists' },
  { name: 'RunFeedback', area: 'trace', file: 'packages/agent-ui/trace/RunFeedback.tsx', status: 'exists' },
  { name: 'RunStatusLine', area: 'trace', file: 'packages/agent-ui/trace/RunStatus.tsx', status: 'alias' },
  { name: 'RunRecovery', area: 'trace', file: 'packages/agent-ui/trace/RunStatus.tsx', status: 'alias' },
  { name: 'RuntimeChip', area: 'trace', file: 'packages/agent-ui/trace/BottomStatus.tsx', status: 'alias' },
  { name: 'IndexingChip', area: 'trace', file: 'packages/agent-ui/trace/BottomStatus.tsx', status: 'alias' },
  { name: 'DiagnosticsChip', area: 'trace', file: 'packages/agent-ui/trace/BottomStatus.tsx', status: 'alias' },
  { name: 'AgentCountChip', area: 'trace', file: 'packages/agent-ui/trace/BottomStatus.tsx', status: 'alias' },

  // tool-call
  { name: 'ExecutionEvent', area: 'tool-call', file: 'packages/agent-ui/tool-call/events.ts', status: 'exists' },
  { name: 'ToolCall', area: 'tool-call', file: 'packages/agent-ui/tool-call/events.ts', status: 'alias' },
  { name: 'ToolCallStatus', area: 'tool-call', file: 'packages/agent-ui/tool-call/events.ts', status: 'alias' },
  { name: 'ToolResult', area: 'tool-call', file: 'packages/agent-ui/tool-call/events.ts', status: 'alias' },
  { name: 'ToolError', area: 'tool-call', file: 'packages/agent-ui/tool-call/events.ts', status: 'alias' },
  { name: 'CommandOutput', area: 'tool-call', file: 'packages/agent-ui/tool-call/events.ts', status: 'alias' },
  { name: 'ToolDiff', area: 'tool-call', file: 'packages/agent-ui/tool-call/ToolDiff.tsx', status: 'exists' },
  { name: 'BrowserScreenshot', area: 'tool-call', file: 'packages/agent-ui/tool-call/BrowserScreenshot.tsx', status: 'exists' },
  { name: 'ToolCallHeader', area: 'tool-call', file: 'packages/agent-ui/tool-call/ToolCallHeader.tsx', status: 'exists' },

  // subagent
  { name: 'TaskSections', area: 'subagent', file: 'packages/agent-ui/subagent/TaskSections.tsx', status: 'exists' },
  { name: 'TaskCard', area: 'subagent', file: 'packages/agent-ui/subagent/TaskSections.tsx', status: 'alias' },
  { name: 'TaskStatusIcon', area: 'subagent', file: 'packages/agent-ui/subagent/TaskSections.tsx', status: 'alias' },
  { name: 'TaskSummary', area: 'subagent', file: 'packages/agent-ui/subagent/TaskSections.tsx', status: 'alias' },
  { name: 'SubagentProgress', area: 'subagent', file: 'packages/agent-ui/subagent/SubagentProgress.tsx', status: 'exists' },
  { name: 'DagRow', area: 'subagent', file: 'packages/agent-ui/subagent/DagRow.tsx', status: 'exists' },

  // approval
  { name: 'ToolApproval', area: 'approval', file: 'packages/agent-ui/approval/ToolApproval.tsx', status: 'exists' },
  { name: 'ApprovalRow', area: 'approval', file: 'packages/agent-ui/approval/ToolApproval.tsx', status: 'exists' },
  { name: 'ApprovalQueue', area: 'approval', file: 'packages/agent-ui/approval/ToolApproval.tsx', status: 'exists' },
  { name: 'ApprovalState', area: 'approval', file: 'packages/agent-ui/approval/state.ts', status: 'exists' },
  { name: 'ApprovalDiff', area: 'approval', file: 'packages/agent-ui/approval/ToolApproval.tsx', status: 'alias' },
  { name: 'ApprovalBadge', area: 'approval', file: 'packages/agent-ui/approval/ToolApproval.tsx', status: 'alias' },

  // checkpoint
  { name: 'CheckpointBar', area: 'checkpoint', file: 'packages/agent-ui/checkpoint/CheckpointBar.tsx', status: 'exists' },
  { name: 'CheckpointList', area: 'checkpoint', file: 'packages/agent-ui/checkpoint/CheckpointList.tsx', status: 'exists' },
  { name: 'CheckpointRestore', area: 'checkpoint', file: 'packages/agent-ui/checkpoint/CheckpointRestore.tsx', status: 'exists' },
  { name: 'CheckpointBadge', area: 'checkpoint', file: 'packages/agent-ui/checkpoint/CheckpointBadge.tsx', status: 'exists' },
  { name: 'CheckpointDiff', area: 'checkpoint', file: 'packages/agent-ui/checkpoint/CheckpointDiff.tsx', status: 'exists' },

  // artifacts
  { name: 'ChangedFiles', area: 'artifacts', file: 'packages/agent-ui/artifacts/ChangedFiles.tsx', status: 'exists' },
  { name: 'ArtifactCard', area: 'artifacts', file: 'packages/agent-ui/artifacts/ChangedFiles.tsx', status: 'alias' },
  { name: 'ArtifactList', area: 'artifacts', file: 'packages/agent-ui/artifacts/ArtifactList.tsx', status: 'exists' },
  { name: 'ArtifactPreview', area: 'artifacts', file: 'packages/agent-ui/artifacts/ArtifactPreview.tsx', status: 'exists' },
  { name: 'ArtifactActions', area: 'artifacts', file: 'packages/agent-ui/artifacts/ArtifactActions.tsx', status: 'exists' },

  // model-picker
  { name: 'ModelTrigger', area: 'model-picker', file: 'packages/agent-ui/composer/ModelPicker.tsx', status: 'alias' },
  { name: 'ModelList', area: 'model-picker', file: 'packages/agent-ui/composer/ModelPicker.tsx', status: 'alias' },
  { name: 'ModelGroup', area: 'model-picker', file: 'packages/agent-ui/composer/ModelPicker.tsx', status: 'alias' },
  { name: 'ModelOption', area: 'model-picker', file: 'packages/agent-ui/composer/ModelPicker.tsx', status: 'alias' },
  { name: 'ProviderBadge', area: 'model-picker', file: 'components/settings/ProviderMark.tsx', status: 'alias' },

  // context-meter
  { name: 'ContextMeter', area: 'context-meter', file: 'packages/agent-ui/context-meter/ContextMeter.tsx', status: 'exists' },
  { name: 'ContextUsage', area: 'context-meter', file: 'packages/agent-ui/context-meter/ContextUsage.tsx', status: 'exists' },
  { name: 'ContextLegend', area: 'context-meter', file: 'packages/agent-ui/context-meter/ContextLegend.tsx', status: 'exists' },
  { name: 'ContextWarning', area: 'context-meter', file: 'packages/agent-ui/context-meter/ContextWarning.tsx', status: 'exists' },

  // attachments
  { name: 'AttachmentChip', area: 'attachments', file: 'packages/agent-ui/attachments/AttachmentChip.tsx', status: 'exists' },
  { name: 'AttachmentList', area: 'attachments', file: 'packages/agent-ui/attachments/AttachmentList.tsx', status: 'exists' },
  { name: 'AttachmentPreview', area: 'attachments', file: 'packages/agent-ui/attachments/AttachmentPreview.tsx', status: 'exists' },
  { name: 'QuoteCard', area: 'attachments', file: 'packages/agent-ui/attachments/QuoteCard.tsx', status: 'exists' },

  // suggestions
  { name: 'ChatSuggestions', area: 'suggestions', file: 'packages/agent-ui/suggestions/chatSuggestions.tsx', status: 'exists' },
  { name: 'SuggestionChip', area: 'suggestions', file: 'packages/agent-ui/suggestions/chatSuggestions.tsx', status: 'alias' },
  { name: 'EmptyExamples', area: 'suggestions', file: 'packages/agent-ui/suggestions/chatSuggestions.tsx', status: 'alias' },
  { name: 'SuggestionRunner', area: 'suggestions', file: 'packages/agent-ui/suggestions/SuggestionRunner.tsx', status: 'exists' },
] as const;

export type AgentUiCounts = Record<AgentUiStatus, number>;

export function agentUiCounts(
  inventory: readonly AgentUiInventoryEntry[] = AGENT_UI_INVENTORY,
): AgentUiCounts {
  const counts: AgentUiCounts = { exists: 0, alias: 0, missing: 0 };
  for (const entry of inventory) counts[entry.status] += 1;
  return counts;
}

const BY_NAME = new Map(AGENT_UI_INVENTORY.map((entry) => [entry.name, entry]));

export function getAgentUiEntry(name: string): AgentUiInventoryEntry | undefined {
  return BY_NAME.get(name);
}

export function agentUiByStatus(status: AgentUiStatus): AgentUiInventoryEntry[] {
  return AGENT_UI_INVENTORY.filter((entry) => entry.status === status);
}

export function agentUiByArea(area: AgentUiArea): AgentUiInventoryEntry[] {
  return AGENT_UI_INVENTORY.filter((entry) => entry.area === area);
}

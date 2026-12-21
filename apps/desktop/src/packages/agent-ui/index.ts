/**
 * `@haru/agent-ui` - the shared agent interface: transcript, composer, tools,
 * approvals, reasoning, traces and run status.
 *
 * This is a logical package inside the single `haru` frontend package, imported
 * relatively (no `@/` alias). Old paths under `components/agentic`,
 * `components/composer` and `agent-window/canvas` are re-export shims.
 */

// transcript
export { default as ThreadTranscript } from './transcript/ThreadTranscript';

// composer + controls
export { default as CommandInputWidget } from './composer/CommandInputWidget';
export { default as QuestionWidget } from './composer/QuestionWidget';
export * from './composer';

// approval
export { ApprovalRow, ToolApprovalQueue } from './approval/ToolApproval';
export * from './approval/state';

// message
export { default as ErrorMessageCard, classifyError, cleanErrorText } from './message/ErrorMessageCard';

// trace / run status
export { default as BottomStatus } from './trace/BottomStatus';
export { default as RunStatus, readRunRecovery } from './trace/RunStatus';
export type { RunRecovery } from './trace/RunStatus';
export { default as RunFeedback } from './trace/RunFeedback';

// runtime events (ARK/Core timeline shared by the ADE and the IDE transcript)
export { default as RuntimeTimeline } from './trace/RuntimeTimeline';
export { default as QualityGateCard } from './trace/QualityGateCard';
export * from './events';

// subagent tasks
export { default as TaskSections } from './subagent/TaskSections';

// artifacts
export { default as ChangedFiles } from './artifacts/ChangedFiles';
export type { ChangedFile, ChangedFileStats } from './artifacts/ChangedFiles';

// conversation
export { default as ChatMinimap } from './conversation/ChatMinimap';
export type { ChatMinimapMessage } from './conversation/ChatMinimap';

// suggestions
export { CHAT_SUGGESTIONS } from './suggestions/chatSuggestions';
export type { ChatSuggestion } from './suggestions/chatSuggestions';

// conversation, transcript and message pieces
export { default as ConversationCanvas } from './conversation/ConversationCanvas';
export { default as TranscriptState } from './transcript/TranscriptState';
export { default as CopyMessage } from './message/CopyMessage';

// composer textarea
export { default as ComposerTextarea } from './composer/ComposerTextarea';

// reasoning
export { default as ReasoningHeader } from './reasoning/ReasoningHeader';
export { default as ReasoningBody } from './reasoning/ReasoningBody';
export { default as ReasoningCollapse } from './reasoning/ReasoningCollapse';

// tool-call visuals
export { default as ToolDiff } from './tool-call/ToolDiff';
export { default as BrowserScreenshot } from './tool-call/BrowserScreenshot';
export { default as ToolCallHeader } from './tool-call/ToolCallHeader';

// sub-agent progress
export { default as SubagentProgress } from './subagent/SubagentProgress';
export { default as DagRow } from './subagent/DagRow';

// checkpoints
export { default as CheckpointBar } from './checkpoint/CheckpointBar';
export { default as CheckpointList } from './checkpoint/CheckpointList';
export { default as CheckpointRestore } from './checkpoint/CheckpointRestore';
export { default as CheckpointBadge } from './checkpoint/CheckpointBadge';
export { default as CheckpointDiff } from './checkpoint/CheckpointDiff';

// artifacts
export { default as ArtifactList } from './artifacts/ArtifactList';
export { default as ArtifactPreview } from './artifacts/ArtifactPreview';
export { default as ArtifactActions } from './artifacts/ArtifactActions';

// context meter
export { default as ContextMeter } from './context-meter/ContextMeter';
export { default as ContextUsage } from './context-meter/ContextUsage';
export { default as ContextLegend } from './context-meter/ContextLegend';
export { default as ContextWarning } from './context-meter/ContextWarning';

// attachments
export { default as AttachmentChip } from './attachments/AttachmentChip';
export { default as AttachmentList } from './attachments/AttachmentList';
export { default as AttachmentPreview } from './attachments/AttachmentPreview';
export { default as QuoteCard } from './attachments/QuoteCard';

// suggestion runner
export { default as SuggestionRunner } from './suggestions/SuggestionRunner';

// typed contracts
export * from './tool-call/events';
export * from './reasoning/trace';

// inventory
export * from './registry';

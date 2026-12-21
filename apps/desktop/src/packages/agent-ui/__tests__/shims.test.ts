import { describe, expect, it } from 'vitest';

// Canonical modules.
import ThreadTranscript from '../transcript/ThreadTranscript';
import ErrorMessageCard from '../message/ErrorMessageCard';
import ChangedFiles from '../artifacts/ChangedFiles';
import ChatMinimap from '../conversation/ChatMinimap';
import { CHAT_SUGGESTIONS } from '../suggestions/chatSuggestions';
import ModelPicker from '../composer/ModelPicker';
import ThinkingPicker from '../composer/ThinkingPicker';
import RunFeedback from '../trace/RunFeedback';

// Old paths - each is a shim now.
import ThreadTranscriptShim from '../../../components/agentic/thread/ThreadTranscript';
import ErrorMessageCardShim from '../../../components/agentic/ErrorMessageCard';
import ChangedFilesShim from '../../../agent-window/canvas/ChangedFiles';
import ChatMinimapShim from '../../../agent-window/canvas/ChatMinimap';
import { CHAT_SUGGESTIONS as CHAT_SUGGESTIONS_SHIM } from '../../../components/agentic/chatSuggestions';
import ModelPickerShim from '../../../components/composer/ModelPicker';
import ThinkingPickerShim from '../../../components/composer/ThinkingPicker';
import RunFeedbackShim from '../../../agent-window/canvas/RunFeedback';

describe('old paths are re-export shims', () => {
  it('resolve to the same module identity', () => {
    expect(ThreadTranscriptShim).toBe(ThreadTranscript);
    expect(ErrorMessageCardShim).toBe(ErrorMessageCard);
    expect(ChangedFilesShim).toBe(ChangedFiles);
    expect(ChatMinimapShim).toBe(ChatMinimap);
    expect(CHAT_SUGGESTIONS_SHIM).toBe(CHAT_SUGGESTIONS);
    expect(ModelPickerShim).toBe(ModelPicker);
    expect(ThinkingPickerShim).toBe(ThinkingPicker);
    expect(RunFeedbackShim).toBe(RunFeedback);
  });
});

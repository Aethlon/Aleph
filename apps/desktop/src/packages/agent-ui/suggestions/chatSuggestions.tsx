import type { Icon } from '@phosphor-icons/react';
import {
  ChatCircleDotsIcon,
  CodeIcon,
  GitCommitIcon,
  MagnifyingGlassIcon,
} from '@phosphor-icons/react';

/** Lightweight empty-thread examples shared by the IDE chat surfaces. */
export interface ChatSuggestion {
  label: string;
  prompt: string;
  icon: Icon;
}

export const CHAT_SUGGESTIONS: ChatSuggestion[] = [
  { label: 'Explain project', prompt: 'Explain the architecture of this project', icon: MagnifyingGlassIcon },
  { label: 'Find TODOs', prompt: 'Find every TODO in the codebase and group them by module', icon: ChatCircleDotsIcon },
  { label: 'Commit msg', prompt: 'Check git status and write a commit message for my changes', icon: GitCommitIcon },
  { label: 'Trace chat data', prompt: 'Where does the chat panel get its data, and how does it render a message?', icon: CodeIcon },
];

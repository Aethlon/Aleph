import { create } from 'zustand';

/**
 * Small view-model shared by the IDE chrome (status bar) and the chat pane.
 *
 * It is deliberately not a transcript store: the canonical hook owns the one
 * thread read, and publishes only the count/run state the chrome needs. Keeping
 * it out of `pilotChatHistory` means the status bar cannot drift back into a
 * second history.
 */
interface ThreadActivityState {
  projectDir: string | null;
  threadId: string | null;
  messageCount: number;
  running: boolean;
  publish: (
    projectDir: string | null,
    threadId: string | null,
    messageCount: number,
    running: boolean,
  ) => void;
  clear: (projectDir?: string | null) => void;
}

export const useThreadActivity = create<ThreadActivityState>((set) => ({
  projectDir: null,
  threadId: null,
  messageCount: 0,
  running: false,
  publish: (projectDir, threadId, messageCount, running) => {
    set((state) =>
      state.projectDir === projectDir &&
      state.threadId === threadId &&
      state.messageCount === messageCount &&
      state.running === running
        ? state
        : { projectDir, threadId, messageCount, running },
    );
  },
  clear: (projectDir) => {
    set((state) =>
      projectDir !== undefined && state.projectDir !== projectDir
        ? state
        : { projectDir: null, threadId: null, messageCount: 0, running: false },
    );
  },
}));

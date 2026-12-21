import { registerComposerAction } from './useSlashActions';

let registered = false;

/** Register the built-in `/schedule` command once for both regular chat and agent window composers. */
export function ensureScheduleSlashAction(): void {
  if (registered) return;
  registered = true;
  registerComposerAction({
    id: 'schedule',
    title: '/schedule',
    description: 'Schedule a recurring, daily, or regular-chat triggered task',
    source: 'builtin',
    run: ({ input, setInput }) => {
      const updated = input.replace(/\/[\w-]*$/, '/schedule every 30m ');
      setInput(updated);
    },
  });
}

ensureScheduleSlashAction();

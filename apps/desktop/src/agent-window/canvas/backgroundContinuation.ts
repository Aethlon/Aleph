/**
 * Internal wake-up prompt used when a background command settles while its
 * thread is idle. The marker keeps the model's instruction intact while the
 * transcript renders the turn as a notice instead of a user-authored prompt.
 */
export const BACKGROUND_UPDATE_PREFIX = 'Background update from HARU:';

export function isBackgroundUpdate(content: string): boolean {
  return content.trimStart().startsWith(BACKGROUND_UPDATE_PREFIX);
}

/** The notice title (`Background command completed`, `... failed`, ...). */
export function backgroundUpdateLabel(content: string): string {
  const notice = content.split('\n\n')[1]?.split('\n')[0]?.trim();
  return notice || 'The agent was woken to review the result.';
}

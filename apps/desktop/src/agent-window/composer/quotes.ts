/**
 * Composer quote helpers.
 *
 * A quote is structured state while the prompt is being written and Markdown
 * only at send time, so the same excerpt can be edited/removed without
 * re-parsing the textarea. Kept outside the component so the send rule is
 * testable without mounting the whole Tauri-backed composer.
 */

export interface ComposerQuote {
  id: string;
  text: string;
  comment: string;
}

/** Render the saved quote drafts as the blockquote prefix of a prompt. */
export function buildQuoteBlock(drafts: ComposerQuote[]): string {
  return drafts
    .map((draft) => {
      const lines = draft.text
        .split(/\r?\n/)
        .map((line) => `> ${line}`)
        .join('\n');
      const comment = draft.comment.trim();
      return comment ? `${lines}\n\n${comment}` : lines;
    })
    .join('\n\n');
}

/**
 * A quote alone is context, not an instruction. Enter must keep it in the
 * composer instead of sending a message that only repeats the user's own
 * selection back to the agent.
 */
export function shouldHoldQuoteOnly(text: string, attachmentCount: number, quoteCount: number): boolean {
  return text.trim().length === 0 && attachmentCount === 0 && quoteCount > 0;
}

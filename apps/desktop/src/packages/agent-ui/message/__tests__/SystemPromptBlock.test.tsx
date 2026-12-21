import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import SystemPromptBlock, {
  estimatePromptTokens,
  looksLikeSystemPrompt,
} from '../SystemPromptBlock';

afterEach(() => cleanup());

const PROMPT = [
  'You are HARU, an expert developer working inside a project checkout.',
  '',
  '## Rules',
  '- Read before you write.',
  '- Keep the transcript quiet.',
  '',
  '## Output',
  'Answer in plain sentences.',
].join('\n');

describe('SystemPromptBlock', () => {
  it('renders a quiet header with the title and a character/token count', () => {
    render(<SystemPromptBlock text={PROMPT} />);
    expect(screen.getByText('System prompt')).toBeTruthy();
    expect(
      screen.getByText(`${PROMPT.length.toLocaleString()} chars · ~${estimatePromptTokens(PROMPT).toLocaleString()} tokens`),
    ).toBeTruthy();
    expect(screen.getByRole('button', { name: /^System prompt/ })).toHaveAttribute(
      'aria-expanded',
      'false',
    );
  });

  it('expands to the verbatim prompt in one soft-wrapped pre', async () => {
    const user = userEvent.setup();
    render(<SystemPromptBlock text={PROMPT} />);
    await user.click(screen.getByRole('button', { name: /^System prompt/ }));
    expect(screen.getByRole('button', { name: /^System prompt/ })).toHaveAttribute(
      'aria-expanded',
      'true',
    );
    const pre = screen.getByText(
      (_, element) => element?.tagName === 'PRE' && element.textContent === PROMPT,
    );
    expect(pre).toBeInTheDocument();
    expect(pre.className).toContain('haru-system-prompt-text');
  });

  it('copies the whole prompt and reports the outcome', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });

    render(<SystemPromptBlock text={PROMPT} />);
    await user.click(screen.getByRole('button', { name: /Copy system prompt/i }));
    expect(writeText).toHaveBeenCalledWith(PROMPT);
    await waitFor(() => expect(screen.getByText('Copied')).toBeTruthy());
  });

  it('counts tokens with the same rough ratio used elsewhere', () => {
    expect(estimatePromptTokens('')).toBe(0);
    expect(estimatePromptTokens('abcd')).toBe(1);
    expect(estimatePromptTokens('a'.repeat(401))).toBe(101);
  });
});

describe('looksLikeSystemPrompt', () => {
  it('accepts an explicit title', () => {
    expect(looksLikeSystemPrompt('System prompt', 'short')).toBe(true);
    expect(looksLikeSystemPrompt('System message', '')).toBe(true);
  });

  it('accepts a long instruction-shaped body', () => {
    expect(looksLikeSystemPrompt(undefined, PROMPT.repeat(4))).toBe(true);
  });

  it('rejects short notices and long prose that is not instructions', () => {
    expect(looksLikeSystemPrompt('Background activity', 'Finished 1 shell.')).toBe(false);
    const prose = Array.from(
      { length: 30 },
      (_, index) => `Paragraph ${index} explains what the parser does with quoted strings.`,
    ).join('\n');
    expect(looksLikeSystemPrompt(undefined, prose)).toBe(false);
  });
});

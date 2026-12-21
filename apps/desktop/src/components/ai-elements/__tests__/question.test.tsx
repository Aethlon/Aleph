import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { QuestionCard, extractQuestionSpec, parseQuestionSpec } from '../question';
import { Markdown } from '../../chat/render-markdown';

describe('parseQuestionSpec', () => {
  it('still accepts the original single-question shape', () => {
    expect(
      parseQuestionSpec('{"question":"Which DB?","options":["SQLite","Postgres"]}'),
    ).toEqual({
      questions: [
        { question: 'Which DB?', options: ['SQLite', 'Postgres'], multiSelect: false },
      ],
      header: undefined,
    });
  });

  it('accepts several questions, including a multi-select one', () => {
    const spec = parseQuestionSpec(JSON.stringify({
      header: 'Release',
      questions: [
        { question: 'Which channel?', options: ['Stable', 'Beta'] },
        { question: 'Which checks?', options: ['Lint', 'Tests'], multiSelect: true },
      ],
    }));
    expect(spec?.header).toBe('Release');
    expect(spec?.questions).toHaveLength(2);
    expect(spec?.questions[1].question).toBe('Which checks?');
    expect(spec?.questions[1].multiSelect).toBe(true);
  });

  it('rejects malformed or empty questions', () => {
    expect(parseQuestionSpec('')).toBeNull();
    expect(parseQuestionSpec('not json')).toBeNull();
    expect(parseQuestionSpec('{"options":["a"]}')).toBeNull();
    expect(parseQuestionSpec('{"question":"   "}')).toBeNull();
    expect(parseQuestionSpec('{"questions":[]}')).toBeNull();
  });

  it('caps questions and options', () => {
    const spec = parseQuestionSpec(JSON.stringify({
      questions: Array.from({ length: 8 }, (_, index) => ({
        question: `q${index}`,
        options: Array.from({ length: 10 }, (_, option) => `o${option}`),
      })),
    }));
    expect(spec?.questions).toHaveLength(4);
    expect(spec?.questions[0].options).toHaveLength(6);
  });
});

describe('extractQuestionSpec', () => {
  it('takes the last question block in a message', () => {
    const spec = extractQuestionSpec([
      'Prose.',
      '```question',
      '{"question":"First?","options":["A"]}',
      '```',
      'More prose.',
      '```question',
      '{"question":"Second?","options":["B"]}',
      '```',
    ].join('\n'));
    expect(spec?.questions[0].question).toBe('Second?');
  });

  it('ignores an unterminated fence', () => {
    expect(extractQuestionSpec('```question\n{"question":"Partial?"')).toBeNull();
  });
});

describe('QuestionCard', () => {
  it('answers a single question with an option and locks the card', () => {
    const onAnswer = vi.fn();
    render(
      <QuestionCard
        spec={{ questions: [{ question: 'Which DB?', options: ['SQLite', 'Postgres'], multiSelect: false }] }}
        onAnswer={onAnswer}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /SQLite/ }));
    expect(onAnswer).toHaveBeenCalledWith('SQLite');
    expect(screen.getByText('Answered: SQLite')).toBeInTheDocument();
  });

  it('asks several questions one at a time and sends the collected answers', () => {
    const onAnswer = vi.fn();
    render(
      <QuestionCard
        spec={{
          questions: [
            { question: 'Which DB?', options: ['SQLite', 'Postgres'], multiSelect: false },
            { question: 'Migrate now?', options: ['Yes', 'No'], multiSelect: false },
          ],
        }}
        onAnswer={onAnswer}
      />,
    );
    expect(screen.getByText('1 / 2')).toBeInTheDocument();
    expect(screen.getByText('Which DB?')).toBeInTheDocument();
    expect(screen.queryByText('Migrate now?')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Postgres/ }));
    expect(screen.getByText('2 / 2')).toBeInTheDocument();
    expect(screen.getByText('Migrate now?')).toBeInTheDocument();
    expect(onAnswer).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: /^Yes$/ }));
    expect(onAnswer).toHaveBeenCalledTimes(1);
    const answer = onAnswer.mock.calls[0][0] as string;
    expect(answer).toContain('1. Which DB?');
    expect(answer).toContain('Postgres');
    expect(answer).toContain('2. Migrate now?');
    expect(answer).toContain('Yes');
  });

  it('lets a multi-select question pick several options', () => {
    const onAnswer = vi.fn();
    render(
      <QuestionCard
        spec={{
          questions: [
            {
              question: 'Which checks?',
              options: ['Lint', 'Tests', 'Types'],
              multiSelect: true,
            },
          ],
        }}
        onAnswer={onAnswer}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /Lint/ }));
    fireEvent.click(screen.getByRole('button', { name: /Tests/ }));
    expect(screen.getByRole('button', { name: 'Send answers' })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: 'Send answers' }));
    expect(onAnswer).toHaveBeenCalledTimes(1);
    expect(onAnswer.mock.calls[0][0]).toContain('Lint, Tests');
  });

  it('walks back to an earlier question without losing its answer', () => {
    render(
      <QuestionCard
        spec={{
          questions: [
            { question: 'Which DB?', options: ['SQLite', 'Postgres'], multiSelect: false },
            { question: 'Migrate now?', options: ['Yes', 'No'], multiSelect: true },
          ],
        }}
        onAnswer={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /Postgres/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    expect(screen.getByText('1 / 2')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Postgres/ })).toHaveAttribute('data-selected');
  });

  it('exposes options as pressed buttons instead of a radiogroup without radios', () => {
    render(
      <QuestionCard
        spec={{ questions: [{ question: 'Which DB?', options: ['SQLite', 'Postgres'], multiSelect: false }] }}
        onAnswer={vi.fn()}
      />,
    );
    expect(screen.queryByRole('radiogroup')).toBeNull();
    expect(screen.getByRole('group', { name: 'Which DB?' })).toBeInTheDocument();
    const option = screen.getByRole('button', { name: /SQLite/ });
    expect(option).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(option);
    expect(option).toHaveAttribute('aria-pressed', 'true');
  });

  it('has no free-text option', () => {
    render(
      <QuestionCard
        spec={{ questions: [{ question: 'Which DB?', options: ['SQLite'], multiSelect: false }] }}
        onAnswer={vi.fn()}
      />,
    );
    expect(screen.queryByPlaceholderText(/something else/i)).not.toBeInTheDocument();
    expect(screen.queryByLabelText('Your answer')).not.toBeInTheDocument();
  });

  it('never renders an answerable questionnaire inline in the docked agent window', () => {
    render(
      <Markdown hideQuestion onAnswer={vi.fn()}>
        {'Before choosing.\n\n```question\n{"question":"Which DB?","options":["SQLite","Postgres"]}\n```\n'}
      </Markdown>,
    );
    expect(screen.queryByText('Which DB?')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Postgres/ })).not.toBeInTheDocument();
    expect(screen.getByText('Before choosing.')).toBeInTheDocument();
  });

  it('keeps the inline card for surfaces that do not dock it', () => {
    const onAnswer = vi.fn();
    render(
      <Markdown onAnswer={onAnswer}>
        {'```question\n{"question":"Which DB?","options":["SQLite","Postgres"]}\n```\n'}
      </Markdown>,
    );
    expect(screen.getByText('Which DB?')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Postgres/ }));
    expect(onAnswer).toHaveBeenCalledWith('Postgres');
  });

  it('keeps a question without options as a plain note', () => {
    render(
      <Markdown>
        {'```question\n{"question":"Which DB?","options":[]}\n```\n'}
      </Markdown>,
    );
    expect(screen.getByText('Which DB?')).toBeInTheDocument();
    expect(screen.getByText('Answer in the composer below.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Which DB/ })).not.toBeInTheDocument();
  });

  it('falls back to a code block when the question JSON is invalid', () => {
    render(<Markdown>{'```question\nnonsense\n```'}</Markdown>);
    expect(screen.queryByText('Which DB?')).not.toBeInTheDocument();
  });
});

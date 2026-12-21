// The args tokenizer.
//
// The bug this exists for: `argsStr.trim().split(/\s+/)` was the bridge from
// the launch bar's single text input to the configuration's `string[]`, and it
// destroys any argument containing a space. `--config "config/app dev.json"`
// became four arguments, and the debuggee failed pointing at the launch
// configuration rather than at the launcher.
//
// `joinArgs` is asserted as the INVERSE of the tokenizer, because the picker
// uses it to seed the input from a saved `args` array and a lossy round trip
// there silently rewrites the user's configuration.
import { describe, it, expect } from 'vitest';
import { joinArgs, tokenizeArgs } from '../args';

describe('args - tokenizeArgs', () => {
  it('splits on runs of whitespace', () => {
    expect(tokenizeArgs('a b  c\t d')).toEqual(['a', 'b', 'c', 'd']);
  });

  it('returns nothing for empty or whitespace-only input', () => {
    expect(tokenizeArgs('')).toEqual([]);
    expect(tokenizeArgs('   \t ')).toEqual([]);
  });

  it('keeps a double-quoted argument containing spaces as ONE argument', () => {
    expect(tokenizeArgs('--config "config/app dev.json"')).toEqual([
      '--config',
      'config/app dev.json',
    ]);
  });

  it('keeps a single-quoted argument containing spaces as ONE argument', () => {
    expect(tokenizeArgs("--message 'hello there world'")).toEqual(['--message', 'hello there world']);
  });

  it('drops the quotes and keeps the inner spaces', () => {
    expect(tokenizeArgs('"a b" \'c d\'')).toEqual(['a b', 'c d']);
  });

  it('concatenates adjacent quoted and bare runs', () => {
    expect(tokenizeArgs('pre"a b"post')).toEqual(['prea bpost']);
    expect(tokenizeArgs('--flag=value with space')).toEqual(['--flag=value', 'with', 'space']);
  });

  it('treats an explicitly empty quoted argument as a real argument', () => {
    // The difference between "pass empty string" and "pass nothing" is
    // meaningful to most programs, so `""` must not vanish.
    expect(tokenizeArgs('--title "" --x')).toEqual(['--title', '', '--x']);
    expect(tokenizeArgs("''")).toEqual(['']);
  });

  it('honours a backslash escape inside double quotes', () => {
    expect(tokenizeArgs('"a \\"b\\" c"')).toEqual(['a "b" c']);
    expect(tokenizeArgs('"back\\\\slash"')).toEqual(['back\\slash']);
  });

  it('honours a backslash escape outside quotes', () => {
    expect(tokenizeArgs('a\\ b')).toEqual(['a b']);
  });

  it('does NOT treat a backslash as an escape inside single quotes', () => {
    // That is what single quotes mean in a shell, and honouring it keeps
    // Windows-style paths readable: 'C:\work\app' stays one argument.
    expect(tokenizeArgs("'C:\\work\\my app'")).toEqual(['C:\\work\\my app']);
  });

  it('keeps a trailing lone backslash rather than dropping it', () => {
    expect(tokenizeArgs('a\\')).toEqual(['a\\']);
  });

  it('lets an unterminated quote take the rest of the line', () => {
    // A half-typed line should still round-trip what the user can SEE rather
    // than silently dropping the tail.
    expect(tokenizeArgs('--x "unterminated tail')).toEqual(['--x', 'unterminated tail']);
    expect(tokenizeArgs("'open")).toEqual(['open']);
  });

  it('returns every token as a string and never splits inside one', () => {
    const out = tokenizeArgs('--a "b c" \'d e\' f');
    expect(out).toEqual(['--a', 'b c', 'd e', 'f']);
    for (const token of out) expect(typeof token).toBe('string');
  });

  it('leaves ${...} alone - substitution is variables.ts’s job', () => {
    expect(tokenizeArgs('--root ${workspaceFolder} --file "${file}"')).toEqual([
      '--root',
      '${workspaceFolder}',
      '--file',
      '${file}',
    ]);
  });
});

describe('args - joinArgs is the inverse', () => {
  it('renders a plain array unchanged', () => {
    expect(joinArgs(['--verbose', 'x'])).toBe('--verbose x');
  });

  it('quotes an argument containing a space so it survives the round trip', () => {
    const args = ['--config', 'config/app dev.json'];
    expect(tokenizeArgs(joinArgs(args))).toEqual(args);
  });

  it('quotes an empty argument distinctly from no argument', () => {
    expect(tokenizeArgs(joinArgs(['--title', '']))).toEqual(['--title', '']);
    expect(joinArgs(['--title', ''])).toBe('--title ""');
  });

  it('round-trips quotes and backslashes inside an argument', () => {
    for (const args of [
      ['say "hi"'],
      ['back\\slash'],
      ["it's"],
      ['mixed "double" and \'single\''],
      ['  leading and trailing  '],
      ['tab\tseparated'],
      [''],
      ['${workspaceFolder}/a b'],
    ]) {
      expect(tokenizeArgs(joinArgs(args)), `round trip of ${JSON.stringify(args)}`).toEqual(args);
    }
  });

  it('is empty for an absent or empty array', () => {
    expect(joinArgs(undefined)).toBe('');
    expect(joinArgs([])).toBe('');
  });
});
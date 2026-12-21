// Argument-string tokenizing for the launch bar's `args` field.
//
// WHY THIS EXISTS: the field is one text input, but a launch configuration's
// `args` is a `string[]`. The obvious bridge - `str.split(/\s+/)` - destroys
// any argument that contains a space, which is the single most common shape in
// a real `args` line (`--config "config/app dev.json"`, `--log-level
// "a b"`). The adapter then receives three arguments where the author wrote
// one, and the debuggee fails in a way that points at the launch configuration
// rather than at the launcher.
//
// This is a shell-like tokenizer, deliberately small: word splitting with
// whitespace as the separator, single and double quotes grouping a run of
// characters, and a backslash escaping the next character. It performs NO
// expansion of its own - `${...}` is left in place for `variables.ts` - and an
// unterminated quote takes the rest of the line rather than dropping it, so a
// half-typed line still round-trips what the user can see.

/** Characters that separate words when they are not quoting. */
function isSpace(ch: string): boolean {
  return ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r' || ch === '\f' || ch === '\v';
}

/**
 * Split one command line into arguments.
 *
 * - `"a b"` and `'a b'` produce the single argument `a b`.
 * - Adjacent quoted and bare runs concatenate: `pre"a b"post` -> `prea bpost`.
 * - `""` is an explicit EMPTY argument, not a no-op.
 * - A backslash escapes the next character, inside or outside quotes; inside
 *   single quotes it does not (that is what single quotes mean in a shell).
 * - An unterminated quote consumes the remainder of the line.
 * - An empty or whitespace-only string yields `[]`.
 */
export function tokenizeArgs(input: string): string[] {
  const text = input ?? '';
  const out: string[] = [];
  let current = '';
  // Whether `current` holds anything at all - which is what keeps `""` from
  // being indistinguishable from no argument.
  let started = false;
  let quote: '"' | "'" | null = null;

  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];

    if (ch === '\\') {
      const next = text[i + 1];
      // A trailing backslash is a literal backslash; dropping it would silently
      // lose a character the user typed.
      if (next === undefined) {
        current += '\\';
        started = true;
        break;
      }
      if (quote !== "'") {
        current += next;
        started = true;
        i += 1;
        continue;
      }
      current += ch;
      started = true;
      continue;
    }

    if (quote) {
      if (ch === quote) {
        quote = null;
        started = true;
        continue;
      }
      current += ch;
      continue;
    }

    if (ch === '"' || ch === "'") {
      quote = ch;
      started = true;
      continue;
    }

    if (isSpace(ch)) {
      if (started) {
        out.push(current);
        current = '';
        started = false;
      }
      continue;
    }

    current += ch;
    started = true;
  }

  if (started) out.push(current);
  return out;
}

/**
 * Inverse of {@link tokenizeArgs} for a configuration that already has an
 * `args` array, used to seed the input when a saved configuration is picked.
 * Arguments containing whitespace or quotes are re-quoted so that tokenizing
 * the result returns the original array.
 */
export function joinArgs(args: readonly string[] | undefined): string {
  if (!args || args.length === 0) return '';
  return args.map(quoteArg).join(' ');
}

/** `needsQuotes` is the inverse of "tokenizes to itself". */
function needsQuoting(arg: string): boolean {
  if (arg === '') return true;
  return /[\s"'\\]/.test(arg);
}

function quoteArg(arg: string): string {
  if (!needsQuoting(arg)) return arg;
  if (!arg.includes("'")) return `"${arg.replace(/(["\\])/g, '\\$1')}"`;
  // Single-quote form: no escapes exist in it, so close the quote, emit an
  // escaped quote in double quotes, reopen. `'a'"'"'b'` is the shell's answer
  // and round-trips exactly.
  return `'${arg.split("'").join(`'"'"'`)}'`;
}
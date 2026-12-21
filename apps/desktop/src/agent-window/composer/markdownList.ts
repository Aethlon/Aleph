export interface TextEditResult {
  value: string;
  caret: number;
}

const TASK_RE = /^(\s*)([-*])\s+\[(?: |x|X)\]\s+(.*)$/;
const BULLET_RE = /^(\s*)([-*+])\s+(.*)$/;
const ORDERED_RE = /^(\s*)(\d+)\.\s+(.*)$/;

/**
 * Continue or exit Markdown bullets (`- `, `* `, `- [ ] `) and numbered lists
 * (`1. `) when the user inserts a newline (Shift+Enter in chat composers).
 * Returns `null` when the cursor line is not a list item.
 */
export function continueMarkdownList(
  value: string,
  selectionStart: number,
  selectionEnd: number = selectionStart,
): TextEditResult | null {
  if (selectionStart !== selectionEnd) return null;
  const lineStart = value.lastIndexOf('\n', Math.max(0, selectionStart - 1)) + 1;
  const beforeCaret = value.slice(lineStart, selectionStart);
  const lineEndIdx = value.indexOf('\n', selectionStart);
  const afterCaret = lineEndIdx === -1 ? value.slice(selectionStart) : value.slice(selectionStart, lineEndIdx);

  const taskMatch = beforeCaret.match(TASK_RE);
  if (taskMatch) {
    const [, indent, marker, rest] = taskMatch;
    if (!rest.trim() && !afterCaret.trim()) {
      const next = `${value.slice(0, lineStart)}${value.slice(selectionStart)}`;
      return { value: next, caret: lineStart };
    }
    const prefix = `\n${indent}${marker} [ ] `;
    return {
      value: `${value.slice(0, selectionStart)}${prefix}${value.slice(selectionStart)}`,
      caret: selectionStart + prefix.length,
    };
  }

  const bulletMatch = beforeCaret.match(BULLET_RE);
  if (bulletMatch) {
    const [, indent, marker, rest] = bulletMatch;
    if (!rest.trim() && !afterCaret.trim()) {
      const next = `${value.slice(0, lineStart)}${value.slice(selectionStart)}`;
      return { value: next, caret: lineStart };
    }
    const prefix = `\n${indent}${marker} `;
    return {
      value: `${value.slice(0, selectionStart)}${prefix}${value.slice(selectionStart)}`,
      caret: selectionStart + prefix.length,
    };
  }

  const orderedMatch = beforeCaret.match(ORDERED_RE);
  if (orderedMatch) {
    const [, indent, rawNum, rest] = orderedMatch;
    if (!rest.trim() && !afterCaret.trim()) {
      const next = `${value.slice(0, lineStart)}${value.slice(selectionStart)}`;
      return { value: next, caret: lineStart };
    }
    const nextNum = Number.parseInt(rawNum, 10) + 1;
    const prefix = `\n${indent}${nextNum}. `;
    return {
      value: `${value.slice(0, selectionStart)}${prefix}${value.slice(selectionStart)}`,
      caret: selectionStart + prefix.length,
    };
  }

  return null;
}

/**
 * Indent or outdent a markdown list line on Tab / Shift+Tab without leaving the textarea.
 */
export function indentMarkdownListLine(
  value: string,
  selectionStart: number,
  selectionEnd: number = selectionStart,
  outdent = false,
): TextEditResult | null {
  if (selectionStart !== selectionEnd) return null;
  const lineStart = value.lastIndexOf('\n', Math.max(0, selectionStart - 1)) + 1;
  const lineEndRaw = value.indexOf('\n', lineStart);
  const lineEnd = lineEndRaw === -1 ? value.length : lineEndRaw;
  const line = value.slice(lineStart, lineEnd);

  if (!TASK_RE.test(line) && !BULLET_RE.test(line) && !ORDERED_RE.test(line)) {
    return null;
  }

  if (outdent) {
    if (line.startsWith('  ')) {
      const updated = `${value.slice(0, lineStart)}${line.slice(2)}${value.slice(lineEnd)}`;
      return { value: updated, caret: Math.max(lineStart, selectionStart - 2) };
    }
    return null;
  }

  const updated = `${value.slice(0, lineStart)}  ${line}${value.slice(lineEnd)}`;
  return { value: updated, caret: selectionStart + 2 };
}

import { mediaTypeForFile, type AttachmentData } from '../../components/ai-elements/attachments';

const IMAGE_HEADER = /^Attached images \((?:included with this message as vision inputs|use vision, not text reads)\):\s*\r?\n((?:[ \t]*-[ \t]+[^\r\n]+\r?\n?)+)/i;
const FILE_HEADER = /^Attached files \(read these before you start\):\s*\r?\n((?:[ \t]*-[ \t]+[^\r\n]+\r?\n?)+)/i;

function parseListPaths(rawList: string): string[] {
  return rawList
    .split(/\r?\n/)
    .map((line) => line.replace(/^\s*-\s+/, '').trim())
    .filter(Boolean);
}

/**
 * Strip the harness attachment preamble from user prompt text for display
 * (e.g. inside message bubbles or plan goal summaries) and extract any inline
 * image/file paths that were serialized into the prompt.
 */
export function extractAttachmentDisplay(
  rawText: string,
  existing?: AttachmentData[],
): { text: string; attachments: AttachmentData[] } {
  let rest = rawText ?? '';
  const extractedPaths: string[] = [];

  for (let pass = 0; pass < 3; pass += 1) {
    const trimmed = rest.replace(/^\s+/, '');
    const imgMatch = IMAGE_HEADER.exec(trimmed);
    if (imgMatch) {
      extractedPaths.push(...parseListPaths(imgMatch[1]));
      rest = trimmed.slice(imgMatch[0].length);
      continue;
    }
    const fileMatch = FILE_HEADER.exec(trimmed);
    if (fileMatch) {
      extractedPaths.push(...parseListPaths(fileMatch[1]));
      rest = trimmed.slice(fileMatch[0].length);
      continue;
    }
    break;
  }

  rest = rest.replace(/^\s+/, '');
  const merged = new Map<string, AttachmentData>();
  for (const item of Array.isArray(existing) ? existing : []) {
    if (!item || typeof item.path !== 'string' || !item.path) continue;
    merged.set(item.path, item);
  }
  for (const path of extractedPaths) {
    if (merged.has(path)) continue;
    const filename = path.split(/[\\/]/).pop() || path;
    merged.set(path, {
      id: path,
      path,
      filename,
      mediaType: mediaTypeForFile(filename),
      state: 'done',
    });
  }

  return {
    text: rest,
    attachments: [...merged.values()],
  };
}

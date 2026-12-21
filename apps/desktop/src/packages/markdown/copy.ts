/**
 * HARU chat clipboard helper.
 *
 * `navigator.clipboard.writeText` rejects readily - an insecure context, a
 * document without focus, a Tauri webview without permission - and the
 * previous call sites either ignored the rejection (reporting "Copied" while
 * nothing was copied) or swallowed it. This reports honestly.
 */

export type CopyState = 'idle' | 'copied' | 'failed';

export const COPY_FEEDBACK_MS = 1800;

/**
 * Copy `text` to the clipboard. Resolves `true` on success and `false` on any
 * failure - it never rejects, so a caller cannot end up with an unhandled
 * rejection. Falls back to a hidden textarea + `execCommand` for the
 * non-secure-context case jsdom and older webviews hit.
 */
export async function copyText(text: string): Promise<boolean> {
  if (!text) return false;
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to the legacy path below.
  }
  return legacyCopy(text);
}

function legacyCopy(text: string): boolean {
  if (typeof document === 'undefined') return false;
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    ta.style.pointerEvents = 'none';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand?.('copy') ?? false;
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

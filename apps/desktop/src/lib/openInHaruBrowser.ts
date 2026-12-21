/**
 * Route a chat link into HARU's own browser panel. Returns false for
 * non-http(s) links or surfaces that do not own the browser panel, so callers
 * can keep the platform default.
 *
 * The store is imported lazily on click: the IDE chat shares this markdown
 * renderer, and it should not pull the whole agent-window store into its
 * initial bundle just to render a link.
 */
export function openInHaruBrowser(raw: string): boolean {
  const url = raw.trim();
  if (!/^https?:\/\//i.test(url)) return false;
  if (typeof window === 'undefined') return false;
  const isAgentWindow =
    window.location.pathname.endsWith('/agent.html') ||
    window.location.pathname.endsWith('agent.html');
  if (!isAgentWindow) return false;
  void import('../agent-window/agentStore')
    .then(({ useAgentWindowStore }) => {
      useAgentWindowStore.getState().openBrowserUrl(url);
    })
    .catch(() => {
      window.open(url, '_blank', 'noopener,noreferrer');
    });
  return true;
}

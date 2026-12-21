import WindowControls from '../../components/WindowControls';

/**
 * Window buttons for the agent window. Deliberately reuses the shared
 * `WindowControls` (min / maximize-restore / close with hover states and
 * close-hover red token) instead of duplicating it - the component is
 * per-webview via `getCurrentWindow()`, so it drives THIS window.
 */
export default function WindowButtons() {
  return <WindowControls variant="titlebar" />;
}

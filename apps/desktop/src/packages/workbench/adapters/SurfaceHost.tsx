/**
 * Workbench adapter over the ADE entry surface.
 *
 * `agent-window/SurfaceHost` is the ADE's named entry. The IDE is a separate
 * native window (`index.html`), so the host no longer mounts a second surface;
 * this re-export just names the entry for consumers that live outside
 * `agent-window`.
 *
 * Do not import this from the ADE or IDE barrels: it reaches the agent-window
 * graph by design and is meant for entry-level code and tests.
 */
export { default } from '../../../agent-window/SurfaceHost';

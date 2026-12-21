/**
 * @haru/prototype - the canvas-first prototype workspace.
 *
 * A logical package inside the single `haru` frontend package (no separate npm
 * package). Import it relatively:
 *
 *   import PrototypeWorkspace from '../packages/prototype';
 */

export { default as PrototypeWorkspace } from './PrototypeWorkspace';
export { useCanvasDocument, type CanvasCommands } from './useCanvasDocument';
export { selectPreviewTargets } from './model/previewTargets';
export {
  canvasStorageKey,
  migrateCanvasDocument,
  readCanvasDocument,
  writeCanvasDocument,
  type CanvasStorage,
} from './model/persistence';
export { buildPrototypeContext, buildComponentCreatePrompt } from './model/context';
export {
  addFrame,
  bringFramesToFront,
  createCanvasDocument,
  duplicateFrames,
  makeFrame,
  removeFrames,
  sendFramesToBack,
} from './model/document';
export {
  clampZoom,
  fitBounds,
  panBy,
  screenToWorld,
  visibleWorldRect,
  worldToScreen,
  zoomAt,
} from './model/viewport';
export {
  MAX_COMMENTS,
  MAX_FRAMES,
  MAX_MOUNTED_PREVIEWS,
  PREVIEW_MIN_ZOOM,
  TOOL_SHORTCUTS,
  toolForShortcut,
  type CanvasComment,
  type CanvasDocument,
  type CanvasFrame,
  type Tool,
  type Viewport,
} from './model/types';

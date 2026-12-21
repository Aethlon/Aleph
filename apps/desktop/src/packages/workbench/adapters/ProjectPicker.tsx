/**
 * Workbench adapters for the two project pickers.
 *
 * - `ProjectPickerDialog` is the ADE's modal picker.
 * - `ProjectHubPicker` is the IDE hub's full-page picker.
 *
 * They are different surfaces (modal vs page), so they stay separate
 * implementations; this file is the shared import point, not a merge.
 */
export { default as ProjectPickerDialog } from '../../../agent-window/canvas/ProjectPickerDialog';
export { default as ProjectHubPicker } from '../../../components/ProjectSelector';

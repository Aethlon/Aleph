/**
 * Workbench adapter over the IDE's project switcher.
 *
 * The switcher owns project search, keyboard navigation and the folder
 * actions; the workbench only names it for shell code that imports from one
 * place. Keep the implementation where it is until the ADE needs the same
 * control.
 */
export { default } from '../../../layouts/workspace/ProjectSwitcher';

/**
 * Workbench adapter over the unified command palette / quick open.
 *
 * The palette is mounted by each shell and reads the command registry; the
 * workbench does not own a registry of its own. This re-export exists so shell
 * code has one import path for the inventory.
 */
export { default } from '../../../components/command-palette/CommandPalette';

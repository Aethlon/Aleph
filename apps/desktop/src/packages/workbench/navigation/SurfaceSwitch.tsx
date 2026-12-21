import WindowSwitch, {
  type HaruSurface,
  type WindowSwitchProps,
} from '../../../components/WindowSwitch';

/**
 * Workbench adapter over the existing `WindowSwitch`.
 *
 * The switch predates the workbench module and is still the single control
 * both shells render. This adapter only gives it the workbench's surface
 * vocabulary (`SurfaceId` is the same `agent | ide` union) so shell code can
 * import from one place; behaviour and markup are unchanged.
 */
export type SurfaceSwitchProps = WindowSwitchProps;

export type { HaruSurface };

export default function SurfaceSwitch(props: SurfaceSwitchProps) {
  return <WindowSwitch {...props} />;
}

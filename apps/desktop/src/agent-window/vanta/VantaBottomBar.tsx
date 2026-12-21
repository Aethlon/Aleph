import type { VantaLayoutMode } from './forceAtlas2';
import { useVantaUniverseStore } from './vantaStore';

export default function VantaBottomBar() {
  const snapshot = useVantaUniverseStore((s) => s.snapshot);
  const repositories = useVantaUniverseStore((s) => s.repositories);
  const layoutMode = useVantaUniverseStore((s) => s.layoutMode);
  const camera = useVantaUniverseStore((s) => s.camera);
  const fpsEstimate = useVantaUniverseStore((s) => s.fpsEstimate);
  const setLayoutMode = useVantaUniverseStore((s) => s.setLayoutMode);

  const stats = snapshot?.totalStats;
  const repoCount = stats?.repositories ?? repositories.length;
  const totalNodes = stats?.totalNodes ?? 0;
  const totalEdges = stats?.totalEdges ?? 0;
  const zoomPct = Math.round(camera.zoom * 100);

  return (
    <footer className="vanta-bottombar" aria-label="Universe telemetry and layout controls">
      <div className="vanta-bottom-stats">
        <span>{repoCount} repositories</span>
        <span className="vanta-dot-sep" aria-hidden="true">·</span>
        <span>{totalNodes.toLocaleString()} nodes</span>
        <span className="vanta-dot-sep" aria-hidden="true">·</span>
        <span>{totalEdges.toLocaleString()} edges</span>
        {stats && stats.crossRepoLinks > 0 && (
          <>
            <span className="vanta-dot-sep" aria-hidden="true">·</span>
            <span>{stats.crossRepoLinks} cross-repo</span>
          </>
        )}
        <span className="vanta-fps-tag" aria-hidden="true">· {fpsEstimate} fps</span>
      </div>

      <div className="vanta-bottom-controls">
        <label className="vanta-layout-select-wrap">
          <span className="sr-only">Graph layout engine</span>
          <select
            className="vanta-layout-select"
            aria-label="Graph layout mode"
            value={layoutMode}
            onChange={(e) => setLayoutMode(e.target.value as VantaLayoutMode)}
          >
            <option value="organic">ForceAtlas2</option>
            <option value="community">Community Clusters</option>
            <option value="dependency">Dependency Flow</option>
            <option value="focus">Neighborhood Focus</option>
          </select>
        </label>

        <span className="vanta-zoom-readout">{zoomPct}%</span>
      </div>
    </footer>
  );
}

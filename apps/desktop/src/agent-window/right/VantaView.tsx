import { useEffect } from 'react';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  FolderPlusIcon as FolderAddIcon,
  TreeStructureIcon as HierarchyIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { scmAddRepository } from '../../lib/api/scm';
import { Loader } from '../../packages/motion';
import VantaBottomBar from '../vanta/VantaBottomBar';
import VantaCanvas from '../vanta/VantaCanvas';
import VantaInspector from '../vanta/VantaInspector';
import VantaSidebar from '../vanta/VantaSidebar';
import VantaTopBar from '../vanta/VantaTopBar';
import VantaSecondaryViews from '../vanta/VantaViews';
import { useVantaUniverseStore } from '../vanta/vantaStore';
import '../vanta/vanta.css';

export default function VantaView() {
  const repositories = useVantaUniverseStore((s) => s.repositories);
  const loading = useVantaUniverseStore((s) => s.loading);
  const error = useVantaUniverseStore((s) => s.error);
  const activeView = useVantaUniverseStore((s) => s.activeView);
  const sidebarOpen = useVantaUniverseStore((s) => s.sidebarOpen);
  const fullscreen = useVantaUniverseStore((s) => s.fullscreen);
  const loadUniverse = useVantaUniverseStore((s) => s.loadUniverse);

  useEffect(() => {
    void loadUniverse({ autoIndex: true });

    if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) return;

    let cancelled = false;
    let reloadTimer: number | null = null;
    const scheduleReload = () => {
      if (reloadTimer !== null) window.clearTimeout(reloadTimer);
      reloadTimer = window.setTimeout(() => {
        if (!cancelled) void loadUniverse({ autoIndex: false });
      }, 450);
    };

    const unlisteners: UnlistenFn[] = [];
    void Promise.all([
      listen<{ stage?: string; status?: string }>('indexing-stage', ({ payload }) => {
        if (payload?.status === 'complete' || payload?.stage === 'graph') {
          scheduleReload();
        }
      }),
      listen('scm:registry-changed', scheduleReload),
    ]).then((fns) => {
      if (cancelled) {
        fns.forEach((fn) => fn());
      } else {
        unlisteners.push(...fns);
      }
    });

    return () => {
      cancelled = true;
      if (reloadTimer !== null) window.clearTimeout(reloadTimer);
      unlisteners.forEach((fn) => fn());
    };
  }, [loadUniverse]);

  const handleAddRepository = async () => {
    try {
      const picked = await openDialog({ directory: true, multiple: false, title: 'Add Repository to Vanta' });
      if (typeof picked === 'string' && picked.trim()) {
        await scmAddRepository(picked.trim());
        await loadUniverse({ autoIndex: true, refresh: true });
      }
    } catch {
      // ignore dialog cancellation
    }
  };

  return (
    <div className={`vanta-shell ${fullscreen ? 'is-fullscreen' : ''}`} data-testid="vanta-universe-view">
      {sidebarOpen && <VantaSidebar />}

      <div className="vanta-main-column">
        <VantaTopBar />

        {loading && repositories.length === 0 ? (
          <div className="vanta-empty-canvas" role="status">
            <Loader variant="lattice" status="working" size="md" label="Loading the code intelligence universe" />
            <h2>Loading Code Intelligence Universe…</h2>
            <p>Mapping tracked repositories, architectural modules, and cross-repo dependencies.</p>
          </div>
        ) : error && repositories.length === 0 ? (
          <div className="vanta-empty-canvas" role="alert">
            <PhosphorIcon icon={HierarchyIcon} size={24} />
            <h2>Unable to open Vanta Universe</h2>
            <p>{error}</p>
            <button
              type="button"
              className="vanta-sec-action"
              onClick={() => void loadUniverse({ refresh: true })}
            >
              <PhosphorIcon icon={RefreshIcon} size={13} />
              Retry
            </button>
          </div>
        ) : repositories.length === 0 ? (
          <div className="vanta-empty-canvas">
            <PhosphorIcon icon={HierarchyIcon} size={26} />
            <h2>No tracked repositories yet</h2>
            <p>
              Open a workspace project or add a tracked repository to illuminate it on the Vanta ecosystem canvas.
            </p>
            <div className="vanta-action-pair">
              <button
                type="button"
                className="vanta-secondary-btn"
                onClick={() => void loadUniverse({ refresh: true })}
              >
                <PhosphorIcon icon={RefreshIcon} size={13} />
                Discover Workspaces
              </button>
              <button
                type="button"
                className="vanta-secondary-btn"
                onClick={() => void handleAddRepository()}
              >
                <PhosphorIcon icon={FolderAddIcon} size={13} />
                Add Repository
              </button>
            </div>
          </div>
        ) : activeView === 'graph' ? (
          <VantaCanvas />
        ) : (
          <VantaSecondaryViews />
        )}

        <VantaBottomBar />
      </div>

      <VantaInspector />
    </div>
  );
}

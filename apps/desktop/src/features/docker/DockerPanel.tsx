// Docker explorer - the UI for the Docker commands that already exist in Rust.
//
// The backend and `lib/api/docker.ts` were complete but unreachable. This view
// lists containers and the engine's images/volumes/networks, and exposes the
// lifecycle actions already implemented by `docker_container_action`.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CubeIcon as ContainerIcon,
  ArrowClockwiseIcon as RefreshIcon,
  PlayIcon,
  StopIcon,
  ArrowClockwiseIcon as ReloadIcon,
  FileCodeIcon as FileScriptIcon,
  StackIcon as Layers01Icon,
  DatabaseIcon as Database02Icon,
  GlobeIcon as Globe02Icon,
  WarningCircleIcon as AlertCircleIcon,
  TerminalWindowIcon as ComputerTerminal01Icon,
} from '@phosphor-icons/react';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import {
  dockerComposeServices,
  dockerContainerAction,
  dockerContainerLogs,
  dockerDiskUsage,
  dockerImages,
  dockerNetworks,
  dockerVolumes,
  getDockerContainers,
} from '../../lib/api/docker';
import type { DockerContainer } from '../../store/types';
import { Loader } from '../../packages/motion';
import './docker.css';

type Tab = 'containers' | 'images' | 'volumes' | 'networks' | 'compose';

const TABS: Array<{ id: Tab; label: string; icon: typeof ContainerIcon }> = [
  { id: 'containers', label: 'Containers', icon: ContainerIcon },
  { id: 'images', label: 'Images', icon: Layers01Icon },
  { id: 'volumes', label: 'Volumes', icon: Database02Icon },
  { id: 'networks', label: 'Networks', icon: Globe02Icon },
  { id: 'compose', label: 'Compose', icon: FileScriptIcon },
];

export default function DockerPanel() {
  const project = useHaruStore((s) => s.currentProject);
  const currentDir = useStore((s) => s.currentDir);
  const createTerminalTab = useStore((s) => s.createTerminalTab);
  const root = project?.path ?? currentDir ?? '';
  const [tab, setTab] = useState<Tab>('containers');
  const [containers, setContainers] = useState<DockerContainer[]>([]);
  const [images, setImages] = useState<Array<{ repository: string; tag: string; id: string }>>([]);
  const [volumes, setVolumes] = useState<Array<{ name: string; driver: string; mountpoint: string }>>([]);
  const [networks, setNetworks] = useState<Array<{ name: string; driver: string; scope: string }>>([]);
  const [compose, setCompose] = useState<Array<{ name: string; status: string; ports: string }>>([]);
  const [disk, setDisk] = useState<string[]>([]);
  const [logs, setLogs] = useState<Record<string, string[]>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestRef = useRef(0);

  const refresh = useCallback(async () => {
    if (!root) return;
    const request = ++requestRef.current;
    setLoading(true);
    setError(null);
    const [c, i, v, n, comp, d] = await Promise.allSettled([
      getDockerContainers(root),
      dockerImages(),
      dockerVolumes(),
      dockerNetworks(),
      dockerComposeServices(root),
      dockerDiskUsage(),
    ]);
    if (request !== requestRef.current) return;
    if (c.status === 'fulfilled') {
      if (Array.isArray(c.value)) {
        setContainers(c.value);
      } else {
        // The backend uses this sentinel when Docker Desktop is unreachable.
        setContainers([]);
        setError(c.value.message ?? 'Docker is not running.');
      }
    }
    if (i.status === 'fulfilled') setImages(i.value);
    if (v.status === 'fulfilled') setVolumes(v.value);
    if (n.status === 'fulfilled') setNetworks(n.value);
    if (comp.status === 'fulfilled') setCompose(comp.value);
    if (d.status === 'fulfilled') setDisk(d.value);
    const failure = [i, v, n, comp, d].find((r) => r.status === 'rejected');
    if (failure && failure.status === 'rejected') {
      setError(failure.reason instanceof Error ? failure.reason.message : String(failure.reason));
    }
    setLoading(false);
  }, [root]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const act = useCallback(async (container: DockerContainer, action: 'start' | 'stop' | 'restart') => {
    setBusy(`${container.id}:${action}`);
    try {
      await dockerContainerAction(container.id, action);
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  }, [refresh]);

  const loadLogs = useCallback(async (container: DockerContainer) => {
    setBusy(`${container.id}:logs`);
    try {
      const lines = await dockerContainerLogs(container.id, 200);
      setLogs((prev) => ({ ...prev, [container.id]: lines }));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  }, []);

  const openShell = useCallback((container: DockerContainer) => {
    void createTerminalTab(
      root || undefined,
      `Container: ${container.name}`,
      `docker exec -it ${container.id} /bin/sh`,
    );
  }, [createTerminalTab, root]);

  const running = useMemo(
    () => containers.filter((c) => /up|running/i.test(c.status)).length,
    [containers],
  );

  return (
    <div className="haru-docker">
      <header className="haru-docker-header">
        <span className="haru-docker-title">
          <PhosphorIcon icon={ContainerIcon} size={15} strokeWidth={1.6} color="var(--accent)" />
          Docker
        </span>
        <span className="haru-docker-meta">
          {containers.length} container{containers.length === 1 ? '' : 's'} · {running} running
        </span>
        <span className="haru-docker-spacer" />
        <button className="haru-docker-refresh" onClick={() => void refresh()} disabled={loading} title="Refresh Docker">
          {loading ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.6} />}
        </button>
      </header>

      <nav className="haru-docker-tabs" aria-label="Docker sections">
        {TABS.map((t) => (
          <button
            key={t.id}
            className={`haru-docker-tab${tab === t.id ? ' active' : ''}`}
            onClick={() => setTab(t.id)}
            aria-pressed={tab === t.id}
          >
            <PhosphorIcon icon={t.icon} size={12} strokeWidth={1.6} color="currentColor" />
            {t.label}
          </button>
        ))}
      </nav>

      {error && <div className="haru-docker-error" role="alert"><PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.6} /> {error}</div>}
      {!root && <div className="haru-docker-empty">Open a project to inspect Docker.</div>}

      <div className="haru-docker-body">
        {tab === 'containers' && (
          <>
            {containers.length === 0 && !loading && <div className="haru-docker-empty">No containers. Start Docker Desktop or run a compose project.</div>}
            {containers.map((c) => {
              const isBusy = busy?.startsWith(c.id) ?? false;
              return (
                <article key={c.id} className="haru-docker-card">
                  <div className="haru-docker-card-head">
                    <span className="haru-docker-name" title={c.id}>{c.name}</span>
                    <span className="haru-docker-status" data-running={/up|running/i.test(c.status) || undefined}>{c.status}</span>
                  </div>
                  <div className="haru-docker-image" title={c.image}>{c.image}</div>
                  {c.ports && <div className="haru-docker-ports" title={c.ports}>{c.ports}</div>}
                  <div className="haru-docker-actions">
                    <button onClick={() => void act(c, 'start')} disabled={isBusy} title="Start"><PhosphorIcon icon={PlayIcon} size={12} /></button>
                    <button onClick={() => void act(c, 'stop')} disabled={isBusy} title="Stop"><PhosphorIcon icon={StopIcon} size={12} /></button>
                    <button onClick={() => void act(c, 'restart')} disabled={isBusy} title="Restart"><PhosphorIcon icon={ReloadIcon} size={12} /></button>
                    <button onClick={() => void loadLogs(c)} disabled={isBusy} title="Load logs"><PhosphorIcon icon={FileScriptIcon} size={12} /></button>
                    <button onClick={() => openShell(c)} disabled={isBusy || !/up|running/i.test(c.status)} title="Open container shell"><PhosphorIcon icon={ComputerTerminal01Icon} size={12} /></button>
                  </div>
                  {logs[c.id] && (
                    <pre className="haru-docker-logs">{logs[c.id].join('\n') || '(no output)'}</pre>
                  )}
                </article>
              );
            })}
            {disk.length > 0 && (
              <div className="haru-docker-disk">
                <span className="haru-docker-section-title">Disk usage</span>
                {disk.map((line, i) => <span key={i} className="haru-docker-disk-line">{line}</span>)}
              </div>
            )}
          </>
        )}

        {tab === 'images' && (
          images.length === 0
            ? <div className="haru-docker-empty">No images reported.</div>
            : images.map((img) => (
              <div key={`${img.repository}:${img.tag}:${img.id}`} className="haru-docker-row">
                <span className="haru-docker-row-main">{img.repository}:{img.tag}</span>
                <span className="haru-docker-row-meta">{img.id.slice(0, 12)}</span>
              </div>
            ))
        )}

        {tab === 'volumes' && (
          volumes.length === 0
            ? <div className="haru-docker-empty">No volumes reported.</div>
            : volumes.map((v) => (
              <div key={v.name} className="haru-docker-row">
                <span className="haru-docker-row-main">{v.name}</span>
                <span className="haru-docker-row-meta">{v.driver} · {v.mountpoint}</span>
              </div>
            ))
        )}

        {tab === 'networks' && (
          networks.length === 0
            ? <div className="haru-docker-empty">No networks reported.</div>
            : networks.map((n) => (
              <div key={n.name} className="haru-docker-row">
                <span className="haru-docker-row-main">{n.name}</span>
                <span className="haru-docker-row-meta">{n.driver} · {n.scope}</span>
              </div>
            ))
        )}

        {tab === 'compose' && (
          compose.length === 0
            ? <div className="haru-docker-empty">No compose services in this project.</div>
            : compose.map((s) => (
              <div key={s.name} className="haru-docker-row">
                <span className="haru-docker-row-main">{s.name}</span>
                <span className="haru-docker-row-meta">{s.status}{s.ports ? ` · ${s.ports}` : ''}</span>
              </div>
            ))
        )}
      </div>
    </div>
  );
}

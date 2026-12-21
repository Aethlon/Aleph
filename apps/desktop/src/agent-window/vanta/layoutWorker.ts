import type {
  CrossRepoDependency,
  UniverseEdge,
  UniverseNode,
  UniverseRepo,
} from '../../lib/api/vantaUniverse';
import {
  TwoLevelForceSimulation,
  type VantaLayoutMode,
} from './forceAtlas2';

export interface WorkerInitMessage {
  type: 'init';
  generation: number;
  repositories: UniverseRepo[];
  nodes: UniverseNode[];
  edges: UniverseEdge[];
  crossRepoDependencies: CrossRepoDependency[];
  mode: VantaLayoutMode;
  focusNodeUid?: string | null;
}

export interface WorkerModeMessage {
  type: 'mode';
  generation: number;
  mode: VantaLayoutMode;
  focusNodeUid?: string | null;
}

export interface WorkerFrameMessage {
  type: 'frame';
  generation: number;
  xs: Float32Array;
  ys: Float32Array;
  repoCenters: Array<{ repoId: string; x: number; y: number; radius: number }>;
  moduleCentroids: Array<{ repoId: string; moduleId: string; x: number; y: number }>;
  settled: boolean;
  iteration: number;
}

type WorkerInbound = WorkerInitMessage | WorkerModeMessage | { type: 'stop' };

const sim = new TwoLevelForceSimulation();
let activeGeneration = 0;
let timerId: number | null = null;

function clearTick() {
  if (timerId !== null) {
    self.clearTimeout(timerId);
    timerId = null;
  }
}

function scheduleTick(generation: number) {
  clearTick();
  if (generation !== activeGeneration) return;

  const tick = () => {
    if (generation !== activeGeneration) return;
    const snap = sim.step(3);
    const xsCopy = new Float32Array(snap.xs);
    const ysCopy = new Float32Array(snap.ys);
    const msg: WorkerFrameMessage = {
      type: 'frame',
      generation,
      xs: xsCopy,
      ys: ysCopy,
      repoCenters: snap.repoCenters,
      moduleCentroids: snap.moduleCentroids,
      settled: snap.settled,
      iteration: snap.iteration,
    };
    self.postMessage(msg, { transfer: [xsCopy.buffer, ysCopy.buffer] });
    if (!snap.settled && generation === activeGeneration) {
      timerId = self.setTimeout(tick, 12);
    }
  };

  timerId = self.setTimeout(tick, 0);
}

self.onmessage = (event: MessageEvent<WorkerInbound>) => {
  const data = event.data;
  if (!data) return;
  if (data.type === 'stop') {
    activeGeneration += 1;
    clearTick();
    return;
  }
  if (data.type === 'init') {
    activeGeneration = data.generation;
    clearTick();
    sim.load({
      repositories: data.repositories,
      nodes: data.nodes,
      edges: data.edges,
      crossRepoDependencies: data.crossRepoDependencies,
      mode: data.mode,
      focusNodeUid: data.focusNodeUid,
    });
    // Push immediate frame before iterative polish so canvas never appears blank
    const first = sim.step(8);
    const xsCopy = new Float32Array(first.xs);
    const ysCopy = new Float32Array(first.ys);
    self.postMessage(
      {
        type: 'frame',
        generation: activeGeneration,
        xs: xsCopy,
        ys: ysCopy,
        repoCenters: first.repoCenters,
        moduleCentroids: first.moduleCentroids,
        settled: first.settled,
        iteration: first.iteration,
      } satisfies WorkerFrameMessage,
      { transfer: [xsCopy.buffer, ysCopy.buffer] },
    );
    if (!first.settled) {
      scheduleTick(activeGeneration);
    }
    return;
  }
  if (data.type === 'mode') {
    activeGeneration = data.generation;
    sim.setMode(data.mode, data.focusNodeUid);
    scheduleTick(activeGeneration);
  }
};

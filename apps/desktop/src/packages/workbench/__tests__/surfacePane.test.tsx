import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render } from '@testing-library/react';
import SurfacePane from '../shell/SurfacePane';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function stubFrames(): FrameRequestCallback[] {
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    frames.push(callback);
    return frames.length;
  });
  vi.stubGlobal('cancelAnimationFrame', () => {});
  return frames;
}

describe('SurfacePane', () => {
  it('marks a hidden pane inert and clears it when shown', () => {
    const { container, rerender } = render(
      <SurfacePane surface="ide" active={false}>
        <button type="button">inside</button>
      </SurfacePane>,
    );
    const pane = container.querySelector('.haru-surface-pane') as HTMLElement;
    expect(pane).toHaveAttribute('data-active', 'false');
    expect(pane).toHaveAttribute('aria-hidden', 'true');
    expect((pane as HTMLElement & { inert: boolean }).inert).toBe(true);

    rerender(
      <SurfacePane surface="ide" active>
        <button type="button">inside</button>
      </SurfacePane>,
    );
    expect(pane).toHaveAttribute('data-active', 'true');
    expect(pane).not.toHaveAttribute('aria-hidden');
    expect((pane as HTMLElement & { inert: boolean }).inert).toBe(false);
  });

  it('asks for a resize only when a hidden pane is shown again', () => {
    const frames = stubFrames();
    const onResize = vi.fn();
    window.addEventListener('resize', onResize);

    const { rerender } = render(
      <SurfacePane surface="ide" active={false}>
        <div>body</div>
      </SurfacePane>,
    );
    expect(frames).toHaveLength(0);

    rerender(
      <SurfacePane surface="ide" active>
        <div>body</div>
      </SurfacePane>,
    );
    expect(frames).toHaveLength(1);
    act(() => {
      for (const frame of frames) frame(0);
    });
    expect(onResize).toHaveBeenCalledTimes(1);
    window.removeEventListener('resize', onResize);
  });

  it('does not resize or steal focus on a first mount that is already active', () => {
    const frames = stubFrames();
    const onResize = vi.fn();
    window.addEventListener('resize', onResize);

    render(
      <SurfacePane surface="agent" active>
        <div>body</div>
      </SurfacePane>,
    );
    expect(frames).toHaveLength(0);
    expect(onResize).not.toHaveBeenCalled();
    window.removeEventListener('resize', onResize);
  });
});

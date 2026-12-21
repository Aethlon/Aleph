import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../HomeView', () => ({
  default: () => <div data-testid="new-session-view">New session composer</div>,
}));

vi.mock('../../dashboard/DashboardView', () => ({
  default: () => <div data-testid="home-overview">Home overview</div>,
}));

import Canvas from '../Canvas';
import { useAgentWindowStore } from '../../agentStore';

function renderCanvas() {
  return render(
    <Canvas
      conversations={[]}
      streaming={false}
      onStop={() => {}}
      focusTick={0}
      loading={false}
    />,
  );
}

function setView(view: 'dashboard' | 'home' | 'conversation') {
  act(() => {
    useAgentWindowStore.setState({
      view,
      navStack: [{ view, conversationId: null }],
      navIndex: 0,
    });
  });
}

beforeEach(() => {
  vi.useFakeTimers();
  useAgentWindowStore.setState({
    view: 'dashboard',
    openConversationId: null,
    split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
    navStack: [{ view: 'dashboard', conversationId: null }],
    navIndex: 0,
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe('Home <-> new session transition', () => {
  it('fades the overview out completely before revealing the composer', () => {
    const { container } = renderCanvas();
    const backdrop = container.querySelector('.haw-home-backdrop');
    expect(backdrop).toHaveAttribute('data-active', 'true');
    expect(screen.getByTestId('home-overview')).toBeInTheDocument();

    setView('home');

    expect(container.querySelector('.haw-canvas-slot')).toHaveClass('is-home-leaving');
    expect(screen.getByTestId('home-overview')).toBeInTheDocument();
    expect(screen.queryByTestId('new-session-view')).toBeNull();

    act(() => {
      vi.advanceTimersByTime(260);
    });

    expect(container.querySelector('.haw-canvas-slot')).toHaveClass('is-home-entering');
    expect(screen.queryByTestId('home-overview')).toBeNull();
    expect(screen.getByTestId('new-session-view')).toBeInTheDocument();
    // The same backdrop node stays mounted through the swap.
    expect(container.querySelector('.haw-home-backdrop')).toBe(backdrop);
    expect(backdrop).toHaveAttribute('data-active', 'true');

    act(() => {
      vi.advanceTimersByTime(520);
    });
    expect(container.querySelector('.haw-canvas-slot')).not.toHaveClass('is-home-entering');
  });

  it('uses the same two-stage fade when returning from New session to Home', () => {
    setView('home');
    const { container } = renderCanvas();
    const backdrop = container.querySelector('.haw-home-backdrop');
    expect(screen.getByTestId('new-session-view')).toBeInTheDocument();

    setView('dashboard');
    expect(container.querySelector('.haw-canvas-slot')).toHaveClass('is-home-leaving');
    expect(screen.getByTestId('new-session-view')).toBeInTheDocument();
    expect(screen.queryByTestId('home-overview')).toBeNull();

    act(() => {
      vi.advanceTimersByTime(260);
    });
    expect(container.querySelector('.haw-canvas-slot')).toHaveClass('is-home-entering');
    expect(screen.getByTestId('home-overview')).toBeInTheDocument();
    expect(container.querySelector('.haw-home-backdrop')).toBe(backdrop);

    act(() => {
      vi.advanceTimersByTime(520);
    });
    expect(container.querySelector('.haw-canvas-slot')).not.toHaveClass('is-home-entering');
  });

  it('fades Home content in directly when coming from another page', () => {
    setView('conversation');
    const { container } = renderCanvas();
    expect(container.querySelector('.haw-home-backdrop')).toHaveAttribute('data-active', 'false');

    setView('dashboard');
    expect(container.querySelector('.haw-canvas-slot')).toHaveClass('is-home-entering');
    expect(container.querySelector('.haw-canvas-slot')).not.toHaveClass('is-home-leaving');
    expect(container.querySelector('.haw-home-backdrop')).toHaveAttribute('data-active', 'true');
    expect(screen.getByTestId('home-overview')).toBeInTheDocument();
  });

  it('cancels a staged swap when navigating to another page mid-fade', () => {
    const { container } = renderCanvas();
    setView('home');
    expect(container.querySelector('.haw-canvas-slot')).toHaveClass('is-home-leaving');

    act(() => {
      useAgentWindowStore.getState().setView('conversation');
      vi.advanceTimersByTime(1000);
    });
    expect(container.querySelector('.haw-canvas-slot')).not.toHaveClass('is-home-leaving');
    expect(container.querySelector('.haw-canvas-slot')).not.toHaveClass('is-home-entering');
    expect(screen.queryByTestId('new-session-view')).toBeNull();
    expect(container.querySelector('.haw-home-backdrop')).toHaveAttribute('data-active', 'false');
  });
});

import { describe, expect, it } from 'vitest';
import { act, fireEvent, render, renderHook, screen } from '@testing-library/react';
import NavigationStack, {
  NAVIGATION_STACK_LIMIT,
  useNavigationStack,
} from '../navigation/NavigationStack';

describe('useNavigationStack', () => {
  it('pushes, de-duplicates by id, and pops back to the previous entry', () => {
    const { result } = renderHook(() => useNavigationStack([{ id: 'root', title: 'Root' }]));
    expect(result.current.current?.id).toBe('root');
    expect(result.current.canGoBack).toBe(false);

    act(() => result.current.push({ id: 'a', title: 'A' }));
    expect(result.current.current?.id).toBe('a');
    expect(result.current.canGoBack).toBe(true);

    // Re-pushing an existing entry moves it to the top instead of duplicating.
    act(() => result.current.push({ id: 'root', title: 'Root again' }));
    expect(result.current.stack.map((entry) => entry.id)).toEqual(['a', 'root']);
    expect(result.current.current?.title).toBe('Root again');

    let popped: string | undefined;
    act(() => {
      popped = result.current.pop()?.id;
    });
    expect(popped).toBe('root');
    expect(result.current.current?.id).toBe('a');
  });

  it('never pops the last entry and caps the depth', () => {
    const { result } = renderHook(() => useNavigationStack([{ id: 'root', title: 'Root' }]));
    act(() => {
      result.current.pop();
    });
    expect(result.current.stack).toHaveLength(1);

    act(() => {
      for (let index = 0; index < NAVIGATION_STACK_LIMIT + 5; index++) {
        result.current.push({ id: `view-${index}`, title: `View ${index}` });
      }
    });
    expect(result.current.stack).toHaveLength(NAVIGATION_STACK_LIMIT);
  });

  it('replaces and resets', () => {
    const { result } = renderHook(() => useNavigationStack([{ id: 'root', title: 'Root' }]));
    act(() => result.current.replace({ id: 'next', title: 'Next' }));
    expect(result.current.stack.map((entry) => entry.id)).toEqual(['next']);
    act(() => result.current.reset());
    expect(result.current.current).toBeNull();
  });
});

describe('NavigationStack', () => {
  function Demo() {
    const nav = useNavigationStack([{ id: 'root', title: 'Root' }]);
    return (
      <>
        <button type="button" onClick={() => nav.push({ id: 'child', title: 'Child' })}>
          open child
        </button>
        <NavigationStack {...nav} renderEntry={(entry) => <div>{entry.title} body</div>} />
      </>
    );
  }

  it('shows the current entry and only offers Back when there is depth', () => {
    render(<Demo />);
    expect(screen.getByText('Root body')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Back' })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'open child' }));
    expect(screen.getByText('Child body')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    expect(screen.getByText('Root body')).toBeInTheDocument();
  });

  it('renders nothing for an empty stack', () => {
    const { container } = render(
      <NavigationStack
        stack={[]}
        current={null}
        canGoBack={false}
        push={() => {}}
        pop={() => undefined}
        replace={() => {}}
        reset={() => {}}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });
});

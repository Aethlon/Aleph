import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import TabStrip, { type TabStripItem } from '../layout/TabStrip';

const items: TabStripItem[] = [
  { id: 'one', label: 'One', closable: true },
  { id: 'two', label: 'Two' },
  { id: 'three', label: 'Three', dirty: true, badge: 4 },
];

function tab(label: string): HTMLElement {
  return screen.getByRole('tab', { name: new RegExp(`^${label}`) });
}

describe('TabStrip', () => {
  it('renders a labelled tablist with one roving tab stop', () => {
    render(<TabStrip items={items} activeId="two" onActivate={() => {}} ariaLabel="Docs" />);
    expect(screen.getByRole('tablist', { name: 'Docs' })).toBeInTheDocument();
    expect(screen.getAllByRole('tab')).toHaveLength(3);
    expect(tab('One').getAttribute('tabindex')).toBe('-1');
    expect(tab('Two').getAttribute('tabindex')).toBe('0');
    expect(tab('Two').getAttribute('aria-selected')).toBe('true');
  });

  it('moves focus with arrows, wrapping, and Home/End', () => {
    render(<TabStrip items={items} activeId="one" onActivate={() => {}} />);
    tab('One').focus();
    fireEvent.keyDown(tab('One'), { key: 'ArrowRight' });
    expect(document.activeElement).toBe(tab('Two'));
    fireEvent.keyDown(tab('Two'), { key: 'ArrowLeft' });
    fireEvent.keyDown(tab('One'), { key: 'ArrowLeft' });
    expect(document.activeElement).toBe(tab('Three'));
    fireEvent.keyDown(tab('Three'), { key: 'Home' });
    expect(document.activeElement).toBe(tab('One'));
    fireEvent.keyDown(tab('One'), { key: 'End' });
    expect(document.activeElement).toBe(tab('Three'));
  });

  it('activates on click and Enter, never on arrow navigation', () => {
    const onActivate = vi.fn();
    render(<TabStrip items={items} activeId="one" onActivate={onActivate} />);
    fireEvent.keyDown(tab('One'), { key: 'ArrowRight' });
    expect(onActivate).not.toHaveBeenCalled();
    fireEvent.click(tab('Two'));
    expect(onActivate).toHaveBeenCalledWith('two');
    fireEvent.keyDown(tab('Two'), { key: 'Enter' });
    expect(onActivate).toHaveBeenCalledTimes(2);
  });

  it('closes with Delete, the close affordance, and middle click', () => {
    const onClose = vi.fn();
    render(<TabStrip items={items} activeId="one" onActivate={() => {}} onClose={onClose} />);

    fireEvent.keyDown(tab('One'), { key: 'Delete' });
    expect(onClose).toHaveBeenLastCalledWith('one');

    // The close control must not also activate the tab.
    const onActivate = vi.fn();
    const { unmount } = render(
      <TabStrip items={items} activeId="one" onActivate={onActivate} onClose={onClose} />,
    );
    fireEvent.click(screen.getAllByRole('button', { name: 'Close One' })[1]);
    expect(onClose).toHaveBeenLastCalledWith('one');
    expect(onActivate).not.toHaveBeenCalled();
    unmount();

    fireEvent(tab('One'), new MouseEvent('auxclick', { bubbles: true, button: 1 }));
    expect(onClose).toHaveBeenLastCalledWith('one');
  });

  it('shows the empty state and reports dirty/badge markers', () => {
    const { rerender } = render(
      <TabStrip items={[]} activeId={null} onActivate={() => {}} emptyState="Nothing open" />,
    );
    expect(screen.getByText('Nothing open')).toBeInTheDocument();

    rerender(<TabStrip items={items} activeId="three" onActivate={() => {}} />);
    expect(screen.getByLabelText('Unsaved changes')).toBeInTheDocument();
    expect(tab('Three').querySelector('.haru-workspace-tab-badge')?.textContent).toBe('4');
  });
});

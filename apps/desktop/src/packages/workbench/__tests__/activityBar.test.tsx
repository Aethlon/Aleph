import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { FolderIcon, GitBranchIcon } from '@phosphor-icons/react';
import ActivityBar, { ActivityBarGroup, type ActivityBarItem } from '../navigation/ActivityBar';

function item(overrides: Partial<ActivityBarItem> & Pick<ActivityBarItem, 'id' | 'label'>): ActivityBarItem {
  return {
    icon: FolderIcon,
    onSelect: () => {},
    ...overrides,
  };
}

describe('ActivityBar', () => {
  it('renders one labelled toolbar and exposes each pressed state', () => {
    render(
      <ActivityBar>
        <ActivityBarGroup
          label="Views"
          items={[
            item({ id: 'files', label: 'Files', pressed: true }),
            item({ id: 'git', label: 'Git', icon: GitBranchIcon }),
          ]}
        />
      </ActivityBar>,
    );

    expect(screen.getByRole('navigation', { name: 'Activity rail' })).toBeInTheDocument();
    expect(screen.getByRole('toolbar', { name: 'Views' })).toBeInTheDocument();
    expect(screen.getByLabelText('Files').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByLabelText('Git').getAttribute('aria-pressed')).toBe('false');
  });

  it('keeps one tab stop parked on the pressed item', () => {
    render(
      <ActivityBarGroup
        label="Views"
        items={[
          item({ id: 'files', label: 'Files' }),
          item({ id: 'git', label: 'Git', pressed: true }),
          item({ id: 'memory', label: 'Memory' }),
        ]}
      />,
    );
    const tabbable = screen.getAllByRole('button').filter((b) => b.getAttribute('tabindex') === '0');
    expect(tabbable).toHaveLength(1);
    expect(tabbable[0].getAttribute('aria-label')).toBe('Git');
  });

  it('walks with arrows, wraps, and jumps with Home/End', () => {
    render(
      <ActivityBarGroup
        label="Views"
        items={[
          item({ id: 'files', label: 'Files' }),
          item({ id: 'git', label: 'Git' }),
          item({ id: 'memory', label: 'Memory' }),
        ]}
      />,
    );
    const files = screen.getByLabelText('Files');
    const memory = screen.getByLabelText('Memory');

    files.focus();
    fireEvent.keyDown(files, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(screen.getByLabelText('Git'));
    fireEvent.keyDown(screen.getByLabelText('Git'), { key: 'ArrowUp' });
    fireEvent.keyDown(files, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(memory);

    fireEvent.keyDown(memory, { key: 'Home' });
    expect(document.activeElement).toBe(files);
    fireEvent.keyDown(files, { key: 'End' });
    expect(document.activeElement).toBe(memory);
  });

  it('portals the tooltip with the hint and the badge sentence', () => {
    render(
      <ActivityBarGroup
        label="Views"
        items={[
          item({
            id: 'files',
            label: 'Files',
            hint: 'Ctrl F',
            badge: { count: 3, hint: 'unsaved files' },
          }),
        ]}
      />,
    );
    const button = screen.getByLabelText('Files');
    expect(button.querySelector('.haru-sidebar-item-badge')?.textContent).toBe('3');

    fireEvent.mouseEnter(button);
    const tip = document.querySelector('.haru-sidebar-item-tooltip');
    expect(tip?.parentElement).toBe(document.body);
    expect(tip?.getAttribute('aria-hidden')).toBe('true');
    expect(tip?.textContent).toContain('Files');
    expect(tip?.querySelector('.haru-kbd')?.textContent).toBe('Ctrl F');
  });

  it('fires the item action and ignores a disabled item', () => {
    const onSelect = vi.fn();
    render(
      <ActivityBarGroup
        label="Views"
        items={[
          item({ id: 'files', label: 'Files', onSelect }),
          item({ id: 'git', label: 'Git', disabled: true, onSelect }),
        ]}
      />,
    );
    fireEvent.click(screen.getByLabelText('Files'));
    fireEvent.click(screen.getByLabelText('Git'));
    expect(onSelect).toHaveBeenCalledTimes(1);
  });
});

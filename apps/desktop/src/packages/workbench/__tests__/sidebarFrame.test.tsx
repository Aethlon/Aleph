import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import SidebarFrame from '../navigation/SidebarFrame';

describe('SidebarFrame', () => {
  it('renders only the rail when the side panel is closed', () => {
    render(
      <SidebarFrame
        rail={<nav aria-label="rail">rail</nav>}
        open={false}
        header={<button type="button">action</button>}
        body={<div>body</div>}
      />,
    );

    expect(screen.getByText('rail')).toBeInTheDocument();
    expect(screen.queryByText('action')).toBeNull();
    expect(screen.queryByText('body')).toBeNull();
    expect(screen.queryByRole('region')).toBeNull();
  });

  it('renders the header, pre-body, body and footer slots when open', () => {
    render(
      <SidebarFrame
        rail={<nav>rail</nav>}
        open
        ariaLabel="Files panel"
        header={<button type="button">action</button>}
        beforeBody={<div>context</div>}
        body={<div>body</div>}
        footer={<div>footer</div>}
      />,
    );

    expect(screen.getByText('rail')).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Files panel' })).toBeInTheDocument();
    expect(screen.getByText('action')).toBeInTheDocument();
    expect(screen.getByText('context')).toBeInTheDocument();
    expect(screen.getByText('body')).toBeInTheDocument();
    expect(screen.getByText('footer')).toBeInTheDocument();
  });

  it('keeps an empty header row for symmetry when the panel is open', () => {
    const { container } = render(<SidebarFrame rail={<nav>rail</nav>} open body={<div>body</div>} />);
    expect(container.querySelector('.haru-side-panel-header')).toBeInTheDocument();
    expect(container.querySelector('.haru-side-content')).toBeInTheDocument();
  });
});

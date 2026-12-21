import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import PixelHaru from '../PixelHaru';

/** The home mark is the transparent Aleph wordmark asset, theme-aware. */
describe('PixelHaru wordmark', () => {
  it('renders the light and dark Aleph A mark images', () => {
    const { container } = render(<PixelHaru size={120} />);

    expect(container.querySelector('svg')).toBeNull();
    expect(screen.getByLabelText('Aleph')).toBeInTheDocument();
    expect(container.querySelector('img.haw-aleph-mark-light')).toHaveAttribute(
      'src',
      '/aleph-mark-light.png',
    );
    expect(container.querySelector('img.haw-aleph-mark-dark')).toHaveAttribute(
      'src',
      '/aleph-mark-dark.png',
    );
  });
});

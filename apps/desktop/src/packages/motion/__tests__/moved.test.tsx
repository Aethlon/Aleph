import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import ProgressDots from '../../../components/agentic/ProgressDots';
import LatticeLoader, { LATTICE_PATTERNS } from '../../../components/agentic/LatticeLoader';
import { ProgressDots as PackageProgressDots } from '../primitives/ProgressDots';
import PackageLattice, { LATTICE_PATTERNS as PACKAGE_PATTERNS } from '../primitives/LatticeLoader';

describe('moved indicators', () => {
  it('keeps ProgressDots working from the old path', () => {
    render(<ProgressDots size={5} gap={2} />);
    const status = screen.getByRole('status');
    expect(status).toHaveClass('haru-progress-dots');
    expect(status.querySelectorAll('i')).toHaveLength(3);
  });

  it('re-exports the same ProgressDots implementation', () => {
    expect(ProgressDots).toBe(PackageProgressDots);
  });

  it('keeps LatticeLoader patterns and rendering from the old path', () => {
    expect(LATTICE_PATTERNS).toBe(PACKAGE_PATTERNS);
    expect(LatticeLoader).toBe(PackageLattice);

    const { container } = render(<LatticeLoader status="success" label="success" />);
    expect(screen.getByRole('img', { name: 'success' })).toBeInTheDocument();
    expect(container.querySelectorAll('.haru-lattice-cell')).toHaveLength(49);
    expect(container.querySelector('.haru-lattice')).toHaveAttribute('data-status', 'success');
  });
});

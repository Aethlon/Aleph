import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { Button, buttonVariants } from '../../../components/ui/button';

describe('Button', () => {
  it('applies the default variant and size classes', () => {
    render(<Button>Save</Button>);
    const btn = screen.getByRole('button', { name: 'Save' });
    expect(btn).toHaveClass('haru-btn', 'haru-btn--default', 'haru-btn--md');
  });

  it.each([
    ['default', 'haru-btn--default'],
    ['destructive', 'haru-btn--destructive'],
    ['outline', 'haru-btn--outline'],
    ['secondary', 'haru-btn--secondary'],
    ['ghost', 'haru-btn--ghost'],
    ['link', 'haru-btn--link'],
  ] as const)('maps variant %s', (variant, cls) => {
    render(<Button variant={variant}>{variant}</Button>);
    expect(screen.getByRole('button', { name: variant })).toHaveClass(cls);
  });

  it.each([
    ['default', 'haru-btn--md'],
    ['sm', 'haru-btn--sm'],
    ['lg', 'haru-btn--lg'],
    ['icon', 'haru-btn--icon'],
  ] as const)('maps size %s', (size, cls) => {
    render(<Button size={size}>{size}</Button>);
    expect(screen.getByRole('button', { name: size })).toHaveClass(cls);
  });

  it('merges a caller className and keeps native props', () => {
    render(
      <Button className="custom-class" disabled title="tip">
        Go
      </Button>,
    );
    const btn = screen.getByRole('button', { name: 'Go' });
    expect(btn).toHaveClass('haru-btn', 'custom-class');
    expect(btn).toBeDisabled();
    expect(btn).toHaveAttribute('title', 'tip');
  });

  it('exposes the recipe for consumers', () => {
    expect(buttonVariants({ variant: 'outline', size: 'sm' })).toContain('haru-btn--outline');
    expect(buttonVariants({ variant: 'outline', size: 'sm' })).toContain('haru-btn--sm');
  });
});

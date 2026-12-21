import { render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { MemberAvatar } from '../components/MemberAvatar';
import { CREW_MEMBERS } from '../members';

const member = CREW_MEMBERS[0];

function stubMatchMedia(reduced: boolean): () => void {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    matches: reduced && query.includes('prefers-reduced-motion'),
    media: query,
    onchange: null,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
  return () => {
    window.matchMedia = original;
  };
}

let restoreMatchMedia: (() => void) | null = null;
let restoreCanvas: (() => void) | null = null;

afterEach(() => {
  restoreMatchMedia?.();
  restoreCanvas?.();
  restoreMatchMedia = null;
  restoreCanvas = null;
});

describe('MemberAvatar motion fallback', () => {
  it('plays the idle loop when motion is allowed', () => {
    restoreMatchMedia = stubMatchMedia(false);
    render(<MemberAvatar member={member} size={32} label="Cetus idle" />);
    const media = screen.getByRole('img', { name: 'Cetus idle' });
    expect(media.tagName).toBe('IMG');
    expect(media).toHaveAttribute('width', '32');
  });

  it('draws the first frame instead when reduced motion is requested', async () => {
    restoreMatchMedia = stubMatchMedia(true);
    // jsdom has no canvas implementation; the component must still render its
    // still frame element and not touch a missing context.
    const original = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
    restoreCanvas = () => {
      HTMLCanvasElement.prototype.getContext = original;
    };

    render(<MemberAvatar member={member} size={32} label="Cetus still" />);

    await waitFor(() => {
      const media = screen.getByRole('img', { name: 'Cetus still' });
      expect(media.tagName).toBe('CANVAS');
      expect(media).toHaveAttribute('width', '32');
      expect(media).toHaveAttribute('height', '32');
    });
    expect(screen.queryByRole('img', { name: 'Cetus idle' })).not.toBeInTheDocument();
  });

  it('keeps decorative avatars out of the accessibility tree', () => {
    restoreMatchMedia = stubMatchMedia(false);
    render(<MemberAvatar member={member} size={24} />);
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
    const span = document.querySelector('.crew-member');
    expect(span).toHaveAttribute('data-member', member.id);
  });
});

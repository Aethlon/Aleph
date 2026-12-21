import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render } from '@testing-library/react';
import { BotAvatar } from '../BotAvatar';

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe('BotAvatar', () => {
  it('prefers the persisted profile avatar over localStorage', () => {
    localStorage.setItem('haru:bot-avatar:bot-1', 'ember-idle');
    const { container } = render(<BotAvatar id="bot-1" avatar="kitsu-idle" size={40} />);
    expect(container.querySelector('img')).toHaveAttribute('src', '/bots/kitsu-idle.webp');
  });

  it('falls back to localStorage when no persisted avatar is provided', () => {
    localStorage.setItem('haru:bot-avatar:bot-1', 'akari-idle');
    const { container } = render(<BotAvatar id="bot-1" size={40} />);
    expect(container.querySelector('img')).toHaveAttribute('src', '/bots/akari-idle.webp');
  });
});

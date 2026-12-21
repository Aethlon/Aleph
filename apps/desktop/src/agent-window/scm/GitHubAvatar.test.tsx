import { cleanup, fireEvent, render } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import { GitHubAvatar } from '../../../../../packages/aleph-ui/GitHubAvatar';

afterEach(cleanup);

it('renders the supplied GitHub App avatar and recovers when its URL changes', () => {
  const avatar = (url: string) => <GitHubAvatar login="sample-app[bot]" url={url} className="avatar" />;
  const source = 'https://avatars.githubusercontent.com/in/123?v=4';
  const { container, rerender } = render(avatar(source));
  const image = container.querySelector('img')!;
  expect(image.src).toBe(source);
  fireEvent.error(image);
  expect(container.textContent).toBe('SA');
  rerender(avatar(`${source}&s=64`));
  expect(container.querySelector('img')).toBeTruthy();
});

it('does not load arbitrary image hosts', () => {
  const { container } = render(<GitHubAvatar login="alex" url="https://avatars.githubusercontent.com.example.org/a" className="avatar" />);
  expect(container.querySelector('img')).toBeNull();
  expect(container.textContent).toBe('AL');
});

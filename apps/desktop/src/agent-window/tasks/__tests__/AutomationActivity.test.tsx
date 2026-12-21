import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it } from 'vitest';
import AutomationActivity from '../AutomationActivity';

it('counts enabled schedules separately from the latest reported statuses', () => {
  const html = renderToStaticMarkup(<AutomationActivity tasks={[
    { enabled: true },
    { enabled: true, last_status: 'ok' },
    { enabled: false, last_status: 'completed' },
    { enabled: false, last_status: 'failed' },
  ]} />);
  const text = html.replace(/<[^>]+>/g, '');
  expect(text).toContain('Schedules2/4Active');
  expect(text).toContain('Latest runs2/3Completed');
  expect(text).toContain('Latest runs1/3Failed');
});

it('does not invent runs or fill the track for an empty project', () => {
  const html = renderToStaticMarkup(<AutomationActivity tasks={[]} />);
  expect(html).not.toContain('Latest runs');
  expect(html).toContain('width:0%');
});

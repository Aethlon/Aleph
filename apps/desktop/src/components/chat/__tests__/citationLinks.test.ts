import { describe, expect, it } from 'vitest';
import { citationFromLink, inlinePlainText, safeCitationUrl } from '../../../packages/markdown/citationLinks';

describe('inlinePlainText', () => {
  it('flattens nested inline labels', () => {
    expect(
      inlinePlainText([
        { type: 'text', value: '[' },
        { type: 'strong', children: [{ type: 'text', value: '1' }] },
        { type: 'text', value: ']' },
      ]),
    ).toBe('[1]');
  });
});

describe('safeCitationUrl', () => {
  it('accepts public http(s) URLs', () => {
    expect(safeCitationUrl('https://docs.example.com/guide')).toBe(
      'https://docs.example.com/guide',
    );
  });

  it('refuses loopback, private and credential URLs', () => {
    expect(safeCitationUrl('http://localhost:1420/x')).toBeNull();
    expect(safeCitationUrl('http://127.0.0.1/x')).toBeNull();
    expect(safeCitationUrl('http://10.0.0.4/x')).toBeNull();
    expect(safeCitationUrl('http://192.168.1.4/x')).toBeNull();
    expect(safeCitationUrl('http://[::1]/x')).toBeNull();
    expect(safeCitationUrl('http://[::ffff:127.0.0.1]/x')).toBeNull();
    expect(safeCitationUrl('http://[fe80::1]/x')).toBeNull();
    expect(safeCitationUrl('http://169.254.169.254/latest/meta-data')).toBeNull();
    expect(safeCitationUrl('http://172.16.5.5/x')).toBeNull();
    expect(safeCitationUrl('http://100.64.0.1/x')).toBeNull();
    expect(safeCitationUrl('https://user:pass@example.com/x')).toBeNull();
    expect(safeCitationUrl('file:///C:/work/x')).toBeNull();
    expect(safeCitationUrl('javascript:alert(1)')).toBeNull();
  });

  it('does not treat a trailing root dot as a different host', () => {
    expect(safeCitationUrl('http://localhost./x')).toBeNull();
    expect(safeCitationUrl('http://127.0.0.1./x')).toBeNull();
    expect(safeCitationUrl('http://[::1]./x')).toBeNull();
  });
});

describe('citationFromLink', () => {
  it('recognises a numeric source with a public URL', () => {
    expect(citationFromLink('https://docs.example.com/a', '1', 'Docs')).toEqual({
      url: 'https://docs.example.com/a',
      index: '1',
      title: 'Docs',
    });
    expect(citationFromLink('https://docs.example.com/a', '[12]')).toMatchObject({
      index: '12',
    });
    expect(citationFromLink('https://docs.example.com/a', '[1-3]')).toMatchObject({
      index: '1-3',
    });
  });

  it('leaves ordinary labelled links alone', () => {
    expect(citationFromLink('https://docs.example.com/a', 'Docs')).toBeNull();
    expect(citationFromLink('https://docs.example.com/a', '2024')).toBeNull();
  });

  it('does not turn loopback links into citations', () => {
    expect(citationFromLink('http://localhost:1420/private', '1')).toBeNull();
  });
});

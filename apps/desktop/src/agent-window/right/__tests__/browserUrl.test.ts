import { describe, expect, it } from 'vitest';
import { browserResetUrl, externalUrl, loopbackUrl, browserUrl } from '../BrowserPanel';

describe('loopbackUrl', () => {
  it('accepts localhost and 127.0.0.1 with or without a scheme', () => {
    expect(loopbackUrl('localhost:3000')).toBe('http://localhost:3000/');
    expect(loopbackUrl('http://localhost:5173/app')).toBe('http://localhost:5173/app');
    expect(loopbackUrl('https://127.0.0.1:8443')).toBe('https://127.0.0.1:8443/');
    expect(loopbackUrl('http://app.localhost:3000')).toBe('http://app.localhost:3000/');
  });

  it('refuses the open web and non-http schemes', () => {
    expect(loopbackUrl('https://example.com')).toBeNull();
    expect(loopbackUrl('example.com:3000')).toBeNull();
    expect(loopbackUrl('javascript:alert(1)')).toBeNull();
    expect(loopbackUrl('data:text/html,<script>alert(1)</script>')).toBeNull();
    expect(loopbackUrl('file:///C:/Windows/win.ini')).toBeNull();
  });

  it('refuses malformed and empty input', () => {
    expect(loopbackUrl('')).toBeNull();
    expect(loopbackUrl('http://')).toBeNull();
    expect(loopbackUrl('localhost:abc')).toBeNull();
  });
});

describe('externalUrl', () => {
  it('opens the open web outside the sandbox', () => {
    expect(externalUrl('https://example.com')).toBe('https://example.com/');
    expect(externalUrl('example.com/docs')).toBe('https://example.com/docs');
  });

  it('still refuses non-http schemes', () => {
    expect(externalUrl('javascript:alert(1)')).toBeNull();
    expect(externalUrl('file:///C:/secret')).toBeNull();
  });
});

describe('browserUrl', () => {
  it('embeds the open web as well as local servers', () => {
    expect(browserUrl('https://example.com/a?b=1')).toBe('https://example.com/a?b=1');
    expect(browserUrl('example.com')).toBe('https://example.com/');
    expect(browserUrl('localhost:5173')).toBe('http://localhost:5173/');
    expect(browserUrl('127.0.0.1:8080/app')).toBe('http://127.0.0.1:8080/app');
  });

  it('refuses dangerous schemes', () => {
    expect(browserUrl('javascript:alert(1)')).toBeNull();
    expect(browserUrl('data:text/html,<script>alert(1)</script>')).toBeNull();
    expect(browserUrl('file:///C:/secret')).toBeNull();
    expect(browserUrl('')).toBeNull();
  });
});

describe('browserResetUrl', () => {
  it('strips the fragment that pins a page to an anchor', () => {
    expect(browserResetUrl('https://en.wikipedia.org/wiki/Example#External_links')).toBe('https://en.wikipedia.org/wiki/Example');
    expect(browserResetUrl('http://localhost:3000/app#section')).toBe('http://localhost:3000/app');
  });

  it('keeps path and query, and leaves a fragment-less URL unchanged', () => {
    expect(browserResetUrl('https://example.com/a?b=1#frag')).toBe('https://example.com/a?b=1');
    expect(browserResetUrl('https://example.com/a?b=1')).toBe('https://example.com/a?b=1');
  });
});

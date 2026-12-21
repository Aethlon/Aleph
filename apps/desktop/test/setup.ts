import '@testing-library/jest-dom';

// Mock matchMedia for component tests
Object.defineProperty(window, 'matchMedia', {
  writable: true,
  value: (query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  }),
});

// Mock localStorage for tests
const store: Record<string, string> = {};
Object.defineProperty(window, 'localStorage', {
  value: {
    getItem: (key: string) => store[key] ?? null,
    setItem: (key: string, value: string) => { store[key] = value; },
    removeItem: (key: string) => { delete store[key]; },
    clear: () => { Object.keys(store).forEach(k => delete store[k]); },
    get length() { return Object.keys(store).length; },
    key: (index: number) => Object.keys(store)[index] ?? null,
  },
  configurable: true,
});

// Mock document.documentElement for theme tests
document.documentElement.className = 'theme-dark';
document.documentElement.style.setProperty('--bg-deep', '#060606');
document.documentElement.style.setProperty('--bg-base', '#121214');
document.documentElement.style.setProperty('--text-main', '#e4e4e7');
document.documentElement.style.setProperty('--text-muted', '#71717a');
document.documentElement.style.setProperty('--text-dim', '#3f3f46');
document.documentElement.style.setProperty('--border', 'rgba(255,255,255,0.04)');
document.documentElement.style.setProperty('--border-accent', 'rgba(255,255,255,0.11)');
document.documentElement.style.setProperty('--bg-hover', '#27272a');
document.documentElement.style.setProperty('--bg-active', '#303033');
document.documentElement.style.setProperty('--bg-surface', '#18181b');
document.documentElement.style.setProperty('--accent', '#e4e4e7');
document.documentElement.style.setProperty('--accent-purple', '#a78bfa');
document.documentElement.style.setProperty('--accent-dim', 'rgba(228,228,231,0.04)');
document.documentElement.style.setProperty('--accent-glow', 'rgba(228,228,231,0.08)');
document.documentElement.style.setProperty('--success', '#4ade80');
document.documentElement.style.setProperty('--error', '#f87171');
document.documentElement.style.setProperty('--warning', '#fb923c');
document.documentElement.style.setProperty('--info', '#60a5fa');
document.documentElement.style.setProperty('--font-sans', "'Inter', sans-serif");
document.documentElement.style.setProperty('--font-mono', "'JetBrainsMono Nerd Font', monospace");
document.documentElement.style.setProperty('--radius', '12px');

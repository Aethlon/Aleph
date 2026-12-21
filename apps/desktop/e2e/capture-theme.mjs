/**
 * Capture the theme fixture at wide and narrow widths in both flavours, plus
 * the palette atlas. Run from `apps/desktop/` with the Vite dev server on :5173:
 *
 *   npm run dev -- --port 5173 --strictPort
 *   node e2e/capture-theme.mjs
 *
 * The script also reads the live computed swatches back out of the page and
 * fails if any theme's declared metadata has drifted from the stylesheet.
 */
import { chromium } from 'playwright';
import { mkdir } from 'node:fs/promises';
import { resolve } from 'node:path';

const BASE = process.env.THEME_FIXTURE_URL ?? 'http://localhost:5173/e2e/theme-fixture.html';
const outDir = resolve('../docs/captures');
await mkdir(outDir, { recursive: true });

const browser = await chromium.launch();
try {
  const wide = { width: 1440, height: 900 };
  const narrow = { width: 720, height: 900 };
  let failures = 0;

  const page = await browser.newPage({ viewport: wide, deviceScaleFactor: 1 });
  const errors = [];
  page.on('pageerror', (error) => errors.push(String(error)));
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });

  const open = async (url) => {
    await page.goto(url, { waitUntil: 'networkidle' });
    const requested = new URL(url).searchParams.get('theme') ?? 'dark';
    await page.waitForFunction(
      (theme) => document.documentElement.classList.contains(`theme-${theme}`),
      requested,
      { timeout: 15_000 },
    );
    await page.locator('.tf-shell, .tf-sheet').first().waitFor();
  };

  for (const [theme, label] of [['dark', 'dark'], ['light', 'light']]) {
    await page.setViewportSize(wide);
    await open(`${BASE}?theme=${theme}`);
    await page.locator('.tf-focus-sample').focus();
    await page.screenshot({ path: resolve(outDir, `theme-${label}-wide.png`), fullPage: false });

    await page.setViewportSize(narrow);
    await open(`${BASE}?theme=${theme}`);
    await page.locator('.tf-focus-sample').focus();
    await page.screenshot({ path: resolve(outDir, `theme-${label}-narrow.png`), fullPage: false });
  }

  await page.setViewportSize(wide);
  await open(`${BASE}?theme=dark&view=swatches`);
  await page.screenshot({ path: resolve(outDir, 'theme-atlas.png'), fullPage: false });

  const audit = await page.evaluate(() => {
    const fn = window.__themeAudit;
    return typeof fn === 'function' ? fn() : null;
  });
  if (!Array.isArray(audit)) {
    failures++;
    console.error('theme audit: window.__themeAudit() missing');
  } else {
    const rgb = (value) => {
      const hex = /^#([0-9a-f]{3,8})$/i.exec(value.trim());
      if (hex) {
        let body = hex[1];
        if (body.length === 3) body = [...body].map((c) => c + c).join('');
        if (body.length === 8) body = body.slice(0, 6);
        const n = parseInt(body, 16);
        return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
      }
      const parts = /^rgba?\(([^)]+)\)$/i.exec(value.trim());
      if (!parts) return null;
      return parts[1].split(/[ ,/]+/).slice(0, 3).map(Number);
    };
    for (const row of audit) {
      const declared = row.declared.map(rgb);
      const computed = row.computed.map(rgb);
      const mismatch =
        declared.length !== computed.length ||
        declared.some((value, index) => {
          const live = computed[index];
          return !value || !live || value.some((channel, i) => Math.abs(channel - live[i]) > 1);
        });
      if (mismatch) {
        failures++;
        console.error(`theme audit: ${row.id} metadata ${row.declared.join(' ')} != ${row.computed.join(' ')}`);
      }
    }
    console.log(`theme audit: ${audit.length} palettes checked`);
  }

  // Focus, disabled and alert contrast are part of the theme contract; read
  // the live computed colours rather than trusting the screenshot alone.
  await open(`${BASE}?theme=light`);
  await page.locator('.tf-focus-sample').focus();
  const states = await page.evaluate(() => {
    const color = (selector) => {
      const el = document.querySelector(selector);
      return el ? getComputedStyle(el).color : null;
    };
    const outline = (selector) => {
      const el = document.querySelector(selector);
      return el ? getComputedStyle(el).outlineColor : null;
    };
    const active = document.activeElement;
    return {
      focusOutline: outline('.tf-focus-sample'),
      focusColor: color('.tf-focus-sample'),
      disabledColor: color('.tf-disabled-sample'),
      error: color('.tf-alert.is-error'),
      warning: color('.tf-alert.is-warn'),
      success: color('.tf-alert.is-success'),
      info: color('.tf-alert.is-info'),
      activeLabel: active?.className ?? '',
    };
  });
  console.log('theme states:', states);
  if (!/^rgb|^oklch|^color\(/.test(states.focusOutline ?? '')) {
    failures++;
    console.error('theme states: focus outline did not resolve');
  }
  if (!String(states.activeLabel).includes('tf-focus-sample')) {
    failures++;
    console.error('theme states: focus sample is not the active element');
  }

  if (errors.length) {
    failures++;
    console.error('page errors:', errors);
  }
  if (failures) {
    console.error(`theme capture: ${failures} failure(s)`);
    process.exitCode = 1;
  } else {
    console.log('theme capture: ok');
  }
} finally {
  await browser.close();
}

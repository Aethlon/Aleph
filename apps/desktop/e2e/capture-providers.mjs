import { chromium } from 'playwright';
import { mkdir } from 'node:fs/promises';
import { resolve } from 'node:path';

const outDir = resolve('../docs/captures');
await mkdir(outDir, { recursive: true });

const browser = await chromium.launch({ channel: 'chrome' });
try {
  const page = await browser.newPage({ viewport: { width: 1180, height: 820 } });
  await page.goto('http://127.0.0.1:5173/e2e/providers-fixture.html');
  await page.getByRole('button', { name: /Command Code/ }).click();
  await page.getByText('Connected · Models unavailable').first().waitFor();
  await page.screenshot({
    path: resolve(outDir, 'providers-commandcode-blocked.png'),
    fullPage: true,
  });

  await page.evaluate(() => {
    window.__haruProviderFixture.setRows([
      {
        provider: 'openai',
        name: 'OpenAI',
        has_key: true,
        base_url: 'https://api.openai.com/v1',
        model: 'gpt-5.6-sol',
        availability: 'available',
      },
    ]);
  });
  await page.getByRole('button', { name: 'refresh' }).click();
  await page.getByRole('button', { name: /Command Code/ }).click();
  await page.getByRole('button', { name: /Open API keys/ }).waitFor();
  await page.screenshot({
    path: resolve(outDir, 'providers-commandcode-signin.png'),
    fullPage: true,
  });

  await page.evaluate(() => {
    window.__haruProviderFixture.setRows([
      {
        provider: 'openai',
        name: 'OpenAI',
        has_key: true,
        base_url: 'https://api.openai.com/v1',
        model: 'gpt-5.6-sol',
        availability: 'available',
      },
      {
        provider: 'commandcode',
        name: 'Command Code',
        has_key: true,
        base_url: 'https://api.commandcode.ai/provider/v1',
        model: 'deepseek/deepseek-v4.1-flash',
        availability: 'models_unavailable',
        availability_reason: 'plan_upgrade_required',
        availability_checked_at: Date.now(),
      },
    ]);
  });
  await page.getByRole('button', { name: 'refresh' }).click();
  await page.getByRole('button', { name: /^OpenAI$/ }).click();
  await page.getByText('Connected', { exact: true }).first().waitFor();
  await page.screenshot({
    path: resolve(outDir, 'providers-openai-available.png'),
    fullPage: true,
  });

  const narrow = await browser.newPage({ viewport: { width: 620, height: 820 } });
  await narrow.goto('http://127.0.0.1:5173/e2e/providers-fixture.html');
  await narrow.getByRole('button', { name: /Command Code/ }).click();
  await narrow.getByText('Connected · Models unavailable').first().waitFor();
  await narrow.screenshot({
    path: resolve(outDir, 'providers-commandcode-blocked-narrow.png'),
    fullPage: true,
  });
  await narrow.close();
} finally {
  await browser.close();
}

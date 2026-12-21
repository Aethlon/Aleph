import { expect, test } from '@playwright/test';

test('serves the built shell with the splash screen', async ({ page }) => {
  // Abort the entry chunk so the splash is observable before React takes over:
  // this proves the markup comes from dist/index.html, not from the app itself.
  await page.route('**/assets/main-*.js', (route) => route.abort());

  await page.goto('/');

  await expect(page).toHaveTitle('HARU');
  await expect(page.locator('#haru-splash')).toBeVisible();
  await expect(page.locator('#haru-splash .splash-title')).toHaveText('HARU');
  await expect(page.locator('#root')).toBeEmpty();
});

test('mounts the app into #root from the built bundle', async ({ page }) => {
  await page.goto('/');

  await expect(page.locator('#root')).not.toBeEmpty({ timeout: 30_000 });
});

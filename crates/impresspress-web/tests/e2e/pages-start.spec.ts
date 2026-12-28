import { test, expect } from '@playwright/test';

/** The boot page of the sandbox with an example site, before the app is there. */

const WHAT = 'This is a website builder.';

test.describe('without JavaScript', () => {
  test.use({ javaScriptEnabled: false });

  test('the page says what it is and where the instructions are', async ({ page }) => {
    await page.goto('/');
    await expect(page.getByText(WHAT)).toBeVisible();
    await expect(page.getByRole('link', { name: '/llms.txt' })).toHaveAttribute('href', '/llms.txt');
    await expect(page.getByText('needs a browser with JavaScript')).toBeVisible();
    const instructions = await page.request.get('/llms.txt');
    expect(await instructions.text()).toMatch(/^# .*\n\n> A website builder /);
  });

  for (const [width, height, text] of [[390, 844, 100], [320, 568, 200]]) {
    test(`it is below the wait at ${width} px with text at ${text} %, and not cut off`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await page.goto('/');
      await page.evaluate((size) => (document.documentElement.style.fontSize = size), `${text}%`);
      const status = (await page.locator('#status').boundingBox())!;
      const what = (await page.getByText(WHAT).boundingBox())!;
      expect(what.y).toBeGreaterThan(status.y + status.height);
      expect(what.x).toBeGreaterThanOrEqual(0);
      expect(what.x + what.width).toBeLessThanOrEqual(width);
    });
  }
});

test('where the app cannot start, only the reason is there', async ({ page }) => {
  await page.addInitScript(() => {
    delete (Navigator.prototype as { serviceWorker?: unknown }).serviceWorker;
  });
  await page.goto('/');
  await expect(page.locator('#status')).toHaveText(/cannot start in this browser/);
  await expect(page.getByText(WHAT)).toBeHidden();
});

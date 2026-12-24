import { test, expect, type Page } from '@playwright/test';
import { ADMIN_EMAIL, ADMIN_PASSWORD } from './fixtures/global-setup';
import { seedBucket } from './fixtures/storage';

/**
 * The signed-out auth forms in a browser: what a click does. The markup
 * (roles, autocomplete, minlength) is pinned by the Rust page tests beside
 * `auth_ui/pages/login.rs` and `signup.rs`.
 *
 * Part of `e2e:writes`, which CI runs against its own fresh server: a failed
 * sign-in is a 401 the admin dashboard counts, and the visual baselines are
 * captured on a server nothing has written to.
 */
test.describe('auth forms', () => {
  test('a failed sign-in is announced as an alert', async ({ page }) => {
    await page.goto('/b/auth/login', { waitUntil: 'networkidle' });
    await expect(page.getByRole('alert')).toBeHidden();

    await page.getByLabel('Email').fill('admin@example.com');
    await page.getByLabel('Password', { exact: true }).fill('not-the-password');
    await page.getByRole('button', { name: 'Sign in' }).click();

    const alert = page.getByRole('alert');
    await expect(alert).toBeVisible();
    await expect(alert).toHaveText(/invalid email or password/i);
  });

  test('the reveal toggle shows the password and reports it as pressed', async ({ page }) => {
    await page.goto('/b/auth/login', { waitUntil: 'networkidle' });
    const password = page.getByLabel('Password', { exact: true });
    const toggle = page.getByRole('button', { name: 'Show password' });

    // Nothing typed, nothing to show.
    await expect(toggle).toBeHidden();
    await password.fill('secret');
    await expect(toggle).toHaveAttribute('aria-pressed', 'false');
    await toggle.click();
    await expect(password).toHaveAttribute('type', 'text');
    await expect(toggle).toHaveAttribute('aria-pressed', 'true');
    await toggle.click();
    await expect(password).toHaveAttribute('type', 'password');
  });

  async function signIn(page: Page) {
    await page.getByLabel('Email').fill(ADMIN_EMAIL);
    await page.getByLabel('Password', { exact: true }).fill(ADMIN_PASSWORD);
    await page.getByRole('button', { name: 'Sign in' }).click();
  }

  test('signing in to a download saves the file and says how to go on', async ({ page, baseURL }) => {
    const { bucket } = await seedBucket(baseURL, ['notes.txt']);
    await page.goto(`/b/storage/files/${bucket}/notes.txt?download=1`);
    await expect(page).toHaveURL(/\/b\/auth\/login\?redirect=/);

    const saving = page.waitForEvent('download');
    await signIn(page);
    expect((await saving).suggestedFilename()).toBe('notes.txt');

    await expect(page.getByRole('status').filter({ hasText: /you're signed in.*download/i })).toBeVisible();
    await expect(page.locator('#form')).toBeHidden();
    const next = page.getByRole('link', { name: 'Continue' });
    await expect(next).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(/\/b\/admin\/$/);
  });

  test('signing in to an ordinary page lands on it, also when it is slow', async ({ page }) => {
    await page.goto('/b/auth/login?redirect=%2Fb%2Fstorage%2F');
    await signIn(page);
    await expect(page).toHaveURL(/\/b\/storage\/$/);

    await page.context().clearCookies();
    // Longer than the login page waits before it says it is still showing.
    await page.route('**/b/storage/', async (route) => {
      await new Promise((resolve) => setTimeout(resolve, 5000));
      await route.continue();
    });
    await page.goto('/b/auth/login?redirect=%2Fb%2Fstorage%2F');
    await signIn(page);
    await page.waitForURL('**/b/storage/');
  });

  test('a setting named in the message stays inside its box on a phone', async ({ page }) => {
    // The answer of a site that a phone opened by its IP address, before that
    // address is set. The setting with its value is one long word.
    const message =
      "Signing in over http needs this site's address. Set " +
      "WAFER_RUN_SHARED__FRONTEND_URL=http://192.168.178.123:8090 in the server's environment " +
      'and start it again, or open the site over https.';
    await page.route('**/b/auth/api/login', (route) =>
      route.fulfill({ status: 400, json: { error: 'InvalidArgument', message } }),
    );
    await page.setViewportSize({ width: 360, height: 740 });
    await page.goto('/b/auth/login', { waitUntil: 'networkidle' });
    await signIn(page);

    const alert = page.getByRole('alert');
    await expect(alert).toHaveText(message);
    expect(await alert.evaluate((box) => box.scrollWidth - box.clientWidth)).toBe(0);
  });
});

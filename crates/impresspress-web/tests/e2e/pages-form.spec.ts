import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test, expect, type Page } from '@playwright/test';

/**
 * The contact page of the example site in every engine, without the app.
 *
 * Playwright's WebKit cannot start the app (`playwright.pages.config.ts`), and
 * whether the form can be filled in and read there does not depend on it. So
 * the page, the form's script and the bar's are the files the sandbox serves,
 * answered here, and so is the message that is sent.
 */
const root = fileURLToPath(new URL('../../../../', import.meta.url));
const SITE = path.join(root, 'examples/pages-sandbox/seeds/bakery/site');
const BLOCKS = path.join(root, 'crates/impresspress-core/src/blocks');
const TYPES: Record<string, string> = {
  '.html': 'text/html',
  '.css': 'text/css',
  '.svg': 'image/svg+xml',
  '.js': 'text/javascript',
};
const OURS: Record<string, string> = {
  '/b/contact/form.js': path.join(BLOCKS, 'contact/assets/form.js'),
  '/b/dev/static/bar.js': path.join(BLOCKS, 'dev/assets/bar.js'),
};
const ADDRESS = 'http://bakery.test';

/** Opens the contact page and returns the messages that arrive. */
async function openContact(page: Page): Promise<string[]> {
  const received: string[] = [];
  await page.route(`${ADDRESS}/**`, (route) => {
    const { pathname } = new URL(route.request().url());
    if (pathname === '/b/contact/api/messages') {
      received.push(route.request().postData() ?? '');
      return route.fulfill({ status: 201, json: { received: true } });
    }
    const file = OURS[pathname] ?? path.join(SITE, pathname);
    const type = TYPES[path.extname(file)];
    if (!type) return route.fulfill({ status: 404 });
    // The bar's tag after the last byte, as the sandbox puts it.
    const tag = type === 'text/html' ? '\n<script src="/b/dev/static/bar.js" defer></script>\n' : '';
    return route.fulfill({ contentType: type, body: readFileSync(file, 'utf8') + tag });
  });
  await page.goto(`${ADDRESS}/contact.html`);
  return received;
}

test('the contact form is filled in and sent, and nothing lies over it', async ({ page }) => {
  const received = await openContact(page);
  await page.getByLabel('Your name').fill('Ada');
  await page.getByLabel('Your e-mail address').fill('ada@example.com');
  await page.getByLabel('Your message').fill('A cake for twelve, please.');
  // Playwright clicks only what no other element covers, the bar included.
  await page.getByRole('button', { name: 'Send message' }).click();
  const status = page.locator('impresspress-contact-form').getByRole('status');
  await expect(status).toContainText('Thank you. Your message was sent.');
  await expect(status).toBeInViewport();
  expect(received.map((body) => Object.fromEntries(new URLSearchParams(body)))).toEqual([
    { name: 'Ada', email: 'ada@example.com', message: 'A cake for twelve, please.' },
  ]);
  const sideways = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(sideways).toBe(0);
});

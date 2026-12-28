import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test, expect, type Locator, type Page } from '@playwright/test';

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

/** Opens a page, the one with the form if none is named, and returns the messages that arrive. */
async function open(page: Page, name = 'contact.html'): Promise<string[]> {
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
  await page.goto(`${ADDRESS}/${name}`);
  return received;
}

test('the contact form is filled in and sent, and nothing lies over it', async ({ page }) => {
  const received = await open(page);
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

test('no page scrolls sideways, also with text twice as large', async ({ page }) => {
  for (const name of ['index.html', 'about.html', 'contact.html']) {
    await open(page, name);
    for (const size of ['100%', '200%']) {
      await page.evaluate((value) => (document.documentElement.style.fontSize = value), size);
      for (const width of [320, 390, 1280]) {
        await page.setViewportSize({ width, height: 700 });
        const sideways = await page.evaluate(
          () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
        );
        expect(sideways, `${name}, ${width}px, text ${size}`).toBe(0);
      }
    }
  }
});

/**
 * How many pixels of `element` and around it change with the focus by a
 * contrast of 3:1, which is how WCAG 2.2 measures a focus indicator.
 */
async function ringPixels(page: Page, element: Locator): Promise<number> {
  await element.scrollIntoViewIfNeeded();
  await element.blur();
  const { x, y, width, height } = (await element.boundingBox())!;
  const around = 6;
  const clip = { x: x - around, y: y - around, width: width + 2 * around, height: height + 2 * around };
  const picture = async () => (await page.screenshot({ clip, scale: 'css' })).toString('base64');
  const without = await picture();
  await element.focus();
  const focused = await picture();
  const blank = await page.context().newPage();
  const count = await blank.evaluate(
    async ([before, after]) => {
      const pixels = async (png: string) => {
        const image = new Image();
        image.src = `data:image/png;base64,${png}`;
        await image.decode();
        const canvas = Object.assign(document.createElement('canvas'), { width: image.width, height: image.height });
        const context = canvas.getContext('2d')!;
        context.drawImage(image, 0, 0);
        return context.getImageData(0, 0, image.width, image.height);
      };
      const luminance = ({ data }: ImageData, at: number) => {
        const [r, g, b] = [0, 1, 2].map((i) => {
          const c = data[at + i] / 255;
          return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
        });
        return 0.2126 * r + 0.7152 * g + 0.0722 * b;
      };
      const [a, b] = [await pixels(before), await pixels(after)];
      let count = 0;
      for (let row = 0; row < a.height; row++) {
        for (let column = 0; column < a.width; column++) {
          const at = 4 * (row * a.width + column);
          const [dark, light] = [luminance(a, at), luminance(b, at)].sort((one, other) => one - other);
          if ((light + 0.05) / (dark + 0.05) >= 3) count++;
        }
      }
      return count;
    },
    [without, focused] as const,
  );
  await blank.close();
  return count;
}

for (const [ground, css, more = ''] of [
  ['light', ''],
  ['light', 'impresspress-contact-form::part(button) { box-shadow: 0 1px 3px #0006; }', ' that gives the button a shadow'],
  // Custom properties of the page reach into the form, so its styles use none.
  ['light', ':root { --wrong: #c00; }', ' that has custom properties'],
  [
    'dark',
    `body { background: #14100d; color: #f5efe6; }
     impresspress-contact-form::part(button) { background: #f5c56b; color: #14100d; }
     impresspress-contact-form::part(field) { background: #2a211b; color: #f5efe6; }`,
  ],
]) {
  test(`what has the focus shows on a ${ground} page${more}`, async ({ page }) => {
    await open(page);
    if (css) await page.addStyleTag({ content: css });
    const form = page.locator('impresspress-contact-form');
    // The mark of a field the server refused is a shadow too, like half of the ring.
    await form.getByLabel('Your e-mail address').evaluate((field) => field.setAttribute('aria-invalid', 'true'));
    for (const element of [
      form.getByLabel('Your name'),
      form.getByLabel('Your e-mail address'),
      form.getByLabel('Your message'),
      form.getByRole('button', { name: 'Send message' }),
    ]) {
      const { width, height } = (await element.boundingBox())!;
      // As many as a line around it, one pixel wide, has.
      expect(await ringPixels(page, element)).toBeGreaterThan(2 * (width + height));
    }
  });
}

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { test, expect, type Page } from '@playwright/test';

/**
 * The bar over a draft site keeps its place, whatever the page has there.
 *
 * What lies on top, which style wins and when a script runs are the browser's
 * to say, so `bar.test.mjs` with its stand-in page cannot. Nothing else is
 * needed: the script is the file the sandbox serves, its tag comes after the
 * last byte as `blocks::dev::site_frame` puts it, and the pages are answered
 * here. CI runs this in Chromium; `playwright.config.ts` says how to run it in
 * WebKit and Firefox.
 */
const BAR = readFileSync(
  fileURLToPath(new URL('../../../impresspress-core/src/blocks/dev/assets/bar.js', import.meta.url)),
  'utf8',
);
const SITE = 'http://site.test';
const NAME = 'impresspress-draft-bar';

/** A link of the page's own where the bar is, as high in the stack as can be. */
const OWN_LINK =
  '<a href="/own" style="position: fixed; inset: auto 0 0; height: 120px; z-index: 2147483647">Own</a>';

/** Opens a page of a site with this in it, and returns the errors it reports. */
async function open(page: Page, { head = '', body = '' }) {
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.route(`${SITE}/**`, (route) => {
    const { pathname } = new URL(route.request().url());
    if (pathname === '/b/dev/static/bar.js') {
      return route.fulfill({ contentType: 'text/javascript', body: BAR });
    }
    const paragraphs = '<p>Bread, baked every morning.</p>'.repeat(60);
    return route.fulfill({
      contentType: 'text/html',
      body: `<!DOCTYPE html><html><head><title>${pathname}</title>${head}</head><body>${paragraphs}${body}<p id="end">The last line.</p></body></html>
<script src="/b/dev/static/bar.js" defer></script>
`,
    });
  });
  await page.goto(`${SITE}/`);
  return errors;
}

/** Clicks at the place of the bar's first link, on whatever is on top there. */
async function clickChangeThisSite(page: Page) {
  const link = await page.evaluate((name) => {
    const bar = document.querySelector(name)!.shadowRoot!;
    const { x, y, width, height } = bar.querySelector('a')!.getBoundingClientRect();
    return { x: x + width / 2, y: y + height / 2 };
  }, NAME);
  await page.mouse.click(link.x, link.y);
  // The page's own link goes somewhere too, and what is no link nowhere.
  await expect(page).toHaveURL(`${SITE}/b/dev/enter`, { timeout: 5_000 });
}

for (const pseudo of ['before', 'after']) {
  test(`the bar's element has no ::${pseudo} that a page could lay over it`, async ({ page }) => {
    await open(page, {
      head: `<style>${NAME}::${pseudo} { content: 'Own'; position: fixed; inset: auto 0 0; height: 120px; z-index: 2147483647 }</style>`,
    });
    const content = await page.evaluate(
      ([name, which]) => getComputedStyle(document.querySelector(name)!, which).content,
      [NAME, `::${pseudo}`],
    );
    expect(content).toBe('none');
    await clickChangeThisSite(page);
  });
}

test("a page with the script in its own head has the bar after the body, above the page's own link", async ({
  page,
}) => {
  const errors = await open(page, {
    head: '<script src="/b/dev/static/bar.js"></script>',
    body: OWN_LINK,
  });
  expect(errors).toEqual([]);
  expect(
    await page.evaluate(() => [...document.documentElement.children].map((it) => it.localName)),
  ).toEqual(['head', 'body', NAME]);

  // The room is measured, so the page's end is not under the bar.
  const [end, bar] = await page.evaluate((name) => {
    scrollTo(0, document.documentElement.scrollHeight);
    const nav = document.querySelector(name)!.shadowRoot!.querySelector('nav')!;
    return [
      document.querySelector('#end')!.getBoundingClientRect().bottom,
      nav.getBoundingClientRect().top,
    ];
  }, NAME);
  expect(end).toBeLessThanOrEqual(bar);
  await clickChangeThisSite(page);
});

test('the bar is above what the page has at the lower edge', async ({ page }) => {
  await open(page, { body: OWN_LINK });
  await clickChangeThisSite(page);
});

test("no style of the page's reaches the bar's element", async ({ page }) => {
  await open(page, {
    head: `<style>${NAME} { display: none !important; opacity: 0 !important; transform: translateY(200px) !important }</style>`,
  });
  const look = await page.evaluate((name) => {
    const { display, opacity, transform } = getComputedStyle(document.querySelector(name)!);
    return { display, opacity, transform };
  }, NAME);
  expect(look).toEqual({ display: 'block', opacity: '1', transform: 'none' });
  await clickChangeThisSite(page);
});

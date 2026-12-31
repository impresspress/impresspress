import { bootServiceWorker, runFromConsole } from './fixtures/dev-sandbox';
import { oneTimeCode, type LiveSite } from './fixtures/live-site';
import {
  button,
  expect,
  heading,
  publish,
  saveKey,
  signIn,
  siteFor,
  test,
} from './fixtures/owner-page';
import type { BrowserContext, Page } from '@playwright/test';

/**
 * A site goes from the browser it was made in to a server of somebody's own:
 * the bundle of `examples/pages-sandbox/build.sh`, served on `TEST_PORT`
 * (`playwright.pages.config.ts`), and the program itself, which each test starts
 * for its site (`fixtures/live-site.ts`).
 */

const ARRIVED = /^The pages have arrived\. Look at them there and press Publish\./;

const says = (page: Page) => page.locator('#online-says');

/** The sandbox with the example site, at "Put it online". */
async function openPutOnline(page: Page) {
  await bootServiceWorker(page);
  await page.goto('/b/dev/enter?to=online', { waitUntil: 'commit' });
  await page.waitForURL((url) => url.pathname === '/b/dev/online', { timeout: 60_000 });
}

/** Type where the site is, and press the button that names it. */
async function putOnline(page: Page, site: LiveSite) {
  await page.getByLabel('The address of your site').fill(site.address);
  const tab = page.waitForEvent('popup');
  await button(page, `Put it online at localhost:${site.port}`).click();
  return tab;
}

/** What a visitor gets at `path`. */
async function visit(context: BrowserContext, site: LiveSite, path: string) {
  return (await context.request.get(`${site.address}${path}`)).text();
}

test.beforeEach(() => test.setTimeout(180_000));

test('a site goes online with two presses', async ({ page, context, site, baseURL }) => {
  const owner = await context.newPage();
  await siteFor(owner, site, baseURL!);
  await owner.close();

  await openPutOnline(page);
  const tab = await putOnline(page, site);
  await expect(heading(tab)).toHaveText('New pages for your site');
  await expect(says(page)).toHaveText(ARRIVED);
  await expect(tab.getByRole('checkbox')).toHaveCount(0);
  await publish(tab, 1);
  await expect(says(page)).toHaveText(
    `Your site is online at localhost:${site.port}. Only this computer can open that address.`,
  );
  const [look] = await Promise.all([
    page.waitForEvent('popup'),
    page.getByRole('link', { name: 'Look at your site' }).click(),
  ]);
  await expect(look).toHaveURL(`${site.address}/`);
  await expect(heading(look)).toHaveText('Marigold Lane Bakery');

  // The page as it was made, without the bar of the browser it was made in.
  await page.goto('/b/dev/enter', { waitUntil: 'commit' });
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
  const { result } = await runFromConsole(page, 'dev_read_file', { path: 'site/index.html' });
  const online = await visit(context, site, '/');
  expect(online).toBe(result.content);
  expect(online).not.toContain('bar.js');

  await look.goto(`${site.address}/contact.html`);
  await look.getByLabel('Your name').fill('Ada');
  await look.getByLabel('Your e-mail address').fill('ada@example.com');
  await look.getByLabel('Your message').fill('A cake for twelve, please.');
  await look.getByRole('button', { name: 'Send message' }).click();
  await expect(look.locator('impresspress-contact-form').getByRole('status')).toContainText(
    'Thank you.',
  );
});

test('the key can be made after the pages came', async ({ page, context, site, baseURL }) => {
  const { code, fingerprint } = oneTimeCode();
  await site.start(fingerprint, { IMPRESSPRESS__SITE__SANDBOX_ADDRESSES: baseURL! });
  await openPutOnline(page);
  const tab = await putOnline(page, site);
  await expect(heading(tab)).toHaveText('Your site is not set up yet');
  await expect(tab.getByText('Leave this tab open')).toBeVisible();
  await expect(says(page)).toContainText('open the link the program printed');

  const link = await context.newPage();
  await link.goto(`${site.address}/b/site#${code}`);
  await saveKey(link);
  await button(link, 'Open my site').click();
  await expect(heading(link)).toHaveText('Your site');

  await tab.bringToFront();
  await tab.evaluate(() => window.dispatchEvent(new Event('focus')));
  await publish(tab, 1);
  await expect(says(page)).toContainText('Your site is online');
});

test('a reload of the page behind does not lose the hand-over', async ({
  page,
  context,
  site,
  baseURL,
}) => {
  const owner = await context.newPage();
  const { key } = await siteFor(owner, site, baseURL!);
  await button(owner, 'Sign out').click();
  await owner.close();

  await openPutOnline(page);
  const tab = await putOnline(page, site);
  await expect(tab.getByText('are here.')).toBeVisible();
  // Its session has ended as well, so it is led through the entry page.
  await context.clearCookies({ domain: new URL(baseURL!).hostname });
  await page.reload({ waitUntil: 'commit' });
  await expect(says(page)).toHaveText(ARRIVED, { timeout: 60_000 });

  // The site has lost the pages, and gets them again.
  await tab.reload();
  await expect(tab.getByText('are here.')).toBeVisible();
  await signIn(tab, key);
  await publish(tab, 1);
  await expect(says(page)).toContainText('Your site is online');
});

test('a pasted link leaves only the address, and nothing goes past the card', async ({
  page,
  site,
}) => {
  await openPutOnline(page);
  const asked: string[] = [];
  page.on('request', (request) => asked.push(request.url() + (request.postData() ?? '')));
  const field = page.getByLabel('The address of your site');
  const { code } = oneTimeCode();
  await field.fill(`https://a-long-name-for-a-bakery.example.com:8443/b/site#${code}`);
  await expect(field).toHaveValue('https://a-long-name-for-a-bakery.example.com:8443/');
  await expect(says(page)).toContainText('Only the address stays here.');

  await page.setViewportSize({ width: 320, height: 640 });
  await page.addStyleTag({ content: 'html { font-size: 200% !important }' });
  const past = await page.locator('#online-hand-over').evaluate((form) =>
    [...form.querySelectorAll<HTMLElement>('.btn, input, p')]
      .filter((it) => it.checkVisibility())
      .filter((it) => it.getBoundingClientRect().right > form.getBoundingClientRect().right + 1)
      .map((it) => it.textContent),
  );
  expect(past).toEqual([]);

  await field.fill('http://192.168.1.20:8090');
  await button(page, 'Put it online').click();
  await expect(says(page)).toContainText('This address works only in your own network');
  await expect(field).toBeFocused();

  // Nobody is at this address.
  await putOnline(page, Object.assign(site, { port: 9 }));
  await expect(says(page)).toContainText('No answer from localhost:9 yet.', { timeout: 30_000 });
  const kept = await page.evaluate(() => JSON.stringify([sessionStorage, localStorage]));
  expect([kept, ...asked].join()).not.toContain('code_');
});

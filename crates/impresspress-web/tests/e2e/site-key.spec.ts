import type { Page } from '@playwright/test';
import { networkAddress, oneTimeCode } from './fixtures/live-site';
import {
  button,
  expect,
  heading,
  isFitForAPhone,
  makeKey,
  openSandbox,
  publish,
  putOnline,
  saveKey,
  signIn,
  test,
  testWithSandbox,
} from './fixtures/owner-page';

/**
 * The page of a site's owner, `/b/site`: from the link that made the site to
 * its key, and from the key to the site (`playwright.site.config.ts`).
 */

/**
 * What a tab hears when somebody comes back to it. Playwright holds every tab
 * for one that is looked at, so none hears it by itself.
 */
const seen = (tab: Page) => tab.evaluate(() => void window.dispatchEvent(new Event('focus')));

test('the link makes the key, and leaves nothing of the code', async ({ page, site }) => {
  const asked: string[] = [];
  const refused: string[] = [];
  page.on('request', (request) => asked.push(request.url()));
  page.on('console', (message) => message.type() === 'error' && refused.push(message.text()));

  const { code, fingerprint } = oneTimeCode();
  await site.start(fingerprint);
  await page.goto(`${site.address}/`);
  await page.goto(`${site.address}/b/site#${code}`);
  await expect(heading(page)).toHaveText('Save the key to your site');
  expect(page.url()).toBe(`${site.address}/b/site`);
  await expect(page.getByLabel('Address of your site')).toHaveValue(`localhost:${site.port}`);
  await isFitForAPhone(page);

  await expect(button(page, 'Open my site')).toBeDisabled();
  const key = await saveKey(page);
  await button(page, 'Open my site').click();
  await expect(heading(page)).toHaveText('Your site');
  await expect(page.getByText('Nothing is online yet.')).toBeVisible();
  await isFitForAPhone(page);

  await page.goBack();
  expect(page.url()).toBe(`${site.address}/`);
  await page.goForward();
  await expect(heading(page)).toHaveText('Your site');
  expect(page.url()).toBe(`${site.address}/b/site`);

  for (const url of asked) {
    expect(url).not.toContain(code);
    expect(url).not.toContain(key);
  }
  // The page of a site without a version is a 404.
  expect(refused.filter((it) => !it.includes('404'))).toEqual([]);

  // The same link once more: it was used, so no other key is shown.
  await page.goto('about:blank');
  await page.goto(`${site.address}/b/site#${code}`);
  await expect(heading(page)).toHaveText('This link does not work');
  await expect(page.getByText('This link was already used')).toBeVisible();
  await expect(page.getByRole('status')).toBeEmpty();
  await expect(page.locator('input')).toHaveCount(0);
  await isFitForAPhone(page);
  await button(page, 'Go to my site').click();
  await expect(heading(page)).toHaveText('Your site');
});

test('sign out, and in again with the key', async ({ page, site }) => {
  const { key } = await makeKey(page, site);
  await button(page, 'Sign out').click();
  await expect(heading(page)).toHaveText('Open your site');
  await expect(page.getByRole('status')).toHaveText('You are signed out.');
  await isFitForAPhone(page);
  await page.reload();
  await expect(heading(page)).toHaveText('Open your site');

  await signIn(page, 'site_00000000000000000000000000000000');
  await expect(page.getByRole('status')).toHaveText('That is not the key of this site.');
  await expect(page.getByLabel('Your key')).toBeFocused();
  // With the keyboard alone.
  await page.keyboard.type(key);
  await page.keyboard.press('Enter');
  await expect(heading(page)).toHaveText('Your site');
  await page.reload();
  await expect(heading(page)).toHaveText('Your site');
});

test('a link that was used after it showed a key says that this key is not set', async ({
  page,
  site,
  browser,
}) => {
  const { code, fingerprint } = oneTimeCode();
  await site.start(fingerprint);
  const second = await (await browser.newContext()).newPage();
  for (const tab of [page, second]) {
    await tab.goto(`${site.address}/b/site#${code}`);
    await saveKey(tab);
  }
  await button(page, 'Open my site').click();
  await expect(heading(page)).toHaveText('Your site');
  await button(second, 'Open my site').click();
  await expect(heading(second)).toHaveText('This link does not work');
  await expect(second.getByRole('status')).toContainText('The key you just saw was not set.');
  await isFitForAPhone(second);
  await second.context().close();
});

test('nothing moves the page on while the key is being replaced', async ({ page, site }) => {
  const { key } = await makeKey(page, site);
  await button(page, 'Replace the key').click();
  await saveKey(page, 'The new key');
  await page.getByLabel('The key you have now').fill(key);
  let answer = () => {};
  const held = new Promise<void>((resolve) => (answer = resolve));
  await page.route('**/b/site/api/key', async (route) => {
    await held;
    await route.continue();
  });
  await button(page, 'Replace the key').click();
  await expect(button(page, 'Keep the key I have')).toBeDisabled();
  await expect(button(page, 'Copy')).toBeDisabled();
  await page.route('**/b/site/api/state', (route) => route.abort());
  answer();

  // The site has the new key, and then the connection is gone for a while.
  await expect(heading(page)).toHaveText('The site did not answer');
  await expect(page.getByRole('status')).toContainText('The key was replaced.');
  await isFitForAPhone(page);
  await page.unroute('**/b/site/api/state');
  await button(page, 'Try again').click();
  await expect(heading(page)).toHaveText('Your site');
  await expect(page.getByRole('status')).toContainText('The key was replaced.');
});

test('a replacement whose answer is lost does not cost the new key', async ({ page, site }) => {
  const { key } = await makeKey(page, site);
  await button(page, 'Replace the key').click();
  const newKey = await saveKey(page, 'The new key');
  await page.getByLabel('The key you have now').fill(key);
  // The site replaces the key, and its answer does not arrive.
  await page.route('**/b/site/api/key', async (route) => {
    await route.fetch();
    await route.abort();
  });
  await button(page, 'Replace the key').click();
  await expect(page.getByRole('status')).toContainText('press "Replace the key" again');
  await isFitForAPhone(page);

  const warning = 'the key may already be replaced. Keep both keys.';
  const state = '**/b/site/api/state';
  await page.route(state, (route) => route.fulfill({ json: { key_set: false, signed_in: false } }));
  await button(page, 'Keep the key I have').click();
  await expect(heading(page)).toHaveText('Your site is not set up yet');
  await expect(page.getByRole('status')).toContainText(warning);
  await page.unroute(state);

  await page.reload();
  await button(page, 'Sign out').click();
  await signIn(page, newKey);
  await expect(heading(page)).toHaveText('Your site');
});

test('a replacement whose answer is lost can be sent again', async ({ page, site }) => {
  const { key } = await makeKey(page, site);
  await button(page, 'Replace the key').click();
  await saveKey(page, 'The new key');
  await page.getByLabel('The key you have now').fill(key);
  await page.route('**/b/site/api/key', async (route) => {
    await route.fetch();
    await route.abort();
  });
  await button(page, 'Replace the key').click();
  await expect(page.getByRole('status')).toContainText('Keep both keys');
  await page.unroute('**/b/site/api/key');
  await button(page, 'Replace the key').click();
  await expect(heading(page)).toHaveText('Your site');
  await expect(page.getByRole('status')).toContainText('The key was replaced.');
});

test('a new key ends the sign-in of every other window', async ({ page, site, browser }) => {
  const { key } = await makeKey(page, site);
  const second = await (await browser.newContext()).newPage();
  await second.goto(`${site.address}/b/site`);
  await signIn(second, key);
  await expect(heading(second)).toHaveText('Your site');

  await button(page, 'Replace the key').click();
  await expect(heading(page)).toHaveText('Replace the key');
  await isFitForAPhone(page);
  const newKey = await saveKey(page, 'The new key');
  await page
    .getByLabel('The key you have now')
    .fill(newKey.replace('site_', 'site_0').slice(0, 37));
  await button(page, 'Replace the key').click();
  await expect(page.getByRole('status')).toHaveText('That is not the key of this site.');
  await expect(page.getByLabel('The new key')).toHaveValue(newKey);
  await page.getByLabel('The key you have now').fill(key);
  await button(page, 'Replace the key').click();
  await expect(page.getByRole('status')).toContainText('The key was replaced.');

  await second.reload();
  await expect(heading(second)).toHaveText('Open your site');
  await signIn(second, key);
  await expect(second.getByRole('status')).toHaveText('That is not the key of this site.');
  await signIn(second, newKey);
  await expect(heading(second)).toHaveText('Your site');
  await second.context().close();
});

test('a lost key: a fresh link, a setting and a new start', async ({ page, site }) => {
  const { key: lost } = await makeKey(page, site);
  await button(page, 'Sign out').click();
  await button(page, 'I lost the key').click();
  await expect(heading(page)).toHaveText('Get a new key');
  await page.getByText('If you cannot do that').click();
  await isFitForAPhone(page);
  const link = await page.getByLabel('The link').inputValue();
  const value = await page.getByLabel('The value').inputValue();
  expect(link).toMatch(new RegExp(`^${site.address}/b/site#code_`));

  await site.stop();
  await site.start(value);
  // In the tab that still shows the page, which loads nothing.
  await page.goto(link);
  await expect(heading(page)).toHaveText('Save the key to your site');
  expect(page.url()).toBe(`${site.address}/b/site`);
  const key = await saveKey(page);
  await button(page, 'Open my site').click();
  await expect(heading(page)).toHaveText('Your site');
  await button(page, 'Sign out').click();
  await signIn(page, lost);
  await expect(page.getByRole('status')).toHaveText('That is not the key of this site.');
  await signIn(page, key);
  await expect(heading(page)).toHaveText('Your site');
});

test('a lost key: the program started again with --new-key', async ({ page, site }) => {
  const { key: lost } = await makeKey(page, site);
  await button(page, 'Sign out').click();
  await button(page, 'I lost the key').click();
  await expect(page.getByText('with --new-key at the end of the line')).toBeVisible();
  await expect(page.getByLabel('The link')).toBeHidden();
  await isFitForAPhone(page);
  // In two lines it reads as two words, and is typed as two.
  const size = page.viewportSize();
  for (let width = 320; width <= 420; width += 10) {
    await page.setViewportSize({ width, height: 640 });
    const lines = await page.getByText('--new-key', { exact: true }).evaluateAll((all) => {
      return all.map((it) => it.getClientRects().length);
    });
    expect(lines, `at ${width} px`).toEqual([1, 1]);
  }
  if (size) await page.setViewportSize(size);

  await site.stop();
  const link = await site.startByHand(['--new-key']);
  const second = await page.context().newPage();
  await second.goto(link);
  const key = await saveKey(second);
  await button(second, 'Open my site').click();
  await expect(heading(second)).toHaveText('Your site');
  // The first tab goes on by itself.
  await page.bringToFront();
  await seen(page);
  await expect(heading(page)).toHaveText('Your site');
  await button(page, 'Sign out').click();
  await signIn(page, lost);
  await expect(page.getByRole('status')).toHaveText('That is not the key of this site.');
  await signIn(page, key);
  await expect(heading(page)).toHaveText('Your site');
});

testWithSandbox('a key made in another tab lets the first go on', async ({
  page,
  site,
  sandbox,
}) => {
  const { code, fingerprint } = oneTimeCode();
  await site.start(fingerprint, { IMPRESSPRESS__SITE__SANDBOX_ADDRESSES: sandbox });
  const files = [{ path: 'index.html', text: '<!doctype html><title>Bakery</title>Bread' }];
  await openSandbox(page, site, sandbox, null, files);
  const tab = await putOnline(page);
  await expect(heading(tab)).toHaveText('Your site is not set up yet');
  await expect(tab.getByText(`New pages from ${sandbox} are here.`)).toBeVisible();
  await isFitForAPhone(tab);

  const second = await page.context().newPage();
  await second.goto(`${site.address}/b/site#${code}`);
  await saveKey(second);
  await button(second, 'Open my site').click();
  await expect(heading(second)).toHaveText('Your site');

  await tab.bringToFront();
  await seen(tab);
  await expect(heading(tab)).toHaveText('New pages for your site');
  await isFitForAPhone(tab);
  await publish(tab, 1);
});

test('without its owner and without an answer the page says what to do', async ({ page, site }) => {
  const { code, fingerprint } = oneTimeCode();
  await site.start(fingerprint);
  await page.goto(`${site.address}/b/site`);
  await expect(heading(page)).toHaveText('Your site is not set up yet');
  await isFitForAPhone(page);

  await button(page, 'I lost the link').click();
  await expect(heading(page)).toHaveText('Get a new link');
  await isFitForAPhone(page);
  await page.getByText('If you cannot do that').click();
  await expect(page.getByLabel('The link')).toHaveValue(/#code_/);
  await isFitForAPhone(page);
  await button(page, 'I found the link').click();
  await expect(heading(page)).toHaveText('Your site is not set up yet');

  await page.route('**/b/site/api/code', (route) => route.abort());
  await page.goto(`${site.address}/b/site#${code}`);
  await expect(heading(page)).toHaveText('The site did not answer');
  await page.unroute('**/b/site/api/code');
  await button(page, 'Try again').click();
  const key = await saveKey(page);
  await site.stop();
  await button(page, 'Open my site').click();
  await expect(page.getByRole('status')).toContainText('The site did not answer.');
  await expect(page.getByLabel('The key', { exact: true })).toHaveValue(key);
  await site.start(fingerprint);
  await button(page, 'Open my site').click();
  await expect(heading(page)).toHaveText('Your site');

  await page.route('**/b/site/api/state', (route) => route.abort());
  await page.reload();
  await expect(heading(page)).toHaveText('The site did not answer');
  await isFitForAPhone(page);
  await page.unroute('**/b/site/api/state');
  await button(page, 'Try again').click();
  await expect(heading(page)).toHaveText('Your site');
});

test('over plain http from another computer there is no field for the key', async ({
  page,
  site,
}) => {
  const address = networkAddress();
  test.skip(!address, 'this computer is in no network');
  const { code, fingerprint } = oneTimeCode();
  await site.start(fingerprint);
  for (const hash of ['', `#${code}`]) {
    await page.goto('about:blank');
    await page.goto(`http://${address}:${site.port}/b/site${hash}`);
    await expect(page.getByText('The key must not travel over an unprotected')).toBeVisible();
    await expect(page.locator('input')).toHaveCount(0);
    expect(page.url()).toBe(`http://${address}:${site.port}/b/site`);
  }
  await isFitForAPhone(page);

  // Nor does the site take it from there.
  const status = await page.evaluate(
    async (sent) => {
      const answer = await fetch('/b/site/api/key', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(sent),
      });
      return [answer.status, await answer.json()];
    },
    { code, key: 'site_00000000000000000000000000000000' },
  );
  expect(status).toEqual([403, { error: 'needs_https' }]);
});

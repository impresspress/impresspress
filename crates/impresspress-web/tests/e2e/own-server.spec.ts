import type { Page } from '@playwright/test';
import { bootServiceWorker } from './fixtures/dev-sandbox';
import type { LiveSite } from './fixtures/live-site';
import {
  button,
  download,
  expect,
  heading,
  openLink,
  openZip,
  publish,
  replaceWholeSite,
  signIn,
  siteFor,
  status,
  testWithTwoSites as test,
  write,
} from './fixtures/owner-page';
import {
  ARRIVED,
  addressOfSite,
  changeThisSite,
  chooseZip,
  goToPutOnline,
  handOver,
  isOnline,
  openPutOnline,
  pressPublishTheChange,
  pressPutOnline,
  replaceTheSite,
  run,
  says,
} from './fixtures/pages-workspace';

/**
 * The whole way of a site in one piece, as a person walks it: from the example
 * in the browser to a server of its owner, changed there, and on to a second
 * server. The bundle of `examples/pages-sandbox/build.sh` is served on
 * `TEST_PORT`, and each site is the program itself
 * (`playwright.own-server.config.ts`).
 *
 * What each page says and does by itself is in the specs of that page:
 * `pages-*.spec.ts` for the browser workspace, `site-*.spec.ts` for the site.
 */

const HOURS = 'Sunday: 8:00 to 13:00';

/** Change the words `from` of the start page into `to`, as an assistant does. */
async function rewrite(page: Page, from: string, to: string) {
  const { content, sha256 } = await run(page, 'dev_read_file', { path: 'site/index.html' });
  expect(content).toContain(from);
  await run(page, 'dev_write_file', {
    path: 'site/index.html',
    content: content.replace(from, to),
    expected_sha256: sha256,
  });
}

/** A visitor who opens the site reads `text`, on a page with its style and pictures. */
async function reads(visitor: Page, site: LiveSite, text: string) {
  await visitor.goto(`${site.address}/`);
  await expect(visitor.locator('main')).toContainText(text);
  // The colour is from the example's `styles.css`.
  await expect(visitor.locator('body')).toHaveCSS('background-color', 'rgb(255, 253, 248)');
  const pictures = visitor.locator('main img');
  await expect(pictures).not.toHaveCount(0);
  for (const picture of await pictures.all()) {
    await expect(picture).not.toHaveJSProperty('naturalWidth', 0);
  }
}

/** The owner reads `message` in the list, and goes back to the site. */
async function findsMessage(owner: Page, message: string) {
  await button(owner, 'Read your messages').click();
  await expect(heading(owner)).toHaveText('Your messages');
  await expect(owner.getByText('1 message.')).toBeVisible();
  await expect(owner.getByRole('listitem')).toContainText(message);
  await button(owner, 'Back to your site').click();
  await expect(heading(owner)).toHaveText('Your site');
}

test('from the example to a server of its own, and on to a second one', async ({
  page,
  site,
  other,
  folder,
  browser,
  baseURL,
}) => {
  test.setTimeout(300_000);
  const settings = { IMPRESSPRESS__SITE__SANDBOX_ADDRESSES: baseURL! };
  const visitor = await (await browser.newContext()).newPage();
  const message = 'A cake for twelve, please.';

  await test.step('the example becomes a site of its own', async () => {
    await bootServiceWorker(page);
    await changeThisSite(page);
    await rewrite(page, HOURS, 'Sunday: closed');
    const { places } = await run(page, 'site_places', {});
    expect(places.map(({ place }: { place: string }) => place)).toEqual(['own_server', 'download']);
  });

  const tab = await test.step('it goes online', async () => {
    await goToPutOnline(page);
    const link = await site.startByHand([], settings);
    const owner = await page.context().newPage();
    await openLink(owner, link);
    await owner.close();
    const tab = await handOver(page, site);
    await expect(says(page)).toHaveText(ARRIVED);
    await publish(tab, 1);
    await expect(says(page)).toHaveText(isOnline(site));
    await reads(visitor, site, 'Sunday: closed');
    return tab;
  });

  await test.step('a visitor writes, and the owner reads it', async () => {
    await write(visitor, site, message);
    await findsMessage(tab, message);
  });

  await test.step('a change goes online, to the same tab', async () => {
    await changeThisSite(page);
    await rewrite(page, 'Sunday: closed', 'Sunday: 9:00 to 12:00');
    await goToPutOnline(page);
    await expect(page.getByRole('heading', { name: 'Your site is online' })).toBeVisible();
    await expect(says(page)).toHaveText(new RegExp(`, as version 1 at localhost:${site.port}\\.`));
    await pressPublishTheChange(page, site);
    await expect(heading(tab)).toHaveText('New pages for your site');
    await expect(tab.getByText('Changed (1)')).toBeVisible();
    await expect(tab.getByLabel('Replace the whole site')).toHaveCount(0);
    await publish(tab, 2);
    await expect(says(page)).toHaveText(isOnline(site));
    await reads(visitor, site, 'Sunday: 9:00 to 12:00');
  });

  await test.step('the change is undone', async () => {
    await button(tab, 'Undo').click();
    await button(tab, 'Put it back online').click();
    await expect(status(tab)).toHaveText(/^Version 1 of .* is back online\.$/);
    await reads(visitor, site, 'Sunday: closed');
  });

  await test.step('it moves to a second server, with its message', async () => {
    const zip = await download(tab, folder, true);
    // Two sites on one computer share their cookies.
    const there = await (await browser.newContext()).newPage();
    await openLink(there, await other.startByHand());
    await openZip(there, zip);
    await button(there, 'Publish').click();
    await expect(heading(there)).toHaveText('Messages from the zip');
    await button(there, "Add them to this site's messages").click();
    await expect(heading(there)).toHaveText('Your site');
    await findsMessage(there, message);
    await reads(visitor, other, 'Sunday: closed');
  });
});

/** Change the start page, and publish that from "Put it online" in `tab`. */
async function publishesChange(
  page: Page,
  tab: Page,
  site: LiveSite,
  [from, to]: [string, string],
  version: number,
) {
  await changeThisSite(page);
  await rewrite(page, from, to);
  await goToPutOnline(page);
  await pressPublishTheChange(page, site);
  await expect(tab.getByText('Changed (1)')).toBeVisible();
  await expect(tab.getByLabel('Replace the whole site')).toHaveCount(0);
  await publish(tab, version);
  await expect(says(page)).toHaveText(isOnline(site));
}

test('a change goes online as the next version, and an old one is refused', async ({
  page,
  site,
  browser,
  baseURL,
}) => {
  test.setTimeout(300_000);
  const visitor = await (await browser.newContext()).newPage();
  const owner = await page.context().newPage();
  const { key } = await siteFor(owner, site, baseURL!);
  await owner.close();
  await openPutOnline(page);
  const tab = await handOver(page, site);
  await publish(tab, 1);
  await expect(says(page)).toHaveText(isOnline(site));
  await publishesChange(page, tab, site, [HOURS, 'Sunday: closed'], 2);

  await test.step('another device puts something else online', async () => {
    const there = await (await browser.newContext()).newPage();
    await openPutOnline(there);
    const tabThere = await handOver(there, site);
    await signIn(tabThere, key);
    await expect(heading(tabThere)).toHaveText('New pages for your site');
    await replaceWholeSite(tabThere);
    await publish(tabThere, 3);
    await reads(visitor, site, HOURS);
    await there.context().close();
  });

  await test.step('what follows the version before it is refused', async () => {
    await changeThisSite(page);
    await rewrite(page, 'Sunday: closed', 'Sunday: 9:00 to 12:00');
    await goToPutOnline(page);
    await pressPublishTheChange(page, site);
    await expect(
      tab.getByText(/^Version 3 has been online since .* Publishing them now would undo it\.$/),
    ).toBeVisible();
    await expect(button(tab, 'Publish')).toHaveCount(0);
    await reads(visitor, site, HOURS);
  });

  await test.step('the way that the refusal names works', async () => {
    await page.getByText('Your site did not take the change?').click();
    await button(page, `Replace everything at localhost:${site.port}`).click();
    await expect(heading(tab)).toHaveText('New pages for your site');
    await replaceWholeSite(tab);
    await publish(tab, 4);
    await reads(visitor, site, 'Sunday: 9:00 to 12:00');
  });

  await test.step('and the next change is one again', async () => {
    await publishesChange(page, tab, site, ['Sunday: 9:00 to 12:00', 'Sunday: open'], 5);
    await reads(visitor, site, 'Sunday: open');
  });
});

test('what goes online while the browser workspace is at another page is known there', async ({
  page,
  site,
  browser,
  baseURL,
}) => {
  test.setTimeout(300_000);
  const owner = await page.context().newPage();
  await siteFor(owner, site, baseURL!);
  await owner.close();
  await openPutOnline(page);
  const tab = await handOver(page, site);
  await expect(says(page)).toHaveText(ARRIVED);
  await changeThisSite(page);
  await publish(tab, 1);

  await goToPutOnline(page);
  await expect(says(page)).toHaveText(isOnline(site));
  await publishesChange(page, tab, site, [HOURS, 'Sunday: closed'], 2);
  const visitor = await (await browser.newContext()).newPage();
  await reads(visitor, site, 'Sunday: closed');
});

/**
 * Hold everything in `page`, as a phone does with a tab that nobody looks at:
 * no script runs, no timer ends, and messages wait. What this returns wakes it.
 *
 * An open dialog does that. The protocol's own state, `frozen`, is for a hidden
 * tab, and Playwright keeps every tab visible.
 */
async function putToSleep(page: Page) {
  const shown = page.waitForEvent('dialog');
  const over = page.evaluate(() => window.alert('Asleep'));
  const dialog = await shown;
  return async () => {
    await dialog.accept();
    await over;
  };
}

test('the zip of a live site opens here', async ({ page, site, folder, browser, baseURL }) => {
  test.setTimeout(300_000);
  await openPutOnline(page);
  await siteFor(await page.context().newPage(), site, baseURL!);
  const tab = await handOver(page, site);
  await publish(tab, 1);
  await write(await (await browser.newContext()).newPage(), site, 'A cake for twelve, please.');
  const zip = await download(tab, folder, true);

  // Another browser, which has the example.
  const elsewhere = await (await browser.newContext({ baseURL })).newPage();
  await bootServiceWorker(elsewhere);
  await changeThisSite(elsewhere);
  await rewrite(elsewhere, HOURS, 'Sunday: closed');
  await goToPutOnline(elsewhere);
  await elsewhere.goto('/b/dev/open');
  await chooseZip(elsewhere, zip);
  const question = elsewhere.getByRole('region', { name: 'Replace the site that is here?' });
  await expect(question).toContainText(
    `This zip was downloaded from localhost:${site.port}, version 1.`,
  );
  await expect(question).toContainText('The messages in this zip stay where they are.');
  await replaceTheSite(elsewhere);
  await elsewhere.goto('/');
  await expect(elsewhere.getByText(HOURS)).toBeVisible();

  // The messages are not here, and neither is where the site is online: no zip
  // says where the pages go next.
  await changeThisSite(elsewhere);
  const { messages } = await run(elsewhere, 'site_read_messages', {});
  expect(messages).toEqual([]);
  expect((await run(elsewhere, 'site_places', {})).online).toBeNull();
});

test('going back past a zip asks before it replaces what is online', async ({
  page,
  site,
  folder,
  baseURL,
}) => {
  test.setTimeout(300_000);
  await openPutOnline(page);
  await siteFor(await page.context().newPage(), site, baseURL!);
  const tab = await handOver(page, site);
  await publish(tab, 1);
  const zip = await download(tab, folder, false);
  await publishesChange(page, tab, site, [HOURS, 'Sunday: closed'], 2);

  /** Nothing is online from here, and the site asks for the tick. */
  const isAnotherSite = async () => {
    await goToPutOnline(page);
    await expect(page.getByRole('heading', { name: 'Your site is online' })).toHaveCount(0);
    // To the tab that is open.
    await addressOfSite(page).fill(site.address);
    await pressPutOnline(page, site);
    await expect(heading(tab)).toHaveText('New pages for your site');
    await replaceWholeSite(tab);
  };
  await page.goto('/b/dev/open');
  await chooseZip(page, zip);
  await replaceTheSite(page);
  await isAnotherSite();
  await publish(tab, 3);
  await expect(says(page)).toHaveText(isOnline(site));

  await changeThisSite(page);
  const { generations } = await run(page, 'dev_list_generations', {});
  await run(page, 'dev_rollback', { id: generations[1].id });
  await isAnotherSite();
  await publish(tab, 4);
  await expect(says(page)).toHaveText(isOnline(site));
});

/** In a project of its own (`playwright.own-server.config.ts`). */
test('the browser workspace sleeps for two minutes', async ({
  page,
  context,
  site,
  baseURL,
}) => {
  test.setTimeout(300_000);
  const owner = await context.newPage();
  await siteFor(owner, site, baseURL!);
  await owner.close();
  // The rounds that are answered, as the site's tab hears it.
  await context.addInitScript(() => {
    const rounds: unknown[] = [];
    Object.assign(window, { rounds });
    window.addEventListener('message', ({ data }) => {
      if (data?.type === 'impresspress-site:files') rounds.push(data.round);
    });
  });
  // The site's page comes only once the tab behind it is asleep.
  let wake = async () => {};
  await context.route(`${site.address}/b/site`, async (route) => {
    wake = await putToSleep(page);
    await route.continue();
  });

  await openPutOnline(page);
  const tab = await handOver(page, site);
  const wakesAt = Date.now() + 120_000;
  await expect(tab.getByText('did not answer. Go back to it once')).toBeVisible({
    timeout: 90_000,
  });
  await tab.waitForTimeout(wakesAt - Date.now());

  // Going back to it once is enough.
  await wake();
  await expect(says(page)).toHaveText(ARRIVED);
  await publish(tab, 1);
  await expect(says(page)).toHaveText(isOnline(site));
  const rounds = await tab.evaluate(() => (window as unknown as { rounds: number[] }).rounds);
  // Sixty questions of one round were waiting when it woke.
  expect(rounds).toHaveLength(1);
});

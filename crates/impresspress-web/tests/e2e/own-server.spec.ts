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
  asksAbout,
  changeThisSite,
  chooseZip,
  goToPutOnline,
  handOver,
  isOnline,
  openPutOnline,
  pressChangeThisSite,
  pressPublishTheChange,
  pressPutOnline,
  question,
  replaceTheSite,
  run,
  says,
  takeTheSite,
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
    await expect(says(page)).toHaveText(
      new RegExp(
        `version 1 of localhost:${site.port}, .* Only your site knows whether something newer is online`,
      ),
    );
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
    await expect(
      tab.getByText(`Press "Change this site" below, here at localhost:${site.port}.`),
    ).toBeVisible();
    await expect(button(tab, 'Publish')).toHaveCount(0);
    await reads(visitor, site, HOURS);
  });

  await test.step('"Replace everything" puts the older pages in its place', async () => {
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
 * Press "Publish the change" in `page`. The pages arrive in `tab`, the one of the
 * site that opened `page`, or in a new one where the browser does not find it.
 */
async function bringsBack(page: Page, tab: Page, site: LiveSite) {
  const before = page.context().pages();
  await pressPublishTheChange(page, site);
  await expect(says(page)).toHaveText(ARRIVED);
  const opened = page.context().pages().filter((it) => !before.includes(it));
  return opened.length > 0 ? opened[0] : tab;
}

/** The same from any page of the workspace, with a change that the site takes. */
async function publishesBack(page: Page, tab: Page, site: LiveSite) {
  await goToPutOnline(page);
  const there = await bringsBack(page, tab, site);
  await expect(there.getByText('Changed (1)')).toBeVisible();
  await expect(there.getByLabel('Replace the whole site')).toHaveCount(0);
  return there;
}

test('a site is changed from a browser that never saw it, and what is outdated leads there', async ({
  page,
  site,
  browser,
  baseURL,
}) => {
  test.setTimeout(400_000);
  const visitor = await (await browser.newContext()).newPage();
  const { key } = await siteFor(await page.context().newPage(), site, baseURL!);
  const host = `localhost:${site.port}`;
  await openPutOnline(page);
  const tab = await handOver(page, site);
  await publish(tab, 1);
  await expect(says(page)).toHaveText(isOnline(site));
  await publishesChange(page, tab, site, [HOURS, 'Sunday: closed'], 2);
  await write(visitor, site, 'A cake for twelve, please.');

  await test.step('from another browser, which is empty', async () => {
    const owner = await (await browser.newContext({ baseURL })).newPage();
    await owner.goto(`${site.address}/b/site`);
    await signIn(owner, key);
    // A host of the workspace answers with its start page where it has no file, and
    // the plain one of this test does not.
    await owner
      .context()
      .route(
        '**/b/dev/enter?to=change',
        async (route) => route.fulfill({ response: await route.fetch({ url: `${baseURL}/` }) }),
        { times: 1 },
      );
    const there = await pressChangeThisSite(owner, host);
    const asked = question(there, host);
    await expect(asked).toContainText('version 2, 7 files');
    await expect(asked).toContainText('Is this the address of your own site?');
    // The example is nobody's work.
    await expect(asked.getByText('There is work in this browser')).toBeHidden();
    await takeTheSite(there, host);
    await there.getByRole('link', { name: 'Change it', exact: true }).click();
    await there.waitForURL((url) => url.pathname === '/b/dev', {
      timeout: 60_000,
    });

    // What an assistant learns: it is a real site, where it is, and no message.
    await expect(there.locator('#dev-console-run')).toBeEnabled({
      timeout: 60_000,
    });
    const { online } = await run(there, 'dev_status', {});
    expect(online).toMatchObject({ address: site.address, version: 2 });
    expect((await run(there, 'site_read_messages', {})).messages).toEqual([]);
    await rewrite(there, 'Sunday: closed', 'Sunday: 9:00 to 12:00');
    await reads(visitor, site, 'Sunday: closed');

    await publish(await publishesBack(there, owner, site), 3);
    await expect(says(there)).toHaveText(isOnline(site));
    await reads(visitor, site, 'Sunday: 9:00 to 12:00');
    await there.context().close();
  });

  await test.step('back in the first browser', async () => {
    await changeThisSite(page);
    await rewrite(page, 'Sunday: closed', 'Sunday: open');
    await goToPutOnline(page);
    await pressPublishTheChange(page, site);
    await expect(heading(tab)).toHaveText('These pages cannot go online');

    const again = await pressChangeThisSite(tab, host);
    const asked = question(again, host);
    await expect(asked).toContainText('version 3, 7 files');
    // It is known here by now.
    await expect(asked.getByText('Is this the address of your own site?')).toBeHidden();
    await expect(asked.getByText('There is work in this browser')).toBeVisible();
    await expect(asked.getByRole('link', { name: 'Download what is here' })).toBeVisible();
    await expect(heading(tab)).toHaveText('Your site');
    await takeTheSite(again, host);
    await page.close();
    await changeThisSite(again);
    await rewrite(again, 'Sunday: 9:00 to 12:00', 'Sunday: open');
    await publish(await publishesBack(again, tab, site), 4);
    await reads(visitor, site, 'Sunday: open');
  });
});

test('a site that was built at the earlier address is changed at the first one', async ({
  site,
  browser,
  baseURL,
}) => {
  test.setTimeout(300_000);
  // The same workspace at a second address, with a storage of its own. Both were
  // visited before, because the plain host of this test has no page `/b/dev/enter`.
  const earlier = baseURL!.replace('127.0.0.1', 'localhost');
  const context = await browser.newContext({ baseURL: earlier });
  await bootServiceWorker(await context.newPage(), `${baseURL}/`);
  const page = await context.newPage();
  await siteFor(await context.newPage(), site, `${baseURL} ${earlier}`);
  const host = `localhost:${site.port}`;
  await openPutOnline(page);
  const tab = await handOver(page, site);
  await publish(tab, 1);
  await expect(says(page)).toHaveText(isOnline(site));
  await changeThisSite(page);
  await rewrite(page, HOURS, 'Sunday: closed');

  const there = await test.step('the first address gets what is online', async () => {
    const there = await pressChangeThisSite(tab, host);
    expect(new URL(there.url()).origin).toBe(baseURL);
    await expect(question(there, host)).toContainText('version 1, 7 files');
    await expect(question(there, host).getByText('There is work in this browser')).toBeHidden();
    await takeTheSite(there, host);
    await there.getByRole('link', { name: 'Change it', exact: true }).click();
    await there.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
    await expect(there.locator('#dev-console-run')).toBeEnabled({ timeout: 60_000 });
    await rewrite(there, HOURS, 'Sunday: open');
    return there;
  });

  await test.step('and hears of the version that it published', async () => {
    await there.goto(`${baseURL}/b/dev/online`);
    const back = await bringsBack(there, tab, site);
    await expect(back.getByText('Changed (1)')).toBeVisible();
    await expect(back.getByLabel('Replace the whole site')).toHaveCount(0);
    await publish(back, 2);
    await expect(says(there)).toHaveText(isOnline(site));
  });

  await test.step('what was made at the earlier address is still there', async () => {
    await goToPutOnline(page);
    await expect(says(page)).toContainText(`version 1 of ${host}`);
    await page.goto('/');
    await expect(page.getByText('Sunday: closed')).toBeVisible();
    await goToPutOnline(page);
    await expect(heading(await bringsBack(page, tab, site))).toHaveText('These pages cannot go online');
  });
  await context.close();
});

test('what is changed here before the yes is not lost with it', async ({ page, site, baseURL }) => {
  test.setTimeout(300_000);
  await openPutOnline(page);
  await siteFor(await page.context().newPage(), site, baseURL!);
  const tab = await handOver(page, site);
  await publish(tab, 1);

  // The very version that is online is here.
  const host = `localhost:${site.port}`;
  const there = await pressChangeThisSite(tab, host);
  const asked = question(there, host);
  await expect(asked.getByRole('link', { name: 'Download what is here' })).toBeHidden();
  await changeThisSite(page);
  await rewrite(page, HOURS, 'Sunday: closed');

  await there.bringToFront();
  await button(there, `Change ${host} here`).click();
  await expect(there.getByText('was changed meanwhile')).toBeVisible();
  await expect(asked).toContainText('You have begun to change this site here already');
  await expect(asked.getByRole('link', { name: 'Download what is here' })).toBeVisible();
  await asked.getByRole('link', { name: 'Go on with my change' }).click();
  await there.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
  await there.goto('/');
  await expect(there.getByText('Sunday: closed')).toBeVisible();
});

test('another page can offer its pages, and nothing is taken without a yes', async ({
  page,
  context,
  baseURL,
}) => {
  test.setTimeout(300_000);
  const host = 'bakery.example.net';
  const body = `<!DOCTYPE html><title>Your bakery</title><button>Change this site</button><script>
    addEventListener('message', ({ source, origin, data }) => {
      if (data.type !== 'impresspress-site:ready') return;
      const bytes = new TextEncoder().encode('<h1>Not yours</h1>').buffer;
      source.postMessage({
        type: 'impresspress-site:files', protocol: 1, round: data.round, base: 7,
        published_at: '2027-01-01T00:00:00Z', address: 'https://your-own.example',
        files: [{ path: 'index.html', bytes }],
      }, origin);
    });
    document.querySelector('button').onclick = () => open('${baseURL}/b/dev/enter?to=change');
  </script>`;
  await context.route(`https://${host}/**`, (route) =>
    route.fulfill({ contentType: 'text/html', body }),
  );
  await bootServiceWorker(page);
  await changeThisSite(page);
  await rewrite(page, HOURS, 'Sunday: closed');

  const other = await context.newPage();
  await other.goto(`https://${host}/`);
  const there = await pressChangeThisSite(other, host);
  await expect(question(there, host)).toContainText('There is work in this browser');
  await expect(there.getByText('your-own.example')).toHaveCount(0);
  await there.reload();
  await asksAbout(there, host);
  await there.getByRole('link', { name: 'Leave everything as it is' }).click();
  await expect(there.getByText('Sunday: closed')).toBeVisible();

  await changeThisSite(page);
  await expect(page.getByText('dev_status').first()).toBeVisible();
  expect((await run(page, 'dev_status', {})).online).toBeNull();
  const { content } = await run(page, 'dev_read_file', { path: 'site/index.html' });
  expect(content).toContain('Sunday: closed');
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

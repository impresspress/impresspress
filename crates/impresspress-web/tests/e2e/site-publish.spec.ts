import type { Page } from '@playwright/test';
import type { HandedOver } from './fixtures/hand-over';
import type { LiveSite } from './fixtures/live-site';
import {
  button,
  expect,
  heading,
  isFitForAPhone,
  openSandbox,
  publish,
  putOnline,
  send,
  signIn,
  siteFor,
  status,
  testWithSandbox as test,
} from './fixtures/owner-page';

/**
 * New pages for a site: a sandbox's tab hands them to `/b/site`, whose owner
 * sees what they change, publishes and undoes (`playwright.site.config.ts`).
 */

const WAITING = 'Waiting for the pages from the tab where you built your site.';
const pagesOf = (text: string): HandedOver[] => [
  { path: 'index.html', text: `<!doctype html><title>${text}</title><h1>${text}</h1>` },
  { path: 'style.css', text: 'h1 { color: teal }' },
];

const heard = (page: Page) => page.evaluate(() => window.sandbox.heard);

/** What a visitor reads on the start page. */
async function online(tab: Page, site: LiveSite) {
  const answer = await tab.request.get(`${site.address}/`);
  return /<h1>(.*)<\/h1>/.exec(await answer.text())?.[1];
}

test('pages from the sandbox are published, changed and brought back', async ({
  page,
  site,
  sandbox,
}) => {
  const { key } = await siteFor(page, site, sandbox, {
    IMPRESSPRESS__SITE__MAX_SITE_MB: '20',
    IMPRESSPRESS__SITE__MAX_FILE_KB: '4096',
  });
  await button(page, 'Sign out').click();
  await expect(heading(page)).toHaveText('Open your site');

  // 11 MB, which wait in the tab until its owner has signed in.
  const large = [1, 2, 3, 4].map((n) => ({ path: `${n}.pdf`, size: 2_750_000 + n }));
  await openSandbox(page, site, sandbox, null, [...pagesOf('First'), ...large]);
  const tab = await putOnline(page);
  const asked: string[] = [];
  tab.on('request', (request) => asked.push(request.url()));
  await expect(status(tab).last()).toContainText(`New pages from ${sandbox} are here.`);
  await isFitForAPhone(tab);
  expect(asked.filter((url) => url.includes('/api/') && !url.endsWith('/state'))).toEqual([]);
  expect((await heard(page))[0]).toEqual({ type: 'impresspress-site:received', protocol: 1 });

  await signIn(tab, key);
  await expect(heading(tab)).toHaveText('New pages for your site');
  await expect(tab.getByText('New (6)')).toBeVisible();
  await expect(tab.getByRole('checkbox')).toHaveCount(0);
  await isFitForAPhone(tab);
  await publish(tab, 1);
  await isFitForAPhone(tab);
  expect(await online(tab, site)).toBe('First');
  expect((await heard(page)).at(-1)).toEqual({
    type: 'impresspress-site:published',
    protocol: 1,
    round: expect.any(Number),
    version: 1,
    published_at: expect.stringMatching(/^\d{4}-\d\d-\d\dT/),
  });
  await expect(button(tab, 'Undo')).toHaveCount(0);

  // A change, in the same tab, while the owner reads the messages.
  await button(tab, 'Read your messages').click();
  await expect(heading(tab)).toHaveText('Your messages');
  await send(page, 1, [...pagesOf('Second'), { path: 'new.html', text: 'new' }]);
  await expect(status(tab).first()).toContainText(`New pages from ${sandbox} are here.`);
  await isFitForAPhone(tab);
  await button(tab, 'Back to your site').click();
  await expect(tab.getByText('Changed (1)')).toBeVisible();
  await expect(tab.getByText('New (1)')).toBeVisible();
  await expect(tab.getByText('Removed (4)')).toBeVisible();
  await expect(tab.getByRole('listitem').filter({ hasText: '4.pdf' })).toBeVisible();
  await isFitForAPhone(tab);
  await publish(tab, 2);
  expect(await online(tab, site)).toBe('Second');
  await expect(button(tab, 'Undo')).toBeVisible();
  await isFitForAPhone(tab);

  // And back. The question comes first.
  await button(tab, 'Undo').click();
  await expect(tab.getByText(/^Put version 1 of .* back online\?$/)).toBeVisible();
  await expect(tab.getByText('an undo cannot be undone')).toBeVisible();
  await isFitForAPhone(tab);
  await button(tab, 'Keep what is online').click();
  expect(await online(tab, site)).toBe('Second');
  await button(tab, 'Undo').click();
  await button(tab, 'Put it back online').click();
  await expect(status(tab)).toHaveText(/^Version 1 of .* is back online\.$/);
  expect(await online(tab, site)).toBe('First');
  await expect(button(tab, 'Undo')).toHaveCount(0);
});

test('pages that somebody was faster than are not published', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  const tab = await putOnline(page);
  await publish(tab, 1);
  await send(page, 1, pagesOf('Mine'));
  await expect(heading(tab)).toHaveText('New pages for your site');

  // Another window publishes meanwhile, without a starting version.
  const other = await page.context().newPage();
  await openSandbox(other, site, sandbox, null, pagesOf('Theirs'));
  const theirs = await putOnline(other);
  await expect(button(theirs, 'Publish')).toBeDisabled();
  await expect(theirs.getByText('Publishing replaces the whole site.')).toBeVisible();
  await isFitForAPhone(theirs);
  await theirs.getByLabel('Replace the whole site').check();
  await publish(theirs, 2);

  await button(tab, 'Publish').click();
  await expect(heading(tab)).toHaveText('These pages cannot go online');
  await expect(
    tab.getByText(/^Version 2 has been online since .* Publishing them now would undo it\.$/),
  ).toBeVisible();
  await expect(button(tab, 'Publish')).toHaveCount(0);
  await expect(button(tab, 'Change this site')).toBeVisible();
  await isFitForAPhone(tab);
  expect(await online(tab, site)).toBe('Theirs');
  await button(tab, 'Go to my site').click();
  await expect(heading(tab)).toHaveText('Your site');

  // What is online already is not published once more.
  await send(page, 1, pagesOf('Theirs'));
  await expect(status(tab)).toHaveText('Nothing changed: these pages are already online.');
  expect((await heard(page)).at(-1)?.version).toBe(2);
});

/** What the tab `opened` gets when it asks the one that opened it for pages in `round`. */
const asks = (opened: Page, round: number) =>
  opened.evaluate(async (round) => {
    const got: { base: number; round: number; files: [string, string][] }[] = [];
    const listen = ({ data }: MessageEvent) => {
      if (data.type !== 'impresspress-site:files') return;
      const files = data.files.map((it: { path: string; bytes: ArrayBuffer }) => [
        it.path,
        new TextDecoder().decode(it.bytes),
      ]);
      got.push({ base: data.base, round: data.round, files });
    };
    window.addEventListener('message', listen);
    // Twice, as a tab finds it that slept.
    for (let n = 0; n < 2; n += 1) {
      window.opener.postMessage({ type: 'impresspress-site:ready', protocol: 1, round }, '*');
    }
    await new Promise((done) => setTimeout(done, 2000));
    window.removeEventListener('message', listen);
    return got;
  }, round);

test('what is online goes to the workspace, and nothing else does', async ({
  page,
  site,
  sandbox,
}) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, [{ path: 'index.html', text: 'First' }]);
  const tab = await putOnline(page);
  await expect(heading(tab)).toHaveText('New pages for your site');
  await publish(tab, 1);
  // These wait for the owner, and are not online.
  await send(page, 1, [{ path: 'index.html', text: 'Waiting' }]);
  await expect(heading(tab)).toHaveText('New pages for your site');

  const owner = await page.context().newPage();
  await owner.goto(`${site.address}/b/site`);
  await expect(button(owner, 'Change this site')).toBeVisible();
  await isFitForAPhone(owner);
  const opens = owner.waitForEvent('popup');
  await button(owner, 'Change this site').click();
  const there = await opens;
  await there.waitForURL(`${sandbox}/b/dev/enter?to=change`);
  const live = { base: 1, files: [['index.html', 'First']] };
  expect(await asks(there, 7)).toEqual([{ ...live, round: 7 }]);
  // The first tab of the workspace is loaded again, and asks anew.
  await there.reload();
  expect(await asks(there, 7)).toEqual([]);
  expect(await asks(there, 8)).toEqual([{ ...live, round: 8 }]);

  // Another page in that tab gets nothing.
  await there.context().route('https://other.example/', (route) =>
    route.fulfill({ contentType: 'text/html', body: 'Another page' }),
  );
  // By a link: a browser that is told an address leaves the opener behind.
  await there.evaluate(() => window.location.assign('https://other.example/'));
  await expect(there.getByText('Another page')).toBeVisible();
  expect(await asks(there, 9)).toEqual([]);
});

test('a tab that is loaded again gets the pages again', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  const tab = await putOnline(page);
  await expect(heading(tab)).toHaveText('New pages for your site');
  await tab.reload();
  await expect(heading(tab)).toHaveText('New pages for your site');

  await page.close();
  await tab.reload();
  await expect(heading(tab)).toHaveText('Your site');
  await expect(tab.getByText('Nothing is online yet.')).toBeVisible();
  await expect(status(tab).last()).toContainText(
    'The tab where you built your site did not answer.',
  );
  await expect(status(tab).last()).toContainText('open it again and start from there');
  await isFitForAPhone(tab);
});

test('a sandbox that is not on the list hands nothing over', async ({ page, site, sandbox }) => {
  await siteFor(page, site, 'http://localhost:1');
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  await page.context().clock.install();
  const tab = await putOnline(page);
  await expect(status(tab).last()).toHaveText(WAITING);
  await isFitForAPhone(tab);
  // It does not wait to be asked, either.
  await page.evaluate(() => window.sandbox.send());
  await tab.clock.runFor(61_000);
  await expect(status(tab).last()).toContainText(
    'The tab where you built your site did not answer.',
  );
  await expect(heading(tab)).toHaveText('Your site');
  expect(await heard(page)).toEqual([]);

  // Somebody who comes back from the sandbox's tab is waited for again.
  await tab.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(status(tab).last()).toHaveText(WAITING);
});

test('a connection that breaks costs no page', async ({ page, site, sandbox }) => {
  const { key } = await siteFor(page, site, sandbox);
  const files = Array.from({ length: 12 }, (_, n) => ({ path: `${n}.html`, text: `page ${n}` }));
  await openSandbox(page, site, sandbox, null, [...pagesOf('First'), ...files]);
  const tab = await putOnline(page);
  await expect(heading(tab)).toHaveText('New pages for your site');
  await expect(tab.getByText('New (14)')).toBeVisible();

  // Five files arrive, and then nothing does.
  const upload = '**/b/site/api/files/*';
  let arrived = 0;
  await tab.route(upload, (route) => ((arrived += 1) > 5 ? route.abort() : route.continue()));
  await button(tab, 'Publish').click();
  await expect(status(tab)).toContainText('it goes on with the files that are missing');
  await isFitForAPhone(tab);
  await tab.unroute(upload);

  // It goes on where it stopped, and says how far it is.
  let go = () => {};
  const held = new Promise<void>((resolve) => (go = resolve));
  await tab.route(upload, async (route) => {
    await held;
    await route.continue();
  });
  await button(tab, 'Publish').click();
  await expect(status(tab)).toHaveText('Sending the new pages: 0 of 9 files.');
  await expect(button(tab, 'Do not publish them')).toBeDisabled();
  await isFitForAPhone(tab);

  // The session ends before the last step.
  const versions = '**/b/site/api/versions';
  await tab.route(versions, async (route) => {
    await tab.context().clearCookies();
    await route.fulfill({ status: 401, json: { error: 'signed_out' } });
  });
  go();
  await expect(heading(tab)).toHaveText('Open your site');
  await expect(status(tab).first()).toHaveText(
    'You were signed out. Open your site again with your key.',
  );
  await isFitForAPhone(tab);
  await tab.unroute(versions);
  await signIn(tab, key);

  // The site publishes, and its answer does not arrive.
  await expect(heading(tab)).toHaveText('New pages for your site');
  await tab.route(versions, async (route) => {
    await route.fetch();
    await route.abort();
  });
  await button(tab, 'Publish').click();
  await expect(status(tab)).toContainText('may already be online');
  await isFitForAPhone(tab);
  await tab.unroute(versions);
  await publish(tab, 1);
  expect(await online(tab, site)).toBe('First');
});

test('undo brings back what its owner said yes to', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  const tab = await putOnline(page);
  await publish(tab, 1);
  for (const [base, text] of [
    [1, 'Second'],
    [2, 'Third'],
    [3, 'Fourth'],
  ] as const) {
    await send(page, base, pagesOf(text));
    await publish(tab, base + 1);
  }

  // Its answer does not arrive.
  await button(tab, 'Undo').click();
  const undo = '**/b/site/api/undo';
  await tab.route(undo, async (route) => {
    await route.fetch();
    await route.abort();
  });
  await button(tab, 'Put it back online').click();
  await expect(status(tab)).toContainText('may already be back online');
  await isFitForAPhone(tab);
  await tab.unroute(undo);
  await button(tab, 'Put it back online').click();
  await expect(status(tab)).toHaveText(/^Version 3 of .* is back online\.$/);
  expect(await online(tab, site)).toBe('Third');

  // The version before is damaged, which nobody knew.
  await button(tab, 'Undo').click();
  await expect(tab.getByText(/^Put version 2 of/)).toBeVisible();
  site.damage(pagesOf('Second')[0].text ?? '');
  await button(tab, 'Put it back online').click();
  await expect(tab.getByText(/^Put version 1 of/)).toBeVisible();
  await expect(status(tab)).toHaveText(/^Version 2 of .* is damaged and cannot come back/);
  await isFitForAPhone(tab);
  expect(await online(tab, site)).toBe('Third');
  await button(tab, 'Put it back online').click();
  await expect(status(tab)).toHaveText(/^Version 1 of .* is back online\.$/);
  expect(await online(tab, site)).toBe('First');
});

test('what goes online is what was looked at, and more can follow', async ({
  page,
  site,
  sandbox,
}) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  const tab = await putOnline(page);
  await expect(heading(tab)).toHaveText('New pages for your site');
  const received = (await heard(page)).filter((it) => it.type.endsWith(':received'));
  expect(received).toHaveLength(1);

  // Newer pages come while the owner reads.
  await send(page, null, pagesOf('Second'));
  await expect(status(tab)).toContainText('Newer pages came');
  await expect(button(tab, 'Publish')).toBeDisabled();
  await isFitForAPhone(tab);
  await button(tab, 'Show the newer pages').click();
  await expect(button(tab, 'Show the newer pages')).toBeHidden();
  await publish(tab, 1);
  expect(await online(tab, site)).toBe('Second');

  // The answer does not arrive, and the sandbox cannot know of version 2.
  await send(page, 1, pagesOf('Third'));
  await expect(heading(tab)).toHaveText('New pages for your site');
  const versions = '**/b/site/api/versions';
  await tab.route(versions, async (route) => {
    await route.fetch();
    await route.abort();
  });
  await button(tab, 'Publish').click();
  await expect(status(tab)).toContainText('may already be online');
  await tab.unroute(versions);
  await send(page, 1, pagesOf('Fourth'));
  await button(tab, 'Show the newer pages').click();
  await expect(status(tab)).toHaveText('Published. This is version 2.');
  await expect(tab.getByRole('checkbox')).toHaveCount(0);
  await publish(tab, 3);
  expect(await online(tab, site)).toBe('Fourth');
  expect((await heard(page)).at(-1)?.version).toBe(3);
});

test('pages that were undone come back corrected', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  const tab = await putOnline(page);
  await publish(tab, 1);
  for (const [base, text] of [
    [1, 'Second'],
    [2, 'Third'],
  ] as const) {
    await send(page, base, pagesOf(text));
    await publish(tab, base + 1);
  }

  // Two steps back, which are not told to the sandbox.
  for (const back of [2, 1]) {
    await button(tab, 'Undo').click();
    await button(tab, 'Put it back online').click();
    await expect(status(tab)).toHaveText(new RegExp(`^Version ${back} of .* is back online`));
  }
  const versions = (await heard(page)).flatMap((it) => it.version ?? []);
  expect(versions).toEqual([1, 2, 3]);
  await send(page, 3, pagesOf('Corrected'));
  await expect(
    tab.getByText(/^Something was undone on .*, after these pages were started\./),
  ).toBeVisible();
  await expect(button(tab, 'Publish')).toBeDisabled();
  await isFitForAPhone(tab);
  await tab.getByLabel('Replace the whole site').check();
  await publish(tab, 6);
  expect(await online(tab, site)).toBe('Corrected');
});

test('a site that hangs is said to, and the way out is safe', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  await page.context().clock.install();
  const tab = await putOnline(page);
  await expect(heading(tab)).toHaveText('New pages for your site');
  const versions = '**/b/site/api/versions';
  await tab.route(versions, async (route) => {
    if (route.request().method() === 'GET') return route.continue();
    await route.fetch();
  });
  await button(tab, 'Publish').click();
  await expect(status(tab)).toHaveText('Publishing…');
  await tab.clock.runFor(31_000);
  await expect(status(tab)).toContainText('This takes unusually long.');
  await isFitForAPhone(tab);
  await tab.reload();
  await expect(status(tab)).toHaveText('Nothing changed: these pages are already online.');
  expect(await online(tab, site)).toBe('First');
});

test('pages that break a rule are not sent, and the page says which', async ({
  page,
  site,
  sandbox,
}) => {
  await siteFor(page, site, sandbox);
  const files = [...pagesOf('First'), { path: 'game.js', text: 'play()' }];
  await openSandbox(page, site, sandbox, null, files);
  const tab = await putOnline(page);
  await expect(heading(tab)).toHaveText('These pages cannot go online');
  await expect(tab.getByRole('listitem')).toContainText('game.js');
  await expect(button(tab, 'Publish')).toHaveCount(0);
  await isFitForAPhone(tab);

  // Many of them are closed, and the way on stays in sight.
  const many = Array.from({ length: 98 }, (_, n) => ({ path: `${n}.js`, text: 'play()' }));
  await send(page, null, [...pagesOf('First'), ...many]);
  await expect(tab.getByText('What to put right (98)')).toBeVisible();
  await expect(tab.getByText('97.js')).toBeHidden();
  await expect(button(tab, 'Go to my site')).toBeInViewport();
  await isFitForAPhone(tab);
  await tab.getByText('What to put right (98)').click();
  await expect(tab.getByText('97.js')).toBeVisible();
});

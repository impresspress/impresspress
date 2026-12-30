import { expect, type Page } from '@playwright/test';
import { handOverServer, type HandedOver } from './fixtures/hand-over';
import type { LiveSite } from './fixtures/live-site';
import {
  button,
  heading,
  isFitForAPhone,
  makeKey,
  signIn,
  test as withSite,
} from './fixtures/site-page';

/**
 * New pages for a site: a sandbox's tab hands them to `/b/site`, whose owner
 * sees what they change, publishes and undoes (`playwright.site.config.ts`).
 */

const test = withSite.extend<{ sandbox: string }>({
  sandbox: async ({}, use) => {
    const server = await handOverServer();
    await use(server.address);
    await server.close();
  },
});

type Heard = { type: string; protocol: number; version?: number };
type Sandbox = {
  heard: Heard[];
  hold(base: number | null, files: HandedOver[]): void;
  send(): void;
};
declare global {
  interface Window {
    sandbox: Sandbox;
  }
}

const status = (page: Page) => page.getByRole('status');
const pagesOf = (text: string): HandedOver[] => [
  { path: 'index.html', text: `<!doctype html><title>${text}</title><h1>${text}</h1>` },
  { path: 'style.css', text: 'h1 { color: teal }' },
];

/** Start a site that takes pages from `sandbox`, and make its key. */
function siteFor(page: Page, site: LiveSite, sandbox: string, more: Record<string, string> = {}) {
  return makeKey(page, site, { IMPRESSPRESS__SITE__SANDBOX_ADDRESSES: sandbox, ...more });
}

/** Make this tab the sandbox, with `files` made from the version `base`. */
async function openSandbox(
  page: Page,
  site: LiveSite,
  sandbox: string,
  base: number | null,
  files: HandedOver[],
) {
  await page.goto(`${sandbox}/?site=${encodeURIComponent(`${site.address}/b/site`)}`);
  await page.evaluate(([base, files]) => window.sandbox.hold(base, files), [base, files] as const);
}

/** Press the sandbox's button, which opens the site in a tab. */
async function putOnline(page: Page) {
  const tab = page.waitForEvent('popup');
  await button(page, 'Put it online').click();
  return tab;
}

/** Hand over other files to the tab that is open. */
async function send(sandbox: Page, base: number | null, files: HandedOver[]) {
  await sandbox.evaluate(
    ([base, files]) => {
      window.sandbox.hold(base, files);
      window.sandbox.send();
    },
    [base, files] as const,
  );
}

const heard = (page: Page) => page.evaluate(() => window.sandbox.heard);

async function publish(tab: Page, number: number) {
  await expect(heading(tab)).toHaveText('New pages for your site');
  await button(tab, 'Publish').click();
  await expect(status(tab)).toHaveText(`Published. This is version ${number}.`);
  await expect(heading(tab)).toHaveText('Your site');
}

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
    version: 1,
  });
  await expect(button(tab, 'Undo')).toHaveCount(0);

  // A change, in the same tab.
  await send(page, 1, [...pagesOf('Second'), { path: 'new.html', text: 'new' }]);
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
    tab.getByText(/^Somebody published version 2 on .* They were not published/),
  ).toBeVisible();
  await expect(button(tab, 'Publish')).toHaveCount(0);
  await isFitForAPhone(tab);
  expect(await online(tab, site)).toBe('Theirs');
  await button(tab, 'Go to my site').click();
  await expect(heading(tab)).toHaveText('Your site');

  // What is online already is not published once more.
  await send(page, 1, pagesOf('Theirs'));
  await expect(status(tab)).toHaveText('Nothing changed: these pages are already online.');
  expect((await heard(page)).at(-1)?.version).toBe(2);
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
  await expect(status(tab).last()).toContainText('The sandbox did not answer.');
  await expect(status(tab).last()).toContainText('open the sandbox again');
  await isFitForAPhone(tab);
});

test('a sandbox that is not on the list hands nothing over', async ({ page, site, sandbox }) => {
  await siteFor(page, site, 'http://localhost:1');
  await openSandbox(page, site, sandbox, null, pagesOf('First'));
  await page.context().clock.install();
  const tab = await putOnline(page);
  await expect(status(tab).last()).toHaveText('Waiting for the pages from the sandbox.');
  await isFitForAPhone(tab);
  // It does not wait to be asked, either.
  await page.evaluate(() => window.sandbox.send());
  await tab.clock.runFor(61_000);
  await expect(status(tab).last()).toContainText('The sandbox did not answer.');
  await expect(heading(tab)).toHaveText('Your site');
  expect(await heard(page)).toEqual([]);

  // Somebody who comes back from the sandbox's tab is waited for again.
  await tab.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(status(tab).last()).toHaveText('Waiting for the pages from the sandbox.');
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
  await expect(status(tab).first()).toHaveText('You were signed out in the meantime.');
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
});

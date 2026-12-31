import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Page, TestInfo } from '@playwright/test';
import { pack } from '../../../impresspress-core/src/ui/assets/test/pack.mjs';
import { LiveSite } from './fixtures/live-site';
import {
  button,
  expect,
  heading,
  isFitForAPhone,
  makeKey,
  publish,
  status,
  test as base,
} from './fixtures/owner-page';

/**
 * A site that its owner takes along: downloaded at one address and opened at
 * another, with its messages (`playwright.site.config.ts`).
 */

const EXAMPLES = new URL('../../../../examples/pages-sandbox/', import.meta.url);
const BAKERY = fileURLToPath(new URL('seeds/bakery/site', EXAMPLES));
const SANDBOX_READ_ME = fileURLToPath(
  new URL('../../../impresspress-core/src/blocks/dev/templates/pages-readme.txt', import.meta.url),
);

const PICTURE = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==',
  'base64',
);

type Entry = { name: string; content?: string | Buffer };

/** A second site, and a folder for zips. */
const test = base.extend<{ other: LiveSite; folder: string }>({
  other: async ({}, use) => {
    const site = new LiveSite();
    await use(site);
    await site.remove();
  },
  folder: async ({}, use) => {
    const folder = mkdtempSync(join(tmpdir(), 'site-move-'));
    await use(folder);
    rmSync(folder, { recursive: true, force: true });
  },
});

/** Where `SITE_SHOTS` says, a picture of the page, and a dark one. */
async function shoot(page: Page, testInfo: TestInfo, name: string) {
  const folder = process.env.SITE_SHOTS;
  if (!folder) return;
  await page.evaluate(() => window.scrollTo(0, 0));
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme });
    const path = join(folder, `${name}-${testInfo.project.name}-${colorScheme}.png`);
    await page.screenshot({ path, fullPage: true });
  }
  await page.emulateMedia({ colorScheme: null });
}

function filesIn(folder: string): Entry[] {
  return readdirSync(folder, { recursive: true, encoding: 'utf8' })
    .map((name) => ({ name, file: join(folder, name) }))
    .filter(({ file }) => statSync(file).isFile())
    .map(({ name, file }) => ({ name, content: readFileSync(file) }));
}

function zipIn(folder: string, name: string, entries: Entry[]) {
  const path = join(folder, name);
  writeFileSync(path, pack(entries.map((it) => ({ ...it, isDeflated: true }))));
  return path;
}

/** Choose the zip at `path`, from the page "Your site". */
async function openZip(page: Page, path: string) {
  await button(page, 'Open a zip').click();
  await expect(heading(page)).toHaveText('Open a zip');
  await page.getByLabel('The zip').setInputFiles(path);
}

/** Download the site into `folder`. The page ends at "Your site". */
async function download(page: Page, folder: string, withMessages: boolean) {
  await button(page, 'Download the site').click();
  await expect(heading(page)).toHaveText('Download your site');
  const tick = page.getByLabel('With its messages');
  await expect(tick).not.toBeChecked();
  if (withMessages) await tick.check();
  const saved = page.waitForEvent('download');
  await button(page, 'Download the site').click();
  const zip = await saved;
  await expect(status(page)).toContainText('The zip is ready');
  expect(zip.suggestedFilename()).toMatch(
    withMessages ? /^localhost-[\d-]{10}-with-messages\.zip$/ : /^localhost-[\d-]{10}\.zip$/,
  );
  const path = join(folder, `${Date.now()}-${zip.suggestedFilename()}`);
  await zip.saveAs(path);
  return path;
}

/** Until the page is there: "Your site" has a button "Download the site" too. */
async function back(page: Page) {
  await button(page, 'Back to your site').click();
  await expect(heading(page)).toHaveText('Your site');
}

async function replaceWholeSite(page: Page) {
  await expect(button(page, 'Publish')).toBeDisabled();
  await page.getByLabel('Replace the whole site').check();
}

async function write(page: Page, site: LiveSite, message: string) {
  await page.goto(`${site.address}/contact`);
  await page.getByLabel('Your name').fill('Ada Baker');
  await page.getByLabel('Your e-mail address').fill('ada@example.com');
  await page.getByLabel('Your message').fill(message);
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect(page.getByText('Thank you. Your message was sent.')).toBeVisible();
}

/** The messages of the site that `page` is at, as its owner. */
const messages = (page: Page) =>
  page.evaluate(async () => {
    const { messages } = await (await fetch('/b/site/api/messages')).json();
    return messages.map(({ message, created_at }: Record<string, string>) => [message, created_at]);
  });

/** The files that are online, with their fingerprints. */
const online = (page: Page) =>
  page.evaluate(async () => (await (await fetch('/b/site/api/versions')).json()).live.files);

test('a site moves to another address with its messages, and back', async ({
  page,
  site,
  other,
  folder,
  browser,
}, testInfo) => {
  await makeKey(page, site);
  await expect(button(page, 'Download the site')).toHaveCount(0);

  // What the page where the bakery is built gives for a download, as it is.
  const readMe = { name: 'README.txt', content: readFileSync(SANDBOX_READ_ME) };
  const about = {
    name: 'impresspress-site.json',
    content: JSON.stringify({
      format: 1,
      pages: '',
      readme: true,
      address: null,
      version: null,
      published_at: null,
    }),
  };
  const first = zipIn(folder, 'my-site.zip', [readMe, about, ...filesIn(BAKERY)]);
  await button(page, 'Open a zip').click();
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'zip');
  await back(page);
  await openZip(page, first);
  await expect(page.getByText('Pages from the zip \u2068my-site.zip\u2069')).toBeVisible();
  await expect(page.getByRole('listitem').filter({ hasText: 'index.html' })).toBeVisible();
  for (const ours of ['README.txt', 'impresspress-site.json']) {
    await expect(page.getByRole('listitem').filter({ hasText: ours })).toHaveCount(0);
  }
  await shoot(page, testInfo, 'zip-changes');
  await publish(page, 1);
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'your-site');

  const visitor = await (await browser.newContext()).newPage();
  await write(visitor, site, 'A cake for twelve, please.');
  await write(visitor, site, 'And <b>two</b> loaves.\n\nOn Friday?');
  await visitor.context().close();
  const sent = await messages(page);
  expect(sent).toHaveLength(2);

  await button(page, 'Download the site').click();
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'download');
  await back(page);
  const whole = await download(page, folder, true);
  await expect(page.getByRole('link', { name: 'Save the zip' })).toBeVisible();
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'download-ready');
  const again = page.waitForEvent('download');
  await page.getByRole('link', { name: 'Save the zip' }).click();
  await again;
  await back(page);

  // At the second address. Two sites on one computer share their cookies.
  const there = await (await browser.newContext(testInfo.project.use)).newPage();
  await makeKey(there, other);
  await openZip(there, whole);
  await expect(there.getByText('This zip also holds 2 messages.')).toBeVisible();
  await isFitForAPhone(there);
  await shoot(there, testInfo, 'zip-with-messages');
  await button(there, 'Publish').click();
  await expect(heading(there)).toHaveText('Messages from the zip');
  await expect(status(there)).toHaveText('Published. This is version 1.');
  expect(await messages(there)).toEqual([]);
  await isFitForAPhone(there);
  await shoot(there, testInfo, 'bring');
  await button(there, "Add them to this site's messages").click();
  await expect(status(there)).toHaveText('2 messages came in.');
  await expect(heading(there)).toHaveText('Your site');
  expect(await messages(there)).toEqual(sent);
  expect(await online(there)).toEqual(await online(page));

  // Once more: nothing doubles.
  await openZip(there, whole);
  await expect(status(there)).toHaveText('Nothing changed: these pages are already online.');
  await button(there, "Add them to this site's messages").click();
  await expect(status(there)).toHaveText('0 messages came in. 2 were here already.');
  expect(await messages(there)).toEqual(sent);

  // And back, with a page that changed there.
  const files = filesIn(BAKERY).filter(({ name }) => name !== 'about.html');
  await openZip(there, zipIn(folder, 'changed.zip', files));
  await replaceWholeSite(there);
  await publish(there, 2);
  const changed = await download(there, folder, false);
  await openZip(page, changed);
  await expect(page.getByText('Removed (1)')).toBeVisible();
  await replaceWholeSite(page);
  await publish(page, 2);
  expect(await online(page)).toEqual(await online(there));
  expect(await messages(page)).toEqual(sent);
  await there.context().close();
});

test('a zip of this site starts from its version', async ({ page, site, folder }, testInfo) => {
  await makeKey(page, site);
  await openZip(page, zipIn(folder, 'a.zip', [{ name: 'index.html', content: 'one' }]));
  await publish(page, 1);
  const first = await download(page, folder, false);
  await back(page);

  // It is the start of a change, which replaces nothing unseen.
  const { published_at } = await page.evaluate(
    async () => (await (await fetch('/b/site/api/versions')).json()).live,
  );
  const about = {
    name: 'impresspress-site.json',
    content: JSON.stringify({
      format: 1,
      pages: '',
      readme: true,
      address: site.address,
      version: 1,
      published_at,
    }),
  };
  const change = [{ name: 'index.html', content: 'two' }, about];
  await openZip(page, zipIn(folder, 'b.zip', change));
  await expect(page.getByText('Changed (1)')).toBeVisible();
  await expect(page.getByRole('checkbox')).toHaveCount(0);
  await publish(page, 2);

  // An older one says what it replaces, and "Undo" brings that back.
  await openZip(page, first);
  await expect(
    page.getByText(/^This zip holds version 1 of .* Version 2 of .* is online\./),
  ).toBeVisible();
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'zip-older');
  await replaceWholeSite(page);
  await publish(page, 3);
  const text = () => page.evaluate(async () => (await fetch('/')).text());
  expect(await text()).toBe('one');
  await button(page, 'Undo').click();
  await button(page, 'Put it back online').click();
  await expect(heading(page)).toHaveText('Your site');
  expect(await text()).toBe('two');
});

test('pages without a start page say so', async ({ page, site, folder }, testInfo) => {
  await makeKey(page, site);
  const start = { name: 'my/index.html', content: '<!doctype html><img src="../photo.png">' };
  const photo = { name: 'photo.png', content: PICTURE };
  const said = page.getByText(/^These pages have no start page \(index\.html\)/);
  await openZip(page, zipIn(folder, 'a.zip', [start, photo]));
  await expect(said).toContainText('move everything out of that folder, next to the other files');
  // Whoever goes to the button with the keyboard hears it there.
  await expect(button(page, 'Publish')).toHaveAccessibleDescription(
    /^These pages have no start page .* pack them all again\.$/,
  );
  for (const width of [320, 390]) {
    await page.setViewportSize({ width, height: 664 });
    await isFitForAPhone(page);
    await shoot(page, testInfo, `no-start-page-${width}`);
  }
  await publish(page, 1);
  expect(await page.evaluate(async () => (await fetch('/')).status)).toBe(404);

  // Who does what it says gets a site that shows its picture.
  await openZip(page, zipIn(folder, 'b.zip', [{ ...start, name: 'index.html' }, photo]));
  await expect(button(page, 'Publish')).toBeVisible();
  await expect(said).toBeHidden();
  await expect(button(page, 'Publish')).toHaveAccessibleDescription('');
  await replaceWholeSite(page);
  await publish(page, 2);
  await page.goto(`${site.address}/`);
  await expect(page.locator('img')).toHaveJSProperty('naturalWidth', 1);
});

/** Make the text of the page twice as large, on the smallest screen. */
async function withLargeText(page: Page) {
  await page.setViewportSize({ width: 320, height: 568 });
  await page.addStyleTag({ content: 'html { font-size: 200%; }' });
}

/** Each button and field of the state can be pressed, by hand and with the keyboard. */
async function canAllBePressed(page: Page) {
  const all = page.locator('main :is(button, input, select, summary)').filter({ visible: true });
  const count = await all.count();
  expect(count).toBeGreaterThan(0);
  for (let n = 0; n < count; n += 1) {
    const one = all.nth(n);
    if (await one.isEnabled()) await one.click({ trial: true });
  }
  // Back from the end of the page, where each comes from below the sentence.
  await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  for (let n = count - 1; n >= 0; n -= 1) {
    // Nothing, or what it is that lies over it.
    const over = await all.nth(n).evaluate((it) => {
      // As a browser does it for what the keyboard goes to.
      it.scrollIntoView({ block: 'nearest' });
      const { left, right, top, bottom } = it.getBoundingClientRect();
      const seen = Math.min(bottom, window.innerHeight);
      const there = document.elementFromPoint((left + right) / 2, Math.max(seen - 4, top + 4));
      const isIt = it.contains(there) || there?.contains(it);
      return isIt ? null : `${it.outerHTML} at ${top} to ${bottom}: ${there?.outerHTML}`;
    });
    expect(over).toBeNull();
  }
}

test('a long sentence covers no button, also with large text', async ({
  page,
  site,
  folder,
}, testInfo) => {
  await makeKey(page, site);
  await withLargeText(page);
  // Letters of these reach out of their line.
  const name =
    '\u0646\u0633\u062a\u0639\u0644\u06cc\u0642 \u0e17\u0e35\u0e48\u0e19\u0e35\u0e48 \u0939\u093f\u0928\u094d\u0926\u0940.html';
  const written = [1, 0, 0].map((isAhead, n) => ({
    name: 'Ann',
    email: 'ann@example.test',
    message: `Text ${n}`,
    created_at: new Date(Date.now() + (isAhead ? 1 : -1) * 48 * 60 * 60 * 1000).toISOString(),
  }));
  await openZip(
    page,
    zipIn(folder, 'a.zip', [
      { name: 'site/index.html', content: 'one' },
      { name: `site/${name}`, content: 'two' },
      { name: 'messages.json', content: JSON.stringify({ messages: written }) },
      {
        name: 'impresspress-site.json',
        content: JSON.stringify({ format: 1, pages: 'site/', readme: true }),
      },
    ]),
  );

  const files = '**/b/site/api/files/*';
  // The site takes the first file, and not the one with these letters.
  let sent = 0;
  await page.route(files, (route) => {
    sent += 1;
    if (sent === 1) return route.continue();
    return route.fulfill({ status: 413, json: { error: 'too_large' } });
  });
  await button(page, 'Publish').click();
  await expect(status(page)).toContainText(name);
  await expect(status(page)).toContainText('is larger than your site takes.');
  // It comes to rest: nothing moves in half a second.
  const moves = await status(page).evaluate(async (it) => {
    const place = () => {
      const { top, height, width } = it.getBoundingClientRect();
      return [top, height, width, it.clientWidth, it.scrollTop].join();
    };
    const seen = new Set();
    const end = performance.now() + 500;
    while (performance.now() < end) {
      await new Promise(requestAnimationFrame);
      seen.add(place());
    }
    return seen.size;
  });
  expect(moves).toBe(1);
  await canAllBePressed(page);
  await shoot(page, testInfo, 'large-text-changes');
  await page.unroute(files);
  await button(page, 'Publish').click();

  await expect(heading(page)).toHaveText('Messages from the zip');
  await button(page, "Add them to this site's messages").click();
  await expect(status(page)).toContainText('dated later than now');
  await canAllBePressed(page);
  // All of the sentence can be read, with the keyboard too.
  await status(page).focus();
  await page.keyboard.press('End');
  await expect
    .poll(() => status(page).evaluate((it) => it.scrollTop + it.clientHeight + 2 > it.scrollHeight))
    .toBe(true);
  await shoot(page, testInfo, 'large-text-bring');
  await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  if (process.env.SITE_SHOTS) {
    const path = join(process.env.SITE_SHOTS, `large-text-end-${testInfo.project.name}.png`);
    await page.screenshot({ path });
  }
  await button(page, 'Leave them out').click();
  await expect(heading(page)).toHaveText('Your site');
});

test('links to a file with an accent work, whichever way they are written', async ({
  page,
  site,
  folder,
}) => {
  await makeKey(page, site);
  // A Mac stores the accent as a letter of its own, also in what it writes.
  const names = ['caf\u00e9', 'cafe\u0301'];
  const links = names.map((it) => `<a href="${it}.html">${it}</a><img src="${it}.png" />`);
  await openZip(
    page,
    zipIn(folder, 'mac.zip', [
      {
        name: 'site/index.html',
        content: `<!doctype html><meta charset="utf-8">${links}`,
      },
      { name: 'site/cafe\u0301.html', content: '<h1>Coffee</h1>' },
      { name: 'site/cafe\u0301.png', content: PICTURE },
      { name: '__MACOSX/site/._index.html', content: 'x' },
    ]),
  );
  await expect(page.getByText('New (3)')).toBeVisible();
  const shown = page.frameLocator('iframe').locator('img');
  await expect(shown).toHaveCount(2);
  for (const n of [0, 1]) await expect(shown.nth(n)).toHaveAttribute('src', /^data:image\/png/);
  await publish(page, 1);

  const visitor = await page.context().newPage();
  for (const n of [0, 1]) {
    await visitor.goto(`${site.address}/`);
    const widths = await visitor
      .locator('img')
      .evaluateAll((all) => all.map((it) => (it as HTMLImageElement).naturalWidth));
    expect(widths).toEqual([1, 1]);
    await visitor.getByRole('link').nth(n).click();
    await expect(visitor.getByRole('heading')).toHaveText('Coffee');
  }
});

test('a zip that is not for a site says so', async ({ page, site, folder }, testInfo) => {
  await makeKey(page, site);
  const asked: string[] = [];
  page.on('request', (request) => asked.push(request.method()));
  const markup = '<img src=x onerror="document.title=1">';
  for (const [name, entries, says] of [
    ['none', null, 'This is not a zip file that can be opened here.'],
    ['empty', [], 'There are no files of a site in this zip.'],
    ['out', [{ name: '../a.html' }], 'has a name that cannot be used.'],
    ['large', [{ name: `${markup}.png`, content: Buffer.alloc(600_000) }], markup],
  ] as [string, Entry[] | null, string][]) {
    const path = join(folder, `${name}.zip`);
    if (entries) zipIn(folder, `${name}.zip`, entries);
    else writeFileSync(path, 'no zip at all');
    await openZip(page, path);
    await expect(status(page).last()).toContainText(says);
    await expect(page.getByLabel('The zip')).toBeEnabled();
    await isFitForAPhone(page);
    if (name === 'large') await shoot(page, testInfo, 'zip-refused');
    await back(page);
  }
  expect(asked.filter((method) => method !== 'GET')).toEqual([]);

  // What the site itself does not take is said by the site.
  const wrong = [
    { name: 'app.js' },
    { name: 'A.html' },
    { name: 'a.html' },
    { name: `${markup}.html` },
  ];
  await openZip(page, zipIn(folder, 'wrong.zip', wrong));
  await expect(heading(page)).toHaveText('These pages cannot go online');
  await expect(page.getByRole('listitem')).toHaveCount(3);
  await expect(page.getByText('A.html and a.html differ only in capital letters')).toBeVisible();
  await expect(page.locator('main img')).toHaveCount(0);
  await expect(page.getByText('pack them into a zip again, and open that.')).toBeVisible();
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'zip-cannot');
});

test('messages that stop half-way go on, and those that cannot come in are named', async ({
  page,
  site,
  folder,
}, testInfo) => {
  await makeKey(page, site);
  const day = 24 * 60 * 60 * 1000;
  const written = Array.from({ length: 250 }, (_, n) => ({
    name: `Visitor ${n}`,
    email: n === 7 ? 'nobody' : 'ann@example.test',
    message: `Text ${n}`,
    created_at: new Date(Date.now() + (n === 0 ? 2 * day : -n * 60_000)).toISOString(),
  }));
  const about = {
    format: 1,
    pages: 'site/',
    readme: true,
    address: null,
    version: 1,
  };
  await openZip(
    page,
    zipIn(folder, 'old.zip', [
      { name: 'site/index.html', content: 'one' },
      { name: 'messages.json', content: JSON.stringify({ messages: written }) },
      { name: 'impresspress-site.json', content: JSON.stringify(about) },
    ]),
  );
  await button(page, 'Publish').click();
  await expect(heading(page)).toHaveText('Messages from the zip');

  let taken = 0;
  const api = '**/b/site/api/messages';
  await page.route(api, async (route) => {
    const answer = await route.fetch();
    taken += answer.status() === 200 ? 1 : 0;
    // The second hundred comes in, and nobody hears it.
    if (taken === 2) return route.abort();
    return route.fulfill({ response: answer });
  });
  const add = button(page, "Add them to this site's messages");
  await add.click();
  await expect(status(page)).toHaveText(
    /^98 messages came in\. 151 are left\. 1 was left out, .* The site did not answer\. .* press the button again/,
  );
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'bring-stopped');
  await page.unroute(api);
  await add.click();
  await expect(status(page)).toContainText(
    '148 messages came in. 100 were here already. 1 is left. 1 was left out,',
  );
  await expect(status(page)).toContainText('dated later than now');
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'bring-ahead');
  await button(page, 'Leave them out').click();
  await expect(heading(page)).toHaveText('Your site');
  await button(page, 'Read your messages').click();
  await expect(page.getByText('248 messages, the newest first.')).toBeVisible();
});

test('somebody who was signed out gets no zip', async ({ page, site, folder }) => {
  await makeKey(page, site);
  await openZip(page, zipIn(folder, 'a.zip', [{ name: 'index.html', content: 'one' }]));
  await publish(page, 1);
  await button(page, 'Download the site').click();
  await page.context().clearCookies();
  await button(page, 'Download the site').click();
  await expect(heading(page)).toHaveText('Open your site');
  await expect(status(page).first()).toContainText('You were signed out.');
});

test('a browser that cannot unpack a zip says so before', async ({ page, site }, testInfo) => {
  await page.addInitScript(() => Reflect.deleteProperty(window, 'DecompressionStream'));
  await makeKey(page, site);
  await button(page, 'Open a zip').click();
  await expect(status(page).last()).toContainText('This browser is too old to open a zip.');
  await expect(page.getByLabel('The zip')).toHaveCount(0);
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'zip-too-old');
});

test('a file that cannot be read is named in the place of a zip', async ({
  page,
  site,
  folder,
}, testInfo) => {
  await makeKey(page, site);
  await openZip(page, zipIn(folder, 'a.zip', [{ name: 'index.html', content: 'one' }]));
  await publish(page, 1);
  site.damage('one');
  await button(page, 'Download the site').click();
  await button(page, 'Download the site').click();
  await expect(status(page)).toContainText('There is no zip, because \u2068index.html\u2069');
  await expect(page.getByRole('link', { name: 'Save the zip' })).toHaveCount(0);
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'download-damaged');
});

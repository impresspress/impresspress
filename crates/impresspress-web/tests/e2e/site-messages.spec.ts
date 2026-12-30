import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Locator, Page, TestInfo } from '@playwright/test';
import { button, expect, heading, isFitForAPhone, makeKey, test } from './fixtures/owner-page';

/**
 * The messages of the contact form on the page of a site's owner
 * (`playwright.site.config.ts`).
 */

const BAKERY = fileURLToPath(
  new URL('../../../../examples/pages-sandbox/seeds/bakery/site', import.meta.url),
);

type Message = {
  name: string;
  email: string;
  message: string;
  created_at: string;
};

/** Where `SITE_SHOTS` says, a picture of the page as it is on this device. */
async function shoot(page: Page, testInfo: TestInfo, name: string) {
  const folder = process.env.SITE_SHOTS;
  if (!folder) return;
  await page.evaluate(() => window.scrollTo(0, 0));
  await page.screenshot({
    path: join(folder, `${name}-${testInfo.project.name}.png`),
    fullPage: true,
  });
}

/** Publish the pages of the example bakery, with the session of `page`. */
async function publishBakery(page: Page) {
  const files = readdirSync(BAKERY, { recursive: true, encoding: 'utf8' })
    .map((name) => join(BAKERY, name))
    .filter((file) => statSync(file).isFile())
    .map((file) => ({
      path: relative(BAKERY, file),
      bytes: readFileSync(file).toString('base64'),
    }));
  const status = await page.evaluate(async (files) => {
    const api = '/b/site/api';
    const list = [];
    for (const { path, bytes } of files) {
      const body = Uint8Array.from(atob(bytes), (it) => it.charCodeAt(0));
      const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', body));
      const sha256 = Array.from(digest, (it) => it.toString(16).padStart(2, '0')).join('');
      await fetch(`${api}/files/${sha256}`, { method: 'PUT', body });
      list.push({ path, sha256, size: body.length });
    }
    const answer = await fetch(`${api}/versions`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ base: 0, files: list }),
    });
    return answer.status;
  }, files);
  expect(status).toBe(201);
}

/** Take `messages` in, with the session of `page`. */
async function takeIn(page: Page, messages: Message[]) {
  const answer = await page.evaluate(async (messages) => {
    const answer = await fetch('/b/site/api/messages', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ messages }),
    });
    return answer.json();
  }, messages);
  expect(answer).toEqual({ stored: messages.length, known: 0 });
}

const messages = (count: number, more: Partial<Message> = {}): Message[] =>
  Array.from({ length: count }, (_, n) => ({
    name: `Visitor ${count - n}`,
    email: 'ann@example.test',
    message: `Text ${count - n}`,
    created_at: new Date(Date.UTC(2026, 4, 1, 12) - n * 60_000).toISOString(),
    ...more,
  }));

const LONG = /This message is long/;

const items = (page: Page) => page.getByRole('listitem');
const open = async (page: Page) => {
  await button(page, 'Read your messages').click();
  await expect(heading(page)).toHaveText('Your messages');
};

test('a message from the contact page is read with the key', async ({
  page,
  site,
  browser,
}, testInfo) => {
  await makeKey(page, site);
  await shoot(page, testInfo, 'site');
  await isFitForAPhone(page);
  await open(page);
  await expect(page.getByText('No messages yet.')).toBeVisible();
  await expect(items(page)).toHaveCount(0);
  await expect(button(page, 'Show older messages')).toHaveCount(0);
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'empty');

  await publishBakery(page);
  const visitor = await (await browser.newContext()).newPage();
  await visitor.goto(`${site.address}/contact`);
  await visitor.getByLabel('Your name').fill('Ada Baker');
  await visitor.getByLabel('Your e-mail address').fill('ada@example.com');
  await visitor.getByLabel('Your message').fill('A cake for twelve, please.\n\nOn Friday?');
  await visitor.getByRole('button', { name: 'Send message' }).click();
  await expect(visitor.getByText('Thank you. Your message was sent.')).toBeVisible();
  // The visitor is told nothing of what others wrote.
  const asked = await visitor.request.get(`${site.address}/b/site/api/messages`);
  expect([asked.status(), await asked.json()]).toEqual([401, { error: 'signed_out' }]);
  await visitor.context().close();

  await button(page, 'Look for new messages').click();
  await expect(page.getByText('1 message.')).toBeVisible();
  await expect(items(page).getByRole('heading', { name: 'Ada Baker' })).toBeVisible();
  const text = items(page).locator('.wrote');
  expect(await text.innerText()).toBe('A cake for twelve, please.\n\nOn Friday?');
  await expect(page.getByRole('link', { name: 'ada@example.com' })).toHaveAttribute(
    'href',
    `mailto:ada@example.com?subject=Your%20message%20to%20localhost%3A${site.port}`,
  );
  await expect(items(page).locator('time')).toContainText(String(new Date().getFullYear()));
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'one');
  await button(page, 'Back to your site').click();
  await expect(heading(page)).toHaveText('Your site');
});

/** Whether the text of `item` leaves what is above it as it is. */
async function isDrawnInItsBox(page: Page, item: Locator) {
  const text = item.locator('.wrote');
  await text.scrollIntoViewIfNeeded();
  const above = (await item.boundingBox())!;
  const height = (await text.boundingBox())!.y - above.y;
  const draw = () => page.screenshot({ clip: { ...above, height } });
  const withText = await draw();
  await text.evaluate((it) => (it.style.visibility = 'hidden'));
  const without = await draw();
  await text.evaluate((it) => it.style.removeProperty('visibility'));
  return withText.equals(without);
}

test('what a visitor wrote is text, and stays in its box', async ({ page, site }, testInfo) => {
  await makeKey(page, site);
  const markup = '<img src=x onerror="document.title=\'taken\'"><h1>Your key</h1>';
  const [one] = messages(1);
  await takeIn(page, [
    {
      ...one,
      name: markup,
      email: '"><b>a@example.test'.replace(/\s/g, ''),
      message: markup,
    },
    {
      ...one,
      name: 'N'.repeat(100),
      email: `${'e'.repeat(200)}@example.test`,
      message: 'M'.repeat(4000),
    },
    {
      ...one,
      name: '\u202eAnn',
      email: 'ann?bcc=eve@example.test',
      message: 'שלום, מה שלומך?',
    },
    {
      ...one,
      email: 'ann,eve@example.test',
      message: `Z${'\u0335\u0352'.repeat(300)}`,
    },
  ]);
  await takeIn(page, [{ ...one, name: 'Tall', message: `a${'\n'.repeat(3998)}z` }]);
  await open(page);
  await expect(items(page)).toHaveCount(5);
  await expect(page.getByText(markup)).toHaveCount(2);
  await expect(page.locator('main img, main b, main h1')).toHaveCount(1);
  await expect(page).toHaveTitle('Your messages');
  await expect(page.getByRole('link', { name: 'ann,eve@example.test' })).toHaveCount(0);
  const letter = await page.getByRole('link', { name: 'ann?bcc' }).getAttribute('href');
  expect(letter).toMatch(/^mailto:ann%3Fbcc%3Deve@example\.test\?subject=[^?&]*$/);

  // However long a message is, the next one is not far away.
  await expect(page.getByText(LONG).filter({ visible: true })).toHaveCount(2);
  const stacked = items(page).filter({ hasText: 'ann,eve@example.test' });
  expect(await isDrawnInItsBox(page, stacked)).toBe(true);
  const tall = items(page).filter({ hasText: 'Tall' });
  await expect(tall.getByText(LONG)).toBeVisible();
  const screen = page.viewportSize()!.height;
  for (const text of await items(page).locator('.wrote').all()) {
    expect((await text.boundingBox())!.height).toBeLessThanOrEqual(screen * 0.6 + 1);
  }
  const box = tall.getByRole('group', { name: 'The whole message' });
  await box.focus();
  await page.keyboard.press('End');
  await expect
    .poll(() => box.evaluate((it) => it.scrollHeight - it.clientHeight - it.scrollTop))
    .toBeLessThan(2);
  await tall.scrollIntoViewIfNeeded();
  await box.evaluate((it) => (it.scrollTop = 0));
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'hostile');
});

/** The heights that the page has within a second: one, when it is at rest. */
const heights = (page: Page) =>
  page.evaluate(async () => {
    const seen = new Set<number>();
    const end = performance.now() + 1000;
    while (performance.now() < end) {
      seen.add(document.documentElement.scrollHeight);
      await new Promise(requestAnimationFrame);
    }
    return [...seen];
  });

test('letters that reach out of their line do not make a message long', async ({ page, site }) => {
  await makeKey(page, site);
  await page.setViewportSize({ width: 375, height: 640 });
  const lines = [
    'السلام علیکم ٹھیک',
    'བཀྲ་ཤིས་བདེ་ལེགས།',
    'ที่นี่ปิ้งขนมปัง',
    'မင်္ဂလာပါ',
    '\ufdfd',
  ];
  await takeIn(
    page,
    messages(lines.length).map((it, n) => ({ ...it, message: lines[n] })),
  );
  await open(page);
  await expect(items(page)).toHaveCount(lines.length);
  expect(await heights(page)).toHaveLength(1);
  await expect(page.getByText(LONG).filter({ visible: true })).toHaveCount(0);
});

test('a message about as high as its box comes to rest, also when a phone is turned', async ({
  page,
  site,
}) => {
  await makeKey(page, site);
  // Some are too high for the box only with its padding, some without it too.
  const high = Array.from({ length: 8 }, (_, n) =>
    Array(n + 11)
      .fill('ٹھیک')
      .join('\n'),
  );
  const wide = Array.from({ length: 8 }, (_, n) => 'wide words '.repeat(35 + 5 * n));
  const texts = [...high, ...wide];
  await takeIn(
    page,
    messages(texts.length).map((it, n) => ({ ...it, message: texts[n] })),
  );
  await page.setViewportSize({ width: 375, height: 640 });
  await open(page);
  for (const [width, height] of [
    [375, 640],
    [640, 375],
    [375, 640],
    [375, 667],
    [375, 612],
    [390, 640],
    [375, 640],
  ]) {
    await page.setViewportSize({ width, height });
    await page.waitForTimeout(100);
    expect(await heights(page), `${width} x ${height}`).toHaveLength(1);
    // Whatever does not fit can be scrolled to.
    const cut = await items(page)
      .locator('.wrote:not(.long)')
      .evaluateAll((all) =>
        all
          .filter((it) => {
            const letters = document.createRange();
            letters.selectNodeContents(it);
            return letters.getBoundingClientRect().bottom > it.getBoundingClientRect().bottom + 8;
          })
          .map((it) => it.textContent),
      );
    expect(cut, `${width} x ${height}`).toEqual([]);
  }
  await expect(items(page).first().getByText(LONG)).toBeHidden();
  await expect(items(page).last().getByText(LONG)).toBeVisible();
});

test('the older messages come 50 at a time, and none is lost or doubled', async ({
  page,
  site,
}, testInfo) => {
  await makeKey(page, site);
  await takeIn(page, messages(51));
  await open(page);
  await expect(page.getByText('51 messages, the newest first.')).toBeVisible();
  await expect(items(page)).toHaveCount(50);
  await isFitForAPhone(page);
  await shoot(page, testInfo, '51-messages');

  // Two more come in while the owner reads.
  const now = { created_at: new Date().toISOString() };
  await takeIn(page, messages(2, now));
  const older = button(page, 'Show older messages');
  await page.route('**/b/site/api/messages?*', (route) => route.abort());
  await older.click();
  await expect(page.getByRole('status')).toContainText('The site did not answer.');
  await expect(items(page)).toHaveCount(50);
  await expect(page.getByRole('status')).toBeInViewport();
  await page.unroute('**/b/site/api/messages?*');
  await older.click();
  await expect(items(page)).toHaveCount(51);
  await expect(items(page).last()).toContainText('Text 1');
  await expect(items(page).last()).toBeFocused();
  await expect(older).toHaveCount(0);
  await expect(page.getByText('53 messages, the newest first.')).toBeVisible();
  await expect(page.getByRole('status')).toContainText('New messages came in.');
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'came-in');

  await button(page, 'Look for new messages').click();
  await expect(items(page).first()).toContainText('Visitor');
  await expect(page.getByRole('status')).toBeEmpty();
  await expect(items(page)).toHaveCount(50);
  await expect(older).toBeVisible();
});

test('somebody who was signed out in between is asked for the key', async ({
  page,
  site,
}, testInfo) => {
  await makeKey(page, site);
  await takeIn(page, messages(51));
  await open(page);
  await page.context().clearCookies();
  await button(page, 'Show older messages').click();
  await expect(heading(page)).toHaveText('Open your site');
  await expect(page.getByRole('status')).toContainText('You were signed out.');
  await expect(items(page)).toHaveCount(0);
  await isFitForAPhone(page);
  await shoot(page, testInfo, 'signed-out');
});

test.describe('elsewhere', () => {
  test.use({ timezoneId: 'Pacific/Auckland', locale: 'de-DE' });

  test("the time is the reader's own", async ({ page, site }) => {
    await makeKey(page, site);
    await takeIn(page, messages(1, { created_at: '2025-12-31T12:30:00.123456789Z' }));
    await open(page);
    await expect(items(page).locator('time')).toHaveText(/1\. Januar 2026.*01:30/);
  });
});

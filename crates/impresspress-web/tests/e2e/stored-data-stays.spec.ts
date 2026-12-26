import { appendFile, mkdtemp, readFile, readdir, rm, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { chromium, test, expect, type Page } from '@playwright/test';
import { stopWorkers } from './fixtures/stopped-runtime';

/**
 * What is stored in this browser stays there, also after a crash of the browser.
 * And a start that does not find the database it saved stops and says so: it
 * does not start on an empty one, and it erases nothing. The person decides.
 *
 * `impresspress-browser`'s `js/test/db_init.test.mjs` has every case of both.
 * This is the real worker, its boot shell and a real OPFS, and for the crash a
 * real Chromium with a profile of its own.
 */

const DATABASE = 'impresspress.db';
const SAVED_MARK = 'impresspress.saved';
const WITNESS = 'e2e-stored-beside-the-database.txt';
/** LevelDB reads its log in blocks of this size. */
const LOG_BLOCK = 32 * 1024;

/** Load the app and wait for the page its boot lands on. */
async function boot(page: Page) {
  await page.goto('/', { waitUntil: 'commit' });
  await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
  await expect(page.locator('input#email')).toBeVisible();
}

/** The names in the origin's OPFS root. */
async function stored(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    const root = await navigator.storage.getDirectory();
    const names: string[] = [];
    for await (const [name] of (root as any).entries()) names.push(name);
    return names.sort();
  });
}

const API = '/b/storage/api/buckets/after-a-crash';

/** Make a bucket with a file in it, and answer both statuses. */
async function storeAFile(bucket: string): Promise<number[]> {
  const [, buckets, name] = bucket.match(/^(.*)\/([^/]+)$/)!;
  const made = await fetch(buckets, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ name }),
  });
  const put = await fetch(`${bucket}/objects?key=a.txt`, {
    method: 'POST',
    headers: { 'Content-Type': 'text/plain' },
    body: 'stored after a crash',
  });
  return [made.status, put.status];
}

async function readTheFile(bucket: string): Promise<string> {
  const answer = await fetch(`${bucket}/objects/a.txt`, { cache: 'no-store' });
  return `${answer.status} ${await answer.text()}`;
}

/** The stopped screen, asking about a database that is gone. */
async function expectAsked(page: Page) {
  await expect(page.locator('#impresspress-stopped-title')).toHaveText(/couldn't start$/, {
    timeout: 60_000,
  });
  await expect(page.locator('#impresspress-stopped-cause')).toHaveText(
    /^What this app had saved in this browser is gone: .*A reset erases what is left, and the app starts anew\.$/,
  );
  await expect(page.getByRole('button', { name: 'Try again' })).toBeVisible();
}

test('a start without the database it saved asks, keeps what is left, and starts anew after a reset', async ({
  page,
}) => {
  await boot(page);
  expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, SAVED_MARK]));

  // While no worker runs: a running one holds the database and writes it back.
  await stopWorkers(page);
  await page.evaluate(
    async ({ database, witness }) => {
      const root = await navigator.storage.getDirectory();
      await root.getFileHandle(witness, { create: true });
      await root.removeEntry(database);
    },
    { database: DATABASE, witness: WITNESS },
  );
  const left = await stored(page);
  expect(left).not.toContain(DATABASE);

  await page.goto('/b/auth/login', { waitUntil: 'commit' });
  await expectAsked(page);
  expect(await stored(page)).toEqual(left);

  // Another start finds the same.
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(page.locator('#impresspress-stopped-next')).toHaveText(/^Restarting it didn't help\./, {
    timeout: 60_000,
  });
  await expectAsked(page);
  expect(await stored(page)).toEqual(left);

  await page.getByRole('button', { name: 'Reset local data and reload' }).click();
  await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
  await expect(page.locator('input#email')).toBeVisible();
  const anew = await stored(page);
  expect(anew).toEqual(expect.arrayContaining([DATABASE, SAVED_MARK]));
  expect(anew).not.toContain(WITNESS);
});

for (const [how, held] of [
  ['the page was closed in the middle of', false],
  ['could not remove everything, and the person goes on', true],
] as const) {
  test(`an erase that ${how} is followed by a start as on a first visit`, async ({ page }) => {
    await boot(page);
    await stopWorkers(page);
    // `eraseData` in the boot shell, as far as it has got: its mark, then the
    // database. A file under `storage/` is left, in the second test for as long
    // as another tab has it open.
    const other = await page.context().newPage();
    await other.goto('/manifest.json');
    await other.evaluate(
      async ({ database, held }) => {
        const root = await navigator.storage.getDirectory();
        await root.getFileHandle('impresspress.erasing', { create: true });
        const folder = await root.getDirectoryHandle('storage', { create: true });
        const file = await folder.getFileHandle('left.txt', { create: true });
        if (held) (window as any).__held = await file.createWritable();
        await root.removeEntry(database);
      },
      { database: DATABASE, held },
    );

    await page.goto('/b/auth/login', { waitUntil: 'commit' });
    await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
    const names = await stored(page);
    expect(names).toEqual(expect.arrayContaining([DATABASE, SAVED_MARK]));
    expect(names).not.toContain('impresspress.erasing');
    expect(names.includes('storage')).toBe(held);
  });
}

test('what a broken-off write left is removed after a start, and nothing else', async ({ page }) => {
  await boot(page);
  await stopWorkers(page);
  // Chromium's own names for a write that is under way, as they are left when it
  // ends there; and a write that really is under way, in another tab.
  const other = await page.context().newPage();
  await other.goto('/manifest.json');
  await other.evaluate(async (database) => {
    const root = await navigator.storage.getDirectory();
    const site = await (await root.getDirectoryHandle('storage', { create: true })).getDirectoryHandle('site', {
      create: true,
    });
    const make = (folder: FileSystemDirectoryHandle, name: string) => folder.getFileHandle(name, { create: true });
    for (const name of [`${database}.crswap`, `${database}.1.crswap`, 'somebody-elses.crswap']) await make(root, name);
    for (const name of ['a', 'a.__meta__', 'a.crswap', 'a.__meta__.crswap']) await make(site, name);
    (window as any).__writing = await (await make(site, 'busy')).createWritable();
    await (window as any).__writing.write('whole');
  }, DATABASE);
  const siteFiles = () =>
    other.evaluate(async () => {
      const root = await navigator.storage.getDirectory();
      const site = await (await root.getDirectoryHandle('storage')).getDirectoryHandle('site');
      const names: string[] = [];
      for await (const [name] of (site as any).entries()) names.push(name);
      return names.sort();
    });
  expect(await siteFiles()).toEqual(['a', 'a.__meta__', 'a.__meta__.crswap', 'a.crswap', 'busy', 'busy.crswap']);

  await page.goto('/b/auth/login', { waitUntil: 'commit' });
  await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
  await expect.poll(siteFiles, { timeout: 30_000 }).toEqual(['a', 'a.__meta__', 'busy', 'busy.crswap']);
  expect(await stored(page)).toEqual([DATABASE, SAVED_MARK, 'somebody-elses.crswap', 'storage'].sort());

  const written = await other.evaluate(async () => {
    await (window as any).__writing.close();
    const root = await navigator.storage.getDirectory();
    const site = await (await root.getDirectoryHandle('storage')).getDirectoryHandle('site');
    return (await (await site.getFileHandle('busy')).getFile()).text();
  });
  expect(written, 'the write that was under way ends well').toBe('whole');
});

/** The folder in which Chromium keeps the names of this profile's stored files, as a LevelDB. */
const namesOf = (profile: string) => path.join(profile, 'Default', 'File System', '000', 't', 'Paths');

/** The log of those names. */
async function logOf(profile: string): Promise<string> {
  const logs = (await readdir(namesOf(profile))).filter((name) => name.endsWith('.log')).sort();
  expect(logs, `Chromium keeps a log in ${namesOf(profile)}`).not.toEqual([]);
  return path.join(namesOf(profile), logs[logs.length - 1]);
}

/**
 * Leave that log as a crash of the browser can: it ends in the head of a record
 * (checksum, length, type), and the rest was not written. At the start of a
 * block, which is where most of a block comes after it.
 */
async function endInTheMiddleOfARecord(log: string) {
  const { size } = await stat(log);
  const restOfTheBlock = Buffer.alloc((LOG_BLOCK - (size % LOG_BLOCK)) % LOG_BLOCK);
  await appendFile(log, Buffer.concat([restOfTheBlock, Buffer.from([0x28, 0x0d, 0x8d, 0xce, 0x36, 0x00, 0x01])]));
}

test('what is saved and stored after a crash of the browser is there at its next start', async ({
  baseURL,
}, testInfo) => {
  test.setTimeout(180_000);
  const profile = await mkdtemp(path.join(tmpdir(), 'e2e-after-a-crash-'));
  const visit = async (look: (page: Page) => Promise<void>) => {
    const context = await chromium.launchPersistentContext(profile, { baseURL });
    try {
      await look(context.pages()[0]);
    } finally {
      await context.close();
    }
  };
  /** Whether this Chromium writes on in the log that the crash has cut short. */
  let wroteOn = false;
  const signIn = async (page: Page) => {
    await page.goto('/b/auth/login', { waitUntil: 'commit' });
    await expect(page.locator('input#email')).toBeVisible({ timeout: 30_000 });
    await page.locator('input#email').fill('admin@example.com');
    await page.locator('input#password').fill('admin123');
    await page.getByRole('button', { name: /sign in/i }).click();
    await page.waitForURL(/\/b\/admin\//, { timeout: 30_000 });
  };
  try {
    await visit(boot);
    await endInTheMiddleOfARecord(await logOf(profile));

    await visit(async (page) => {
      await boot(page);
      // Chromium from 161 has begun a new one by now, and removed the other.
      const log = await logOf(profile);
      // Written before the app writes anything: what this browser loses.
      const before = (await stat(log)).size;
      await page.evaluate(async (name) => {
        await (await navigator.storage.getDirectory()).getFileHandle(name, { create: true });
      }, WITNESS);
      const after = (await stat(log)).size;
      expect(after - before, 'the app has written nothing yet').toBeLessThan(1000);

      await signIn(page);
      expect(await page.evaluate(storeAFile, API)).toEqual([200, 200]);
      wroteOn = /Reusing old log/.test(await readFile(path.join(namesOf(profile), 'LOG'), 'utf8'));
      if (wroteOn) expect.soft((await stat(log)).size - after).toBeGreaterThan(40 * 1024);
    });

    await visit(async (page) => {
      await signIn(page);
      const names = await stored(page);
      expect(names).toEqual(expect.arrayContaining([DATABASE, SAVED_MARK]));
      expect(await page.evaluate(readTheFile, API)).toBe('200 stored after a crash');
      if (wroteOn) {
        expect(names, 'this Chromium loses what is written right behind a crash').not.toContain(WITNESS);
      } else {
        testInfo.annotations.push({
          type: 'note',
          description:
            'This Chromium starts a new log after a crash, so it loses nothing and this test proves nothing. ' +
            "Once no supported browser is older, `startNewBlock` in impresspress-browser's bridge.js can go.",
        });
      }
    });
  } finally {
    await rm(profile, { recursive: true, force: true });
  }
});

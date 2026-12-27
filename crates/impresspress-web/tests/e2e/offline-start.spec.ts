import { createHash } from 'node:crypto';
import { cpSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { test, expect, type Page } from '@playwright/test';
import { serveGated } from './fixtures/gated-server';

/**
 * After one visit the app starts without a network, with what was stored in it;
 * a newer bundle still arrives with the next visit that has one, and is as
 * complete. Offline is a host that is gone, and every visit is a browser of its
 * own over one profile, so its first request starts the service worker.
 */

const PKG = fileURLToPath(new URL('../../pkg', import.meta.url));
const PORT = 8100;
const ORIGIN = `http://127.0.0.1:${PORT}`;
const FILE = '/b/storage/api/buckets/offline-start/objects';

const assetsOf = (dir: string): Record<string, string> =>
  JSON.parse(readFileSync(path.join(dir, 'asset-manifest.json'), 'utf8')).assets;
const binariesOf = (dir: string) =>
  ['impresspress_web_bg.wasm', 'vendor/sql-wasm.wasm'].map((name) => assetsOf(dir)[name]).sort();

/** `pkg/` as a later build: both binaries with other bytes, and all three hashed files under names of their own. */
function laterBuild(dir: string) {
  cpSync(PKG, dir, { recursive: true });
  const { 'impresspress_web.js': glue, ...binaries } = assetsOf(dir);
  const renamed = [glue, ...Object.values(binaries)].map((from) => {
    const file = path.join(dir, from);
    // An empty custom section, which the engine skips.
    if (from !== glue) writeFileSync(file, Buffer.concat([readFileSync(file), Buffer.from([0, 1, 0])]));
    const hash = from === glue ? '0123abcd' : createHash('sha256').update(readFileSync(file)).digest('hex').slice(0, 8);
    const to = from.replace(/[0-9a-f]{8}(?=\.\w+$)/, hash);
    renameSync(file, path.join(dir, to));
    return [from, to];
  });
  for (const file of [renamed[0][1], 'sw.js', 'asset-manifest.json']) {
    let text = readFileSync(path.join(dir, file), 'utf8');
    for (const [from, to] of renamed) text = text.replaceAll(path.basename(from), path.basename(to));
    writeFileSync(path.join(dir, file), text);
  }
}

async function signIn(page: Page) {
  await page.goto(`${ORIGIN}/b/auth/login`, { waitUntil: 'commit' });
  await page.locator('input#email').fill('admin@example.com', { timeout: 60_000 });
  await page.locator('input#password').fill('admin123');
  await page.getByRole('button', { name: /sign in/i }).click();
  await page.waitForURL(/\/b\/admin\//, { timeout: 30_000 });
}

/** The site is there, and so is the file the first visit stored. */
async function expectTheStoredSite(page: Page) {
  await signIn(page);
  const read = (url: string) => fetch(url, { cache: 'no-store' }).then((answer) => answer.text());
  expect(await page.evaluate(read, `${FILE}/a.txt`)).toBe('kept');
}

/** The binaries the service worker keeps. */
const kept = (page: Page) =>
  page.evaluate(async () => {
    const cache = await caches.open('__impresspress_runtime');
    return (await cache.keys()).map((request) => new URL(request.url).pathname).sort();
  });

test('the app starts without a network, and a newer version still replaces it', async ({ playwright, browserName }) => {
  test.setTimeout(240_000);
  const scratch = mkdtempSync(path.join(tmpdir(), 'impresspress-offline-'));
  const later = path.join(scratch, 'later');
  laterBuild(later);
  const visit = async (act: (page: Page) => Promise<void>) => {
    const context = await playwright[browserName].launchPersistentContext(path.join(scratch, 'profile'));
    try {
      await act(await context.newPage());
    } finally {
      await context.close();
    }
  };
  const online = async (dir: string, act: (page: Page) => Promise<void>) => {
    const server = await serveGated(dir, PORT);
    try {
      await visit(act);
    } finally {
      await server.close();
    }
  };

  try {
    await online(PKG, async (page) => {
      await page.goto(ORIGIN, { waitUntil: 'commit' });
      await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
      await signIn(page);
      const stored = await page.evaluate(async (file) => {
        const [, buckets, name] = file.match(/^(.*)\/([^/]+)\/objects$/)!;
        const headers = { 'Content-Type': 'application/json' };
        const made = await fetch(buckets, { method: 'POST', headers, body: JSON.stringify({ name }) });
        const put = await fetch(`${file}?key=a.txt`, {
          method: 'POST',
          headers: { 'Content-Type': 'text/plain' },
          body: 'kept',
        });
        return [made.status, put.status];
      }, FILE);
      expect(stored).toEqual([200, 200]);
    });

    await test.step('offline', () => visit(expectTheStoredSite));

    await test.step('a newer version arrives', () =>
      online(later, async (page) => {
        await expectTheStoredSite(page);
        await expect.poll(() => kept(page), { timeout: 60_000 }).toEqual(expect.arrayContaining(binariesOf(later)));
        const installing = () => navigator.serviceWorker.getRegistration().then((found) => found?.installing ?? null);
        await expect.poll(() => page.evaluate(installing)).toBeNull();
      }));
    // On a visit of its own: under Playwright, Chromium can leave a version that
    // has installed waiting (`nextDeploymentTakesOver` in `sw-update.spec.ts`).
    await test.step('and has replaced the other by the next visit', () =>
      online(later, async (page) => {
        await expectTheStoredSite(page);
        await expect.poll(() => kept(page), { timeout: 60_000 }).toEqual(binariesOf(later));
      }));

    await test.step('and starts offline as well', () => visit(expectTheStoredSite));

    await test.step('offline without its binaries it says what is wrong', async () => {
      await visit(async (page) => {
        await expectTheStoredSite(page);
        await page.evaluate(() => caches.delete('__impresspress_runtime'));
      });
      await visit(async (page) => {
        await page.goto(ORIGIN);
        await expect(page.locator('p')).toHaveText(/^This app can't start: .* Nothing you saved here was erased\./);
      });
    });

    await test.step('and online it has them again', () =>
      online(later, async (page) => {
        await expectTheStoredSite(page);
        expect(await kept(page)).toEqual(binariesOf(later));
      }));
    await visit(expectTheStoredSite);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});

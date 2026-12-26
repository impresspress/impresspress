import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { chromium, test, expect, type Browser, type BrowserContext, type Page } from '@playwright/test';
import { serveGated, type GatedServer } from './fixtures/gated-server';
import { DATABASE, databaseBytes, onTheDatabase } from './fixtures/stored-database';
import {
  holdLoader,
  killRuntime,
  leftCause,
  recordShellStatus,
  served,
  stopWorkers,
  tellShell,
} from './fixtures/stopped-runtime';

/**
 * What a start of the app, and a recovery, do to the data this browser stores
 * for it: nothing. Only the person erases it, with "Reset".
 *
 *  1. The start fails on what is stored, and whatever the reason: the app
 *     restarts once, and then either runs with everything there, or the
 *     stopped screen says why, and everything is still there. "Reset" from
 *     that screen starts clean.
 *  2. A started runtime dies on a navigation → the shell says why and
 *     replaces the worker; the data is still there.
 *  3. The app does not answer in time → nothing is restarted and nothing is
 *     erased; the shell waits, then asks, and "Keep waiting" is how a slow
 *     start gets to finish.
 *  4. Two tabs are told of one death → one of them replaces the worker, once;
 *     the other joins the app the first one's recovery left. "Reset" in the
 *     other still erases.
 *  5. The restart cannot be brought in, because the host does not give it →
 *     the stopped screen, again after every button, and the app once the host
 *     gives it.
 *  6. "Reset" while the worker is still starting → the data is really gone
 *     afterwards; and an erase the browser refuses is said, not assumed.
 *
 * Neither a recovery nor a reset touches the model weights the page engines
 * keep in Cache Storage (`MODEL_WEIGHTS`).
 *
 * `impresspress-bundle`'s `tests/sw/loader_recovery.test.mjs` drives every
 * road through the rendered loader against stubs. This is the real worker,
 * the real wasm and a real OPFS, on a static host with no fallback for the
 * paths only the runtime serves — which is what this job's
 * `python3 -m http.server` is.
 *
 * The witness is a file of the test's own beside the app's database in OPFS.
 * An erase removes every entry of the origin's root, so the witness is gone
 * exactly when the data is.
 */

const WITNESS = 'e2e-recovery-witness.txt';
const LOGIN = '/b/auth/login';
const KEPT = 'restarting it; the data stored locally in this browser is kept…';

/** Load the app and wait for the page its boot lands on. */
async function boot(page: Page) {
  await page.goto('/', { waitUntil: 'commit' });
  await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
  await expect(page.locator('input#email')).toBeVisible();
}

/** Put the witness beside the app's database. */
async function plantWitness(page: Page) {
  await page.evaluate(async (name) => {
    const root = await navigator.storage.getDirectory();
    const handle = await root.getFileHandle(name, { create: true });
    const writable = await handle.createWritable();
    await writable.write('data that only a reset may touch');
    await writable.close();
  }, WITNESS);
  expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));
}

/**
 * Model weights the page engines' libraries keep in Cache Storage, under the
 * cache names they use: WebLLM's (`webllm-engine.js`) and transformers.js's
 * (`embed-engine.js`, `t2i-engine.js`). Hundreds of MB to several GB in real
 * use, and not the app's state: no recovery and no reset may drop them —
 * only the app's own caches (`dropCaches` in `loader.js`).
 */
const MODEL_WEIGHTS = [
  { cache: 'webllm/model', url: '/e2e-model-witness/webllm-params_shard_0.bin' },
  { cache: 'transformers-cache', url: '/e2e-model-witness/onnx/model_quantized.onnx' },
];

/** Put an entry in each model cache. */
async function plantModelWeights(page: Page) {
  await page.evaluate(async (weights) => {
    for (const { cache, url } of weights) {
      await (await caches.open(cache)).put(url, new Response('model weights'));
    }
  }, MODEL_WEIGHTS);
  expect(await modelWeights(page)).toEqual(MODEL_WEIGHTS.map(({ url }) => url));
}

/** The planted model-weight entries still in Cache Storage. */
async function modelWeights(page: Page): Promise<string[]> {
  return page.evaluate(async (weights) => {
    const left: string[] = [];
    for (const { cache, url } of weights) {
      if (!(await caches.has(cache))) continue;
      if (await (await caches.open(cache)).match(url)) left.push(url);
    }
    return left;
  }, MODEL_WEIGHTS);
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

/**
 * Leave a database this build cannot use: not a database at all. Written
 * while no worker is running — a running one holds its own copy and would
 * write it back — so the next worker to start is the one that meets it.
 */
async function corruptDatabase(page: Page) {
  await stopWorkers(page);
  await page.evaluate(async (name) => {
    const root = await navigator.storage.getDirectory();
    const handle = await root.getFileHandle(name);
    const writable = await handle.createWritable();
    await writable.write(new TextEncoder().encode('this is not a database '.repeat(400)));
    await writable.close();
  }, DATABASE);
}

/** The stopped screen, after the one restart. */
async function expectStopped(page: Page, cause: RegExp) {
  await expect(page.locator('#impresspress-stopped-title')).toHaveText(/couldn't start$/, {
    timeout: 60_000,
  });
  await expect(page.locator('#impresspress-stopped-next')).toHaveText(
    /^Restarting it didn't help\. You can try again, which keeps the data/,
  );
  await expect(page.locator('#impresspress-stopped-cause')).toHaveText(cause);
}

/** Everything a start may not touch, to compare before and after. */
async function everything(page: Page) {
  const names = (await stored(page)).filter((name) => !name.endsWith('.crswap'));
  return { names, database: await databaseBytes(page), models: await modelWeights(page) };
}

/** "Reset", from the stopped screen: the app starts as on a first visit. */
async function resetStartsClean(page: Page) {
  await page.getByRole('button', { name: 'Reset local data and reload' }).click();
  // Not by the address: the stopped screen can be at that of the sign-in.
  await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
  expect(new URL(page.url()).pathname).toBe(LOGIN);
  const after = await stored(page);
  expect(after).toContain(DATABASE);
  expect(after).not.toContain(WITNESS);
  expect(await modelWeights(page), 'the model weights survived the reset').toEqual(
    MODEL_WEIGHTS.map(({ url }) => url),
  );
}

// A row of the test's own in the app's database, and a database a build from
// before the newest migrations left: the next start has something to apply,
// and to write.
const A_ROW = `CREATE TABLE e2e_kept (words TEXT); INSERT INTO e2e_kept VALUES ('still here');`;
const EARLIER = `
  DELETE FROM impresspress__admin__applied_migrations
    WHERE block_name = 'wafer-run/auth' AND file_name >= '019';
  UPDATE impresspress__admin__block_settings SET current_hash = ''
    WHERE block_name = 'wafer-run/auth';`;
/** The row, and how many of the migrations `EARLIER` took back are recorded. */
const READ_BACK = `
  SELECT words, (SELECT count(*) FROM impresspress__admin__applied_migrations
    WHERE block_name = 'wafer-run/auth' AND file_name >= '019') > 0 FROM e2e_kept`;

test('a start on a file that is no database keeps everything, and a reset starts clean', async ({
  page,
}) => {
  await boot(page);
  await plantWitness(page);
  await plantModelWeights(page);
  await corruptDatabase(page);
  const before = await everything(page);

  const statusLines = await recordShellStatus(page);
  await page.reload({ waitUntil: 'commit' });
  await expectStopped(page, /runtime initialize\(\) failed:/);
  expect(statusLines.filter((line) => line.endsWith(KEPT)).length, 'one restart').toBe(1);
  expect(await everything(page)).toEqual(before);

  // Another start finds the same. (On a new document: the screen that was there
  // says the same words.)
  const again = page.waitForEvent('framenavigated');
  await page.getByRole('button', { name: 'Try again' }).click();
  await again;
  await expectStopped(page, /runtime initialize\(\) failed:/);
  expect(await everything(page)).toEqual(before);

  await resetStartsClean(page);
});

test('a start whose migration fails on what is stored keeps everything, and a reset starts clean', async ({
  page,
}) => {
  await boot(page);
  await plantWitness(page);
  await plantModelWeights(page);
  await stopWorkers(page);
  // 018 drops a table that is not there: its statements fail.
  await onTheDatabase(page, A_ROW + EARLIER.replaceAll("'019'", "'018'"));
  const before = await everything(page);

  await page.reload({ waitUntil: 'commit' });
  await expectStopped(page, /018_drop_jwt_blocklist/);
  expect(await everything(page)).toEqual(before);

  await resetStartsClean(page);
});

test('a start that cannot save because the storage is full keeps everything, and goes on once there is room', async ({
  page,
}) => {
  await boot(page);
  await plantWitness(page);
  await plantModelWeights(page);
  await stopWorkers(page);
  await onTheDatabase(page, A_ROW + EARLIER);
  const before = await everything(page);

  const cdp = await page.context().newCDPSession(page);
  const { origin } = new URL(page.url());
  await cdp.send('Storage.overrideQuotaForOrigin', { origin, quotaSize: 1000 });
  await page.reload({ waitUntil: 'commit' });
  await expectStopped(page, /runtime initialize\(\) failed:/);
  expect(await everything(page)).toEqual(before);

  await cdp.send('Storage.overrideQuotaForOrigin', { origin });
  await page.getByRole('button', { name: 'Try again' }).click();
  await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
  await expect(page.locator('input#email')).toBeVisible();
  await stopWorkers(page);
  expect(await onTheDatabase(page, READ_BACK)).toEqual([['still here', 1]]);
  expect((await everything(page)).names).toEqual(before.names);
  expect(await modelWeights(page)).toEqual(before.models);
});

test('a navigation the runtime dies on shows the cause and keeps the local data', async ({
  page,
  request,
}) => {
  // The host alone has nothing at this path: only a registered worker can
  // answer a navigation to it.
  expect((await request.get(LOGIN)).status(), 'the host has no fallback').toBe(404);

  await boot(page);
  await plantWitness(page);

  const cause = 'injected by recovery.spec.ts';
  const statusLines = await recordShellStatus(page);
  await killRuntime(page, cause);
  const answer = await page.goto(LOGIN, { waitUntil: 'commit' });
  expect(answer!.fromServiceWorker(), 'answered by the worker').toBe(true);
  expect(answer!.status()).toBe(200);

  await expect
    .poll(() => statusLines, { message: 'the boot shell said why, and that the data is kept' })
    .toContain(`The app's runtime stopped: error handling request: Error: ${cause} — ${KEPT}`);

  await served(page);
  await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
  expect(new URL(page.url()).pathname).toBe(LOGIN);
  expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));
});

// Every tab of an origin shares the worker and the data, and a dead worker
// answers each of them with the shell and the cause. Uncoordinated, the
// second tab to act would replace the worker the first one's recovery
// brought in, under what the person has done since — here, in a tab held
// back the way a throttled background tab is, well after the first is done.
test('two tabs told of one death restart the app once, and what the first then writes survives the second', async ({
  context,
}) => {
  const first = await context.newPage();
  const second = await context.newPage();
  await boot(first);
  await boot(second);
  await plantWitness(first);

  const releaseFirst = await holdLoader(first);
  const releaseSecond = await holdLoader(second);
  const firstLines = await recordShellStatus(first);
  const secondLines = await recordShellStatus(second);
  await killRuntime(first, 'injected by recovery.spec.ts for two tabs');

  // Both tabs get the shell from the worker whose runtime died, and both
  // sit there: neither loader has run.
  await first.reload({ waitUntil: 'commit' });
  await expect(first.locator('#status')).toHaveText('Loading...');
  await second.reload({ waitUntil: 'commit' });
  await expect(second.locator('#status')).toHaveText('Loading...');
  const death = await leftCause(second);
  expect(death.stage).toBe('request');
  expect(death.id).toMatch(/^[0-9a-f-]{36}$/);

  // The first tab recovers: it restarts the app, and the app is back.
  releaseFirst();
  await expect
    .poll(() => firstLines.filter((line) => line.endsWith(KEPT)).length, { timeout: 60_000 })
    .toBe(1);
  await served(first);
  await expect(first.locator('input#email')).toBeVisible({ timeout: 60_000 });
  const workerOf = (page: Page) =>
    page.evaluate(async () => (await navigator.serviceWorker.getRegistration())!.active!.scriptURL);
  const replacement = await workerOf(first);
  expect(replacement).toMatch(/\/sw\.js\?recovery=\d+$/);

  // The person carries on there: data written AFTER the recovery.
  const AFTER = 'e2e-written-after-the-recovery.txt';
  await first.evaluate(async (name) => {
    const root = await navigator.storage.getDirectory();
    const writable = await (await root.getFileHandle(name, { create: true })).createWritable();
    await writable.write('what the person did after the app came back');
    await writable.close();
  }, AFTER);

  // Only now does the second tab get to run — holding the same death, as a
  // shell that was listening when the worker died holds it.
  // (What it says while it joins is replaced by its next progress line in
  // the same breath, so there is nothing on screen to wait for; what it did
  // and did not do is read below.)
  await tellShell(second, death);
  releaseSecond();
  await served(second);
  await expect(second.locator('input#email')).toBeVisible({ timeout: 60_000 });
  expect(new URL(second.url()).pathname).toBe(LOGIN);

  // Exactly one restart, by the first tab; the second restarted nothing — and it did act on what it was told: the breaker is consumed.
  expect(secondLines.filter((line) => line.endsWith(KEPT))).toEqual([]);
  expect(secondLines.length, 'the second tab booted through the shell').toBeGreaterThan(0);
  expect(firstLines.filter((line) => line.endsWith(KEPT)).length).toBe(1);
  expect(await stored(first)).toEqual(expect.arrayContaining([DATABASE, WITNESS, AFTER]));
  // And the first tab's app is still the app: its worker is there and answers.
  expect(await workerOf(second)).toBe(replacement);
  expect(await first.evaluate(async () => (await fetch('/b/auth/login')).status)).toBe(200);
});

// A tab can be under a dead worker and have been told nothing: the cause
// the worker left was for a shell that never read it, or another tab's shell
// took it. Such a tab boots as any tab does — and its probe is what finds
// the worker dead, so it still ends in a recovery that keeps the data, on
// the page it was on.
test('a tab under a dead worker that was left no cause still gets the app back, data kept', async ({
  page,
}) => {
  await boot(page);
  await plantWitness(page);

  const release = await holdLoader(page);
  const statusLines = await recordShellStatus(page);
  const cause = 'injected by recovery.spec.ts with no cause left';
  await killRuntime(page, cause);
  await page.goto(LOGIN, { waitUntil: 'commit' });
  await expect(page.locator('#status')).toHaveText('Loading...');
  // The shell is standing there, its loader not yet run; what the worker
  // left for it goes.
  expect(await page.evaluate(() => caches.delete('__impresspress_sw_stopped'))).toBe(true);
  release();

  await expect
    .poll(() => statusLines, { timeout: 60_000 })
    .toContain(`The app's runtime stopped: error handling request: Error: ${cause} — ${KEPT}`);
  await served(page);
  await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
  expect(new URL(page.url()).pathname).toBe(LOGIN);
  expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));
});

// The same two tabs, neither held back: the death navigates both at once and
// both loaders run together. One takes the lock and registers the
// replacement; the other gets the lock while that replacement is still
// installing and the dead worker is still the registration's active one. It
// must boot onto the replacement — registering the dead worker's script URL
// there would be a registration over it, discarding it under the first tab.
test('two tabs recovering at the same moment both end in the app, on one replacement', async ({
  context,
}) => {
  const first = await context.newPage();
  const second = await context.newPage();
  await boot(first);
  await boot(second);
  await plantWitness(first);

  const releaseFirst = await holdLoader(first);
  const releaseSecond = await holdLoader(second);
  const firstLines = await recordShellStatus(first);
  const secondLines = await recordShellStatus(second);
  await killRuntime(first, 'injected by recovery.spec.ts for two tabs at once');
  await first.reload({ waitUntil: 'commit' });
  await expect(first.locator('#status')).toHaveText('Loading...');
  await second.reload({ waitUntil: 'commit' });
  await expect(second.locator('#status')).toHaveText('Loading...');

  releaseFirst();
  releaseSecond();

  for (const page of [first, second]) {
    await served(page);
    await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
    expect(new URL(page.url()).pathname).toBe(LOGIN);
  }
  const lines = [...firstLines, ...secondLines];
  // One restart between them, no replacement discarded, nobody left waiting.
  expect(lines.filter((line) => line.endsWith(KEPT)).length).toBe(1);
  expect(lines.filter((line) => line.startsWith('Error:'))).toEqual([]);
  expect(lines.filter((line) => line.includes('has not answered'))).toEqual([]);
  // Both are on the same worker: the one replacement.
  const workerOf = (page: Page) =>
    page.evaluate(async () => (await navigator.serviceWorker.getRegistration())!.active!.scriptURL);
  expect(await workerOf(first)).toMatch(/\/sw\.js\?recovery=\d+$/);
  expect(await workerOf(second)).toBe(await workerOf(first));
  expect(await stored(first)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));
});

// Its own host, for a browser whose writes fail while `when` holds: the job's
// cannot put a script before the worker's.
const failingWrites = (when: string) =>
  `const write = FileSystemWritableFileStream.prototype.write;
   FileSystemWritableFileStream.prototype.write = async function (...args) {
     if (${when}) throw new Error('a write failed');
     return write.apply(this, args);
   };`;

// The write that fails is the next one after the test asks for it, once, so the
// restart finds a browser that writes again.
test('a start whose one write fails restarts, and everything is there', async ({ browser }) => {
  const server = await serveGated(PKG, OWN_PORT);
  server.before('sw.js', failingWrites(`await caches.delete('e2e-fail-one-write')`));
  const context = await browser.newContext({ baseURL: `http://127.0.0.1:${OWN_PORT}` });
  try {
    const page = await context.newPage();
    await boot(page);
    await plantWitness(page);
    await plantModelWeights(page);
    await stopWorkers(page);
    await onTheDatabase(page, A_ROW + EARLIER);
    const { names, models } = await everything(page);
    await page.evaluate(() => caches.open('e2e-fail-one-write').then(() => undefined));

    const statusLines = await recordShellStatus(page);
    await page.reload({ waitUntil: 'commit' });
    await expect
      .poll(() => statusLines.find((line) => line.endsWith(KEPT)) ?? null, { timeout: 60_000 })
      .toContain('a write failed');
    await served(page);
    await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
    await stopWorkers(page);
    expect(await onTheDatabase(page, READ_BACK)).toEqual([['still here', 1]]);
    expect((await everything(page)).names).toEqual(names);
    expect(await modelWeights(page)).toEqual(models);
  } finally {
    await context.close();
    await server.close();
  }
});

// The app cannot start, and what is to replace its worker cannot be had
// either: the page stays on the two buttons, whichever is pressed and however
// often it is loaded, and the first press after the host is well again works.
test('while the host does not give the app out, the page stays on two working buttons', async ({
  browser,
}) => {
  test.setTimeout(180_000);
  const server = await serveGated(PKG, OWN_PORT);
  server.before('sw.js', failingWrites(`await caches.has('e2e-fail-writes')`));
  const context = await browser.newContext({ baseURL: `http://127.0.0.1:${OWN_PORT}` });
  try {
    const page = await context.newPage();
    await boot(page);
    await plantWitness(page);
    await plantModelWeights(page);
    await stopWorkers(page);
    await onTheDatabase(page, A_ROW + EARLIER);
    const { names } = await everything(page);
    await page.evaluate(() => caches.open('e2e-fail-writes').then(() => undefined));
    server.refuse('.wasm');

    let loads = 0;
    page.on('framenavigated', (frame) => {
      if (frame === page.mainFrame()) loads += 1;
    });
    const retry = page.getByRole('button', { name: 'Try again' });
    const reset = page.getByRole('button', { name: 'Reset local data and reload' });
    /** The two buttons, and a page that has stopped loading. */
    const settled = async () => {
      await expect(retry).toBeEnabled({ timeout: 60_000 });
      await expect(reset).toBeEnabled();
      expect(loads, 'page loads').toBeLessThanOrEqual(4);
      loads = 0;
      await page.waitForTimeout(1500);
      expect(loads, 'page loads while nobody does anything').toBe(0);
    };

    // Every press asks the host again. A load does not: this tab's one restart
    // has been used, so the page only says what it is about.
    await page.reload({ waitUntil: 'commit' });
    await settled();
    for (const button of [retry, reset, null, retry]) {
      const refused = server.refused();
      if (button === null) {
        await page.reload({ waitUntil: 'commit' });
      } else {
        await button.click();
        await expect.poll(() => server.refused(), { timeout: 60_000 }).toBeGreaterThan(refused);
      }
      await settled();
      expect((await everything(page)).names).toEqual(names);
    }

    server.refuse(null);
    await page.evaluate(() => caches.delete('e2e-fail-writes'));
    await retry.click();
    await expect(page.locator('input#email')).toBeVisible({ timeout: 60_000 });
    await stopWorkers(page);
    expect(await onTheDatabase(page, READ_BACK)).toEqual([['still here', 1]]);
  } finally {
    await context.close();
    await server.close();
  }
});

// Two tabs of one failure: this one shows the stopped screen, and the other has
// the app back by now, on the same data, and goes on writing. "Reset" is there
// to erase, so it does, and what the other tab's worker holds does not come
// back: not now, and not when the browser is started again.
test('a reset erases under an app that another tab has brought back, and nothing old returns', async () => {
  test.setTimeout(180_000);
  const server = await serveGated(PKG, OWN_PORT);
  server.before('sw.js', failingWrites(`await caches.has('e2e-fail-writes')`));
  const profile = await mkdtemp(path.join(tmpdir(), 'e2e-reset-'));
  const open = () => chromium.launchPersistentContext(profile, { baseURL: `http://127.0.0.1:${OWN_PORT}` });
  /** What an app holds that was used before the reset. */
  const old = `SELECT (SELECT count(*) FROM sqlite_master WHERE name = 'e2e_kept'),
    (SELECT count(*) FROM impresspress__files__buckets WHERE name LIKE 'e2e-%')`;
  let context = await open();
  try {
    const first = context.pages()[0];
    await boot(first);
    await plantWitness(first);
    await plantModelWeights(first);
    await stopWorkers(first);
    await onTheDatabase(first, A_ROW + EARLIER);

    await first.evaluate(() => caches.open('e2e-fail-writes').then(() => undefined));
    await first.reload({ waitUntil: 'commit' });
    await expectStopped(first, /a write failed/);
    await first.evaluate(() => caches.delete('e2e-fail-writes'));

    // Another tab is told of the same failure, and its restart helps. (Opened
    // only now: a worker that dies takes every open tab of the app along.)
    const second = await context.newPage();
    const lines = await recordShellStatus(second);
    await second.goto(LOGIN, { waitUntil: 'commit' });
    await expect
      .poll(() => lines.find((line) => line.endsWith(KEPT)) ?? null, { timeout: 60_000 })
      .toContain('a write failed');
    await served(second);
    await second.locator('input#email').fill('admin@example.com');
    await second.locator('input#password').fill('admin123');
    await second.getByRole('button', { name: /sign in/i }).click();
    await second.waitForURL(/\/b\/admin\//, { timeout: 30_000 });
    // It writes, all the time, and notes every answer.
    await second.evaluate(() => {
      const answers: number[] = ((window as any).__answers = []);
      const write = async () => {
        const answer = await fetch('/b/storage/api/buckets', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ name: `e2e-${answers.length}` }),
        }).catch(() => ({ status: 0 }));
        answers.push(answer.status);
        setTimeout(write, 20);
      };
      void write();
    });
    const answers = () => second.evaluate(() => (window as any).__answers as number[]);
    await expect.poll(async () => (await answers()).filter((s) => s === 200).length).toBeGreaterThan(3);
    expect(await stored(first), 'the other tab runs on the data there was').toContain(WITNESS);

    await resetStartsClean(first);
    // The other tab still shows its page. The app that answers it now knows
    // nobody, so it writes nothing more, and leads to the sign-in.
    await expect.poll(async () => (await answers()).at(-1)).toBe(401);
    await second.reload({ waitUntil: 'commit' });
    await second.waitForURL(/\/b\/auth\/login/, { timeout: 30_000 });
    await expect(second.locator('input#email')).toBeVisible();

    await context.close();
    context = await open();
    const again = context.pages()[0];
    await boot(again);
    expect(await stored(again)).not.toContain(WITNESS);
    await stopWorkers(again);
    expect(await onTheDatabase(again, old)).toEqual([[0, 0]]);
  } finally {
    await context.close();
    await rm(profile, { recursive: true, force: true });
    await server.close();
  }
});

// Its own host again, because the job's cannot be made slow: the worker's
// first act is to fetch the wasm module, and holding that answer is a start
// that has not finished — with the worker untouched.
const OWN_PORT = 8094;
const PKG = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../pkg');

/**
 * Bring a tab to the waiting screen with the app's data in place and its
 * worker ALIVE but unfinished — held at the fetch of its wasm module — and
 * run `body` there. With `secondTab`, the context has another tab, opened at the
 * same moment and at the same screen.
 */
async function withSlowStart(
  browser: Browser,
  body: (at: {
    page: Page;
    context: BrowserContext;
    server: GatedServer;
    statusLines: string[];
  }) => Promise<void>,
  secondTab = false,
) {
  const server = await serveGated(PKG, OWN_PORT);
  const context = await browser.newContext({ baseURL: `http://127.0.0.1:${OWN_PORT}` });
  try {
    const page = await context.newPage();
    await boot(page);
    await plantWitness(page);

    // A cold start behind the boot shell, as on a first visit to an origin
    // that has data: no registration, the data still there.
    await page.evaluate(async () => {
      for (const registration of await navigator.serviceWorker.getRegistrations()) {
        await registration.unregister();
      }
    });
    await stopWorkers(page);

    // The page's clock is the test's from here: the loader's 60 s timer fires
    // when the test says a minute has passed. Only the page's — the worker
    // and the host are real, and the start really is unfinished.
    await page.clock.install();
    const statusLines = await recordShellStatus(page);
    server.hold('.wasm');
    if (secondTab) await context.newPage();
    // Every tab has the shell of the host before one registers a worker.
    const releases = await Promise.all(context.pages().map(holdLoader));
    for (const tab of context.pages()) await tab.goto('/', { waitUntil: 'commit' });
    for (const release of releases) release();
    await expect.poll(() => server.held(), { timeout: 60_000 }).toBeGreaterThan(0);
    for (const tab of context.pages()) await expect(tab.locator('#status')).toHaveText(/^Loading /);

    // One minute: the shell says it is still waiting, and does nothing else.
    await page.clock.fastForward(60_000);
    await expect(page.locator('#status')).toHaveText(
      'The app has not answered for 60 seconds. Still waiting — it may only be slow…',
    );
    // Two: it asks.
    await page.clock.fastForward(60_000);
    await expect(page.locator('#impresspress-stopped-title')).toHaveText(
      /is taking a long time to start$/,
    );
    await expect(page.locator('#impresspress-stopped-cause')).toHaveText(
      'The app has not answered for 120 seconds.',
    );
    await body({ page, context, server, statusLines });
  } finally {
    await context.close();
    await server.close();
  }
}

// A page that waits while another tab resets the app: the worker it was waiting
// for is gone by then, and "Keep waiting" leads into the app all the same.
test('"Keep waiting" leads into the app after another tab has reset it', async ({ browser }) => {
  test.setTimeout(180_000);
  await withSlowStart(browser, async ({ page, context, server }) => {
    const other = context.pages()[1];
    const reset = other.getByRole('button', { name: 'Reset local data and reload' });
    await expect(reset).toBeVisible();
    await reset.click();
    server.release();
    await expect(other.locator('input#email')).toBeVisible({ timeout: 60_000 });
    expect(await stored(other)).not.toContain(WITNESS);

    await page.getByRole('button', { name: 'Keep waiting' }).click();
    // Within the ten seconds a page waits for a worker that does not take it.
    await expect(page.locator('input#email')).toBeVisible({ timeout: 8_000 });
  }, true);
});

// The replacement another tab has registered goes on installing, as the host does
// not finish its answer. "Restart it" here ends on buttons that work, each time.
// Once the host answers, both tabs go into the app on that one replacement.
test('"Restart it" while the replacement of another tab does not finish installing asks, and joins it', async ({ browser }) => {
  test.setTimeout(180_000);
  await withSlowStart(browser, async ({ page, context, server }) => {
    const replacement = () =>
      page.evaluate(async () => {
        const registration = await navigator.serviceWorker.getRegistration();
        return (registration?.installing ?? registration?.waiting ?? registration?.active)?.scriptURL;
      });
    const other = context.pages()[1];
    await other.getByRole('button', { name: 'Restart it' }).click();
    await expect.poll(() => server.held(), { timeout: 30_000 }).toBe(2);
    const registered = await replacement();
    expect(registered).toContain('?recovery=');

    const restart = page.getByRole('button', { name: 'Restart it' });
    for (let time = 0; time < 2; time += 1) {
      await restart.click();
      // The button has another label from the click until the page asks.
      await expect(restart).toBeEnabled({ timeout: 20_000 });
      await expect(page.getByText(/^The new version has not started yet/)).toBeVisible();
      await expect(page.getByRole('button', { name: 'Reset local data and reload' })).toBeEnabled();
    }

    server.release();
    for (const tab of [page, other]) await expect(tab.locator('input#email')).toBeVisible({ timeout: 60_000 });
    expect(await replacement()).toBe(registered);
    expect(await stored(page)).toContain(WITNESS);
  }, true);
});

test('a start that does not answer in time is waited for, and keeps the local data', async ({
  browser,
}) => {
  await withSlowStart(browser, async ({ page, server, statusLines }) => {
    const keepWaiting = page.getByRole('button', { name: 'Keep waiting' });
    await expect(keepWaiting).toBeVisible();
    await expect(page.getByRole('button', { name: 'Restart it' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Reset local data and reload' })).toBeVisible();

    // Nothing was restarted and nothing erased: the worker that is starting
    // is still the registered one, still waiting for its module, and the
    // data is where it was.
    expect(server.held()).toBe(1);
    expect(await page.evaluate(async () => (await navigator.serviceWorker.getRegistrations()).length)).toBe(1);
    expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));
    expect(statusLines.filter((line) => line.includes('runtime stopped'))).toEqual([]);

    // "Keep waiting" goes back to the page that says what is going on, with
    // nothing to press.
    await keepWaiting.click();
    await expect(page.locator('#status')).toBeVisible();
    await expect(page.locator('#status')).toHaveText(/^Loading /);
    await expect(page.getByRole('button')).toHaveCount(0);

    // The start finishes, and the same worker answers the probe: the app loads,
    // data intact.
    server.release();
    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
    expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));
  });
});

// "Reset" on the waiting screen is pressed while a worker is ALIVE. Erasing
// under it would not stick — a running worker writes its own copy back, or
// holds a file the erase then cannot remove — so the reset brings the
// replacement in first and erases after. What matters is the end: the data
// is really gone, and the app starts on a database of its own making.
test('a reset while the worker is still starting ends with the local data really gone', async ({
  browser,
}) => {
  await withSlowStart(browser, async ({ page, server }) => {
    await plantModelWeights(page);
    await page.getByRole('button', { name: 'Reset local data and reload' }).click();
    // The replacement is registered at once, and waits: a browser does not
    // activate a new version while the old one is still in the middle of
    // something — here, its start. Nothing has been erased under it.
    const versions = () =>
      page.evaluate(async () => {
        const registration = await navigator.serviceWorker.getRegistration();
        return {
          active: registration?.active?.scriptURL ?? null,
          coming: (registration?.waiting ?? registration?.installing)?.scriptURL ?? null,
        };
      });
    await expect.poll(async () => (await versions()).coming).toMatch(/\/sw\.js\?recovery=\d+$/);
    await page.waitForTimeout(1500);
    expect((await versions()).active).toMatch(/\/sw\.js$/);
    expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));

    // The old worker's start finishes; the replacement takes over; THEN the
    // data is erased, and the app starts on the replacement.
    server.release();

    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
    const after = await stored(page);
    expect(after).toContain(DATABASE);
    expect(after).not.toContain(WITNESS);
    // A reset erases the app's data and keeps the model weights, as the
    // stopped screen says.
    expect(await modelWeights(page), 'the model weights survived the reset').toEqual(
      MODEL_WEIGHTS.map(({ url }) => url),
    );
  });
});

/** Stop the registration's ACTIVE worker, and no other, as a browser stops an idle one. */
async function stopActiveWorker(page: Page) {
  const cdp = await page.context().newCDPSession(page);
  const versions = new Map<string, { versionId: string; status: string; runningStatus: string }>();
  cdp.on('ServiceWorker.workerVersionUpdated', (event: any) => {
    for (const version of event.versions) versions.set(version.versionId, version);
  });
  await cdp.send('ServiceWorker.enable');
  const active = () =>
    [...versions.values()].find((v) => v.status === 'activated' && v.runningStatus === 'running');
  await expect.poll(() => active() !== undefined).toBe(true);
  await cdp.send('ServiceWorker.stopWorker', { versionId: active()!.versionId });
  await expect.poll(() => [...versions.values()].some((v) => v.status === 'activated' && v.runningStatus === 'stopped')).toBe(true);
  await cdp.detach();
}

// A reset holds the erase lock while it waits for its replacement to
// activate, and the replacement waits for that lock before it loads the
// data. If the browser restarts the OLD worker for another tab's request in
// the meantime, that fresh instance must not wait for the lock too: the
// browser activates the replacement only once the old worker is between
// events, so the reset would wait for an activation its own lock prevents.
// The old worker, superseded, answers without loading anything; its event
// ends, the replacement activates, the reset erases, and both tabs end in the
// app.
test('a reset completes when the browser restarts the old worker for another tab meanwhile', async ({
  browser,
}) => {
  await withSlowStart(browser, async ({ page, context, server }) => {
    const versions = () =>
      page.evaluate(async () => {
        const registration = await navigator.serviceWorker.getRegistration();
        return {
          active: registration?.active?.scriptURL ?? null,
          coming: (registration?.waiting ?? registration?.installing)?.scriptURL ?? null,
        };
      });
    await page.getByRole('button', { name: 'Reset local data and reload' }).click();
    // The replacement is coming in, its runtime binary held by the host
    // like everything else that ends in `.wasm`; the reset holds the lock.
    await expect.poll(async () => (await versions()).coming).toMatch(/\/sw\.js\?recovery=\d+$/);
    // Held: the old worker's start, and the replacement's install.
    await expect.poll(() => server.held(), { timeout: 30_000 }).toBe(2);

    // The browser stops the old worker — only it: the replacement is still
    // installing — and another tab asks for a page: the old worker, still
    // the active one, starts again for it, and asks for its runtime (the
    // reset dropped the copy it kept).
    await stopActiveWorker(page);
    const other = await context.newPage();
    const otherOpened = other.goto('/b/auth/login', { waitUntil: 'commit' });
    // Its request reaches the host at once, not queued behind the install's
    // request for the same binary: Chromium's HTTP cache holds a second
    // request for a URL until the first has its headers, for up to 20 s,
    // and the worker fetches its runtime past that cache (`fetchRuntime` in
    // `sw.js.tmpl`).
    await expect.poll(() => server.held(), { timeout: 10_000 }).toBe(3);
    // The old worker gets its runtime first, and the replacement is still
    // installing. Superseded, with the reset's erase pending, the old worker
    // answers the other tab without loading anything — the other tab's
    // navigation commits, and the old worker's event is over.
    server.releaseNewest();
    await otherOpened;
    // Then the replacement's install finishes, with nothing in its way.
    // (Released together, the old worker's last event and the end of the
    // install can coincide, and Chromium has been seen to lose an
    // activation that way — see the stopped-worker case in
    // `sw-update.spec.ts`; that is not what this test is about.)
    server.release();

    // The reset completes: the replacement took over, the data is gone,
    // the app started on a database of its own making — in both tabs.
    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
    expect((await versions()).active).toMatch(/\/sw\.js\?recovery=\d+$/);
    const after = await stored(page);
    expect(after).toContain(DATABASE);
    expect(after).not.toContain(WITNESS);
    await served(other);
    await expect(other.locator('input#email')).toBeVisible({ timeout: 60_000 });
  });
});

// The same restart, earlier: the reset has taken the erase lock and is
// still checking for an update before it registers its replacement, so the
// old worker is the only version there is. It must not wait for the lock
// either — no worker does, inside an event — or the replacement registered
// a moment later could never activate past that event.
test('a reset completes when the old worker is restarted before the reset has registered its replacement', async ({
  browser,
}) => {
  await withSlowStart(browser, async ({ page, context, server }) => {
    // The reset's update check, between taking the erase lock and
    // registering its replacement, waits on the worker script.
    server.hold('sw.js');
    await page.getByRole('button', { name: 'Reset local data and reload' }).click();
    // Held: the old worker's start, and the reset's update check.
    await expect.poll(() => server.held(), { timeout: 30_000 }).toBe(2);

    await stopActiveWorker(page);
    const other = await context.newPage();
    // Answered, without loading anything: the app is being reset.
    await other.goto('/b/auth/login', { waitUntil: 'commit', timeout: 30_000 });
    server.release();

    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
    const after = await stored(page);
    expect(after).toContain(DATABASE);
    expect(after).not.toContain(WITNESS);
    await served(other);
    await expect(other.locator('input#email')).toBeVisible({ timeout: 60_000 });
  });
});

// The way out of the Chromium stall (see `sw-update.spec.ts`): the old
// worker's last event and the end of the replacement's install released at
// the same moment, which Chromium has been seen to lose the activation on.
// Whatever Chromium does, within moments the person is either in the app or
// told that the new version has not started, and "Restart it" from there
// ends in the app: it registers a replacement over the version that has not
// started (`notStarting` in `loader.js.tmpl`), rather than waiting for that
// version's lost activation again.
test('a reset whose replacement may not activate always leaves a way into the app', async ({ browser }) => {
  await withSlowStart(browser, async ({ page, context, server }) => {
    await page.getByRole('button', { name: 'Reset local data and reload' }).click();
    await expect.poll(() => server.held(), { timeout: 30_000 }).toBe(2);
    await stopActiveWorker(page);
    const other = await context.newPage();
    const otherOpened = other.goto('/b/auth/login', { waitUntil: 'commit' });
    // At once, as in the case above: the release comes well inside the
    // CONTROL_WAIT_MS the not-started screen waits after the reset, so
    // which of the two ends this test is the browser's doing, not the
    // clock's.
    await expect.poll(() => server.held(), { timeout: 5_000 }).toBe(3);
    server.release();
    await otherOpened;

    const inApp = () => /\/b\/auth\/login/.test(page.url());
    const notStarted = page.getByText(/^The new version has not started yet/);
    await expect
      .poll(async () => inApp() || (await notStarted.isVisible()), { timeout: 15_000 })
      .toBe(true);
    if (!inApp()) {
      await page.getByRole('button', { name: 'Restart it' }).click();
    }
    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
  });
});

// The way out, taken deterministically: the old worker is kept in the
// middle of an event (its start, held at the host), so the reset's
// replacement cannot activate. After the control wait the person is told
// the new version has not started; "Restart it" gives up the reset — and
// its erase — and once the old worker's event ends, the app is reached with
// the data as it was.
test('"Restart it" on a reset that cannot activate yet reaches the app, erasing nothing', async ({ browser }) => {
  await withSlowStart(browser, async ({ page, server }) => {
    await plantModelWeights(page);
    await page.getByRole('button', { name: 'Reset local data and reload' }).click();
    // Held: the old worker's start, and the replacement's install.
    await expect.poll(() => server.held(), { timeout: 30_000 }).toBe(2);

    await page.clock.fastForward(10_000);
    await expect(page.locator('#impresspress-stopped-cause')).toHaveText(
      'The new version has not started yet, after 10 seconds.',
    );
    await page.getByRole('button', { name: 'Restart it' }).click();
    server.release();

    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
    expect(await stored(page)).toEqual(expect.arrayContaining([DATABASE, WITNESS]));
    expect(await modelWeights(page), 'the model weights survived the restart').toEqual(
      MODEL_WEIGHTS.map(({ url }) => url),
    );
  });
});

// An erase the browser refuses — here because another tab has one of the
// files open — is not passed off as done: the screen says so, and the app
// is not entered until the person has chosen.
test('a reset whose erase cannot complete says so instead of starting the app', async ({
  browser,
}) => {
  await withSlowStart(browser, async ({ page, context, server }) => {
    // Another tab of the origin, holding the witness open for writing. (A
    // file the host serves itself, so it loads without the worker.)
    const other = await context.newPage();
    await other.goto('/manifest.json');
    await other.evaluate(async (name) => {
      const root = await navigator.storage.getDirectory();
      (window as any).__held = await (await root.getFileHandle(name)).createWritable();
    }, WITNESS);

    await page.getByRole('button', { name: 'Reset local data and reload' }).click();
    // (The replacement activates once the old worker's start has finished.)
    server.release();
    await expect(page.locator('#impresspress-stopped-title')).toHaveText(
      /local data could not be erased$/,
      { timeout: 60_000 },
    );
    await expect(page.locator('#impresspress-stopped-cause')).toHaveText(
      'The data stored locally in this browser could not be erased.',
    );
    expect(await stored(other)).toContain(WITNESS);
    expect(new URL(page.url()).pathname, 'the app was not entered').toBe('/');

    // The other tab lets go; trying again erases, and the app starts clean.
    await other.evaluate(() => (window as any).__held.abort());
    await page.getByRole('button', { name: 'Erase local data and try again' }).click();
    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
    expect(await stored(page)).not.toContain(WITNESS);
  });
});

// The database goes first, and the rest belongs to it: one that cannot be
// removed keeps everything, so "Continue without erasing" goes on with an app
// that is whole.
test('a reset that cannot remove the database removes nothing', async ({ browser }) => {
  await withSlowStart(browser, async ({ page, context, server }) => {
    const other = await context.newPage();
    await other.goto('/manifest.json');
    await other.evaluate(async (name) => {
      const root = await navigator.storage.getDirectory();
      (window as any).__held = await (await root.getFileHandle(name)).createWritable();
    }, DATABASE);
    // Without Chromium's own file for the write that is open.
    const kept = async () => (await stored(other)).filter((name) => !name.endsWith('.crswap'));
    const before = await kept();

    await page.getByRole('button', { name: 'Reset local data and reload' }).click();
    server.release();
    await expect(page.locator('#impresspress-stopped-title')).toHaveText(
      /local data could not be erased$/,
      { timeout: 60_000 },
    );
    expect(await kept()).toEqual(before);

    await other.evaluate(() => (window as any).__held.abort());
    await page.getByRole('button', { name: 'Continue without erasing' }).click();
    await page.waitForURL(/\/b\/auth\/login/, { timeout: 60_000 });
    await expect(page.locator('input#email')).toBeVisible();
    expect(await kept()).toEqual(before);
  });
});

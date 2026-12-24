import { test, expect, type BrowserContext } from '@playwright/test';
import { served } from './fixtures/stopped-runtime';

/**
 * The boot page in a browser that cannot start the app: one sentence about
 * what the person can do, and no worker.
 *
 * Each case takes something away from a browser that has it, in an init
 * script, so before `loader.js` runs. What is taken is what a browser somebody
 * may still use lacks, or what a window of it refuses. `impresspress-bundle`'s
 * `tests/sw/loader_preflight.test.mjs` drives the same questions through the
 * rendered loader against stubs; this is the shipped page in a real browser.
 *
 * The page's name is read from the page, and these cases need no storage, so
 * they run on any bundle and in any engine, Playwright's WebKit included, which
 * has no `navigator.storage`. The last two tests need the app itself to run.
 */

const CANNOT_START =
  'cannot start in this browser. Open this page in Chrome, Edge, Firefox or Safari itself, ' +
  'not inside another app and not in a private window.';
const NEEDS_NEWER =
  'needs a newer browser. On an iPhone or iPad, update to iOS 26 or newer. ' +
  'Anywhere else, update your browser.';
const NOT_IN_THIS_WINDOW =
  'keeps its data in your browser, and this window does not allow that. ' +
  'If this is a private window, open the page in a normal one.';

/** A browser built into another app, on an iPhone. */
function noServiceWorkers() {
  delete (Navigator.prototype as any).serviceWorker;
}

/** Safari before 26: files can be read, not written. */
function noWritableFiles() {
  if (typeof FileSystemFileHandle === 'undefined') return;
  delete (FileSystemFileHandle.prototype as any).createWritable;
}

/** Firefox before 147: `register()` does not read `type`. */
function noModuleWorkers() {
  const register = ServiceWorkerContainer.prototype.register;
  ServiceWorkerContainer.prototype.register = function (url, options) {
    return register.call(this, url, {
      scope: options?.scope,
      updateViaCache: options?.updateViaCache,
    });
  };
}

/** Chrome before 91: `register()` reads `type` and refuses a module. */
function refusedModuleWorkers() {
  const register = ServiceWorkerContainer.prototype.register;
  ServiceWorkerContainer.prototype.register = function (url, options) {
    if (options?.type !== 'module') return register.call(this, url, options);
    return Promise.reject(
      new DOMException(
        "type 'module' in RegistrationOptions is not implemented yet.",
        'NotSupportedError',
      ),
    );
  };
}

/** A private window of Firefox, or one where sites may not store anything. */
function refusedStorage() {
  const getDirectory = () =>
    Promise.reject(new DOMException('Security error when calling GetDirectory', 'SecurityError'));
  Object.defineProperty(Navigator.prototype, 'storage', {
    configurable: true,
    get: () => ({ getDirectory }),
  });
  if (typeof FileSystemFileHandle === 'undefined') {
    (window as any).FileSystemFileHandle = class {
      createWritable() {}
    };
  }
}

/**
 * What the origin has: the script of each registered worker, and the names in
 * its storage. Seen from a page of its own, which nothing was taken from and
 * which starts nothing: the list of files that every bundle has.
 */
async function left(context: BrowserContext) {
  const page = await context.newPage();
  try {
    await page.goto('/asset-manifest.json');
    return await page.evaluate(async () => {
      const registrations = await navigator.serviceWorker.getRegistrations();
      const files: string[] = [];
      const root = await navigator.storage?.getDirectory();
      if (root) for await (const [name] of (root as any).entries()) files.push(name);
      return {
        workers: registrations.map((r) => (r.installing || r.waiting || r.active)?.scriptURL),
        files: files.sort(),
      };
    });
  } finally {
    await page.close();
  }
}

for (const { browser, take, reads } of [
  { browser: 'a browser with no service workers', take: noServiceWorkers, reads: CANNOT_START },
  { browser: 'a browser that cannot write files', take: noWritableFiles, reads: NEEDS_NEWER },
  { browser: 'a browser whose service workers cannot be modules', take: noModuleWorkers, reads: NEEDS_NEWER },
  { browser: 'a browser that refuses a service worker over being a module', take: refusedModuleWorkers, reads: NEEDS_NEWER },
  { browser: 'a window that stores nothing', take: refusedStorage, reads: NOT_IN_THIS_WINDOW },
]) {
  test(`${browser} reads what to do, and no worker is registered`, async ({ page, context }) => {
    await page.addInitScript(take);
    await page.goto('/', { waitUntil: 'commit' });
    const name = await page.locator('h1 [data-app-title]').textContent();
    expect(name).toBeTruthy();
    await expect(page.locator('#status')).toHaveText(`${name} ${reads}`);

    expect(await left(context)).toEqual({ workers: [], files: [] });
    await expect(page.locator('#status')).toHaveText(`${name} ${reads}`);
  });
}

test('a storage call that fails, and is no refusal, goes on to the worker', async ({
  page,
  browserName,
}) => {
  test.skip(browserName === 'webkit', "the app needs storage, which Playwright's WebKit has not");

  // In the page only: what the worker makes of its own storage is up to the
  // worker, and here nothing is wrong with it, so the app starts.
  await page.addInitScript(() => {
    StorageManager.prototype.getDirectory = () =>
      Promise.reject(new DOMException('The operation failed for an unknown reason', 'UnknownError'));
  });
  await page.goto('/', { waitUntil: 'commit' });
  await served(page);
});

test('a window that stores nothing leaves an earlier visit its worker and its data', async ({
  page,
  context,
  browserName,
}) => {
  test.skip(browserName !== 'chromium', 'passing the worker by is asked of Chromium, over CDP');

  await page.goto('/', { waitUntil: 'commit' });
  await served(page);
  const before = await left(context);
  expect(before.workers).toEqual([expect.stringMatching(/\/sw\.js$/)]);
  expect(before.files).toContain('impresspress.db');

  // Where a person has switched off what a site may store, the browser does
  // not hand the visit to the worker either: the host answers it.
  const later = await context.newPage();
  await later.addInitScript(refusedStorage);
  const cdp = await context.newCDPSession(later);
  await cdp.send('Network.enable');
  await cdp.send('Network.setBypassServiceWorker', { bypass: true });
  await later.goto('/', { waitUntil: 'commit' });
  const name = await later.locator('h1 [data-app-title]').textContent();
  await expect(later.locator('#status')).toHaveText(`${name} ${NOT_IN_THIS_WINDOW}`);

  expect(await left(context)).toEqual(before);
  // And a window that allows it goes on with both.
  await page.reload({ waitUntil: 'commit' });
  await served(page);
});

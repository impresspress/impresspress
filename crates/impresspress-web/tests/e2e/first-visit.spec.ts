import { existsSync, readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { test, expect, type Page } from '@playwright/test';

/**
 * The boot page of `pkg/` while its worker installs, which here takes as long as
 * a test wants, and where the app cannot start.
 */

const PKG = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../pkg');
const NOTICE = 'Getting an example website ready.';

/** What the worker's install does: ends after `ms`, or fails. A test may change it. */
type Install = {
  ms?: number;
  fails?: boolean;
  version?: number;
  /** The worker of `pkg/` itself, its files compressed; the runtime stops half-way until this resolves. */
  rest?: Promise<void>;
};
const STALLS: Install = { ms: 600_000 };

async function visit(install: Install, body: (origin: string) => Promise<void>) {
  const server = createServer(async (request, response) => {
    const { pathname } = new URL(request.url!, 'http://x');
    const file = path.join(PKG, pathname);
    if (install.rest && /\.(js|wasm)$/.test(pathname) && existsSync(file)) {
      const packed = gzipSync(readFileSync(file));
      const half = /_bg-\w+\.wasm$/.test(pathname) ? packed.length / 2 : 0;
      response.setHeader('content-type', pathname.endsWith('.js') ? 'text/javascript' : 'application/wasm');
      response.setHeader('content-encoding', 'gzip');
      if (half) {
        response.write(packed.subarray(0, half));
        await install.rest;
      }
      response.end(packed.subarray(half));
    } else if (pathname === '/sw.js') {
      response.setHeader('content-type', 'text/javascript');
      response.end(`// ${install.version ?? 1}
        addEventListener('install', (event) => {
          skipWaiting();
          event.waitUntil(new Promise((done, fail) => setTimeout(${install.fails ? 'fail' : 'done'}, ${install.ms ?? 0})));
        });
        addEventListener('activate', (event) => event.waitUntil(clients.claim()));
        addEventListener('message', (event) => {
          if (event.data.type === 'impresspress-claim') event.waitUntil(clients.claim());
        });
        // The host's page, until that page has asked for the app.
        let asked = false;
        addEventListener('fetch', (event) => {
          if (event.request.destination === '' && event.request.mode !== 'navigate') asked = true;
          else if (event.request.mode !== 'navigate') return;
          if (asked) event.respondWith(new Response('The app.', { headers: { 'content-type': 'text/html' } }));
        });`);
    } else if (pathname === '/plain') {
      response.setHeader('content-type', 'text/html');
      response.end('nothing');
    } else if (pathname === '/loader.js') {
      response.setHeader('content-type', 'text/javascript');
      response.end(readFileSync(path.join(PKG, 'loader.js')));
    } else {
      response.setHeader('content-type', 'text/html');
      response.end(
        readFileSync(path.join(PKG, 'index.html'), 'utf8').replace('</h1>', `</h1><p>${NOTICE}</p>`),
      );
    }
  });
  await new Promise<void>((ready) => server.listen(0, '127.0.0.1', () => ready()));
  try {
    await body(`http://127.0.0.1:${(server.address() as AddressInfo).port}/`);
  } finally {
    server.closeAllConnections();
    server.close();
  }
}

/** What the page needs and the WebKit that Playwright brings may lack. */
async function hasWhatTheAppNeeds(page: Page) {
  await page.addInitScript(() => {
    if ('storage' in navigator) return;
    Object.defineProperty(navigator, 'storage', { value: { getDirectory: async () => ({}) } });
    Object.assign(window, { FileSystemFileHandle: class { createWritable() {} } });
  });
}

const animations = (page: Page) => page.evaluate(() => document.getAnimations().length);

test('a long first download says how much it is, and offers nothing to restart or reset', async ({ page }) => {
  await hasWhatTheAppNeeds(page);
  await visit(STALLS, async (url) => {
    await page.goto(url);
    const status = page.locator('#status');
    await expect(status).toHaveText('Downloading the app…');
    expect(await animations(page)).toBe(1);
    await expect(status).toHaveText(/^Still downloading: about \d+ MB the first time/, { timeout: 8_000 });
    await expect(page.locator('.loader')).toHaveAttribute('aria-live', 'polite');
    await expect(page.getByRole('button')).toHaveCount(0);
  });
});

test('a replacement that is still downloading is waited for without a question', async ({ page }) => {
  await hasWhatTheAppNeeds(page);
  await visit(STALLS, async (url) => {
    await page.addInitScript(() => {
      const left = { cause: 'stopped', stage: 'load', id: 'one', runtime: '/old.wasm', at: Date.now() };
      sessionStorage.setItem('__impresspress_sw_recover', JSON.stringify(left));
    });
    await page.goto(url);
    await expect(page.locator('#status')).toHaveText(/restarting it/);
    await page.waitForTimeout(12_000);
    await expect(page.locator('#status')).toHaveText(/^Still downloading: about/);
    await expect(page.getByRole('button')).toHaveCount(0);
  });
});

test('a first download that stalls ends in the question, and "Keep waiting" goes back to the wait', async ({ page }) => {
  await hasWhatTheAppNeeds(page);
  await page.clock.install();
  await visit(STALLS, async (url) => {
    await page.goto(url);
    const status = page.locator('#status');
    await expect(status).toHaveText('Downloading the app…');
    // The worker is on its way in: the page's wait for it has begun.
    await expect.poll(() => page.evaluate(async () => !!(await navigator.serviceWorker.getRegistration())?.installing)).toBe(true);
    await page.clock.runFor(80_000);
    await expect(status).toHaveText(/^Still downloading/);
    await page.clock.runFor(11_000);
    await expect(page.getByText(/^The new version has not started yet, after 90 seconds/)).toBeVisible();
    await expect(page.getByText(/only once the browser has finished this download/)).toBeVisible();
    await expect(page.getByRole('button', { name: 'Restart it' })).toBeVisible();
    await page.getByRole('button', { name: 'Keep waiting' }).click();
    await expect(status).toHaveText(/^Still downloading/);
    expect(await animations(page)).toBe(1);
    await page.clock.runFor(11_000);
    await page.getByRole('button', { name: 'Restart it' }).click();
    await expect(status).toHaveText('Waiting for the browser to finish this download…');
    expect(await animations(page)).toBe(1);
  });
});

test('a reload and a second tab during the first download say the same', async ({ page, context }) => {
  await visit(STALLS, async (url) => {
    const second = await context.newPage();
    for (const [tab, open] of [[page, 'goto'], [page, 'reload'], [second, 'goto']] as const) {
      if (open === 'goto') await hasWhatTheAppNeeds(tab);
      await (open === 'goto' ? tab.goto(url) : tab.reload());
      await expect(tab.locator('#status')).toHaveText('Downloading the app…');
      await expect(tab.locator('#status')).toHaveText(/ MB the first time\.$/, { timeout: 8_000 });
    }
  });
});

test('a new version that downloads is not called the first time', async ({ page }) => {
  await hasWhatTheAppNeeds(page);
  const install: Install = {};
  await visit(install, async (url) => {
    await page.goto(`${url}plain`);
    await page.evaluate(async () => {
      await navigator.serviceWorker.register('/sw.js', { type: 'module', updateViaCache: 'none' });
      await navigator.serviceWorker.ready;
    });
    Object.assign(install, STALLS, { version: 2 });
    await page.goto(url);
    await expect(page.locator('#status')).toHaveText('Starting the app…');
    await expect(page.locator('#status')).toHaveText(/^Downloading the new version: about \d+ MB\.$/, { timeout: 8_000 });
  });
});

test('the bar says how much of the download is here, stands still with it, and is there after a reload', async ({ page, context }) => {
  let goOn = () => {};
  const rest = new Promise<void>((resolve) => (goOn = resolve));
  await visit({ rest }, async (url) => {
    const second = await context.newPage();
    const bar = (tab: Page) => tab.getByRole('progressbar', { name: 'Download' });
    const value = (tab: Page) => bar(tab).evaluate((element: HTMLProgressElement) => element.value);
    await hasWhatTheAppNeeds(page);
    // How often this page asks.
    await page.addInitScript(() => {
      const { postMessage } = ServiceWorker.prototype;
      ServiceWorker.prototype.postMessage = function (message: any, ...rest: any[]) {
        if (message.type === 'impresspress-download') (window as any).__asked = ((window as any).__asked ?? 0) + 1;
        return (postMessage as any).call(this, message, ...rest);
      };
    });
    await page.goto(url);
    await expect(bar(page)).toBeVisible();
    await expect.poll(() => value(page)).toBeGreaterThan(10);
    await page.waitForTimeout(1_500);
    const stopped = await value(page);
    expect(stopped).toBeLessThan(90);
    // While nothing comes, one question stays open and no other is asked.
    const asked = () => page.evaluate(() => (window as any).__asked as number);
    const before = await asked();
    await page.waitForTimeout(1_500);
    expect(await value(page)).toBe(stopped);
    expect(await asked()).toBe(before);
    expect(await animations(page)).toBe(0);
    await page.reload();
    await expect.poll(() => value(page)).toBe(stopped);
    await hasWhatTheAppNeeds(second);
    await second.goto(url);
    await expect.poll(() => value(second)).toBe(stopped);
    // The bar is no news for a screen reader each time; the sentence is.
    await expect(bar(page)).toHaveAttribute('aria-live', 'off');
    await expect(page.locator('#status')).toHaveText(/^Still downloading: about/, { timeout: 8_000 });
    // With the download over the bar goes, on the page that waits for the app.
    await page.evaluate(() => {
      const element = document.getElementById('download')!;
      new MutationObserver(() => sessionStorage.setItem('bar', String(element.hidden))).observe(element, {
        attributeFilter: ['hidden'],
      });
    });
    goOn();
    await expect.poll(() => page.evaluate(() => sessionStorage.getItem('bar')).catch(() => null)).toBe('true');
  });
});

test('a new version that another tab cannot install leaves the one in place to start', async ({ page, context }) => {
  await hasWhatTheAppNeeds(page);
  const install: Install = {};
  await visit(install, async (url) => {
    const other = await context.newPage();
    await other.goto(`${url}plain`);
    await other.evaluate(async () => {
      await navigator.serviceWorker.register('/sw.js', { type: 'module', updateViaCache: 'none' });
      await navigator.serviceWorker.ready;
    });
    Object.assign(install, { version: 2, ms: 3_000, fails: true });
    await other.evaluate(async () => {
      const registration = await navigator.serviceWorker.getRegistration();
      void registration!.update().catch(() => {});
      while (!registration!.installing) await new Promise((next) => setTimeout(next, 20));
    });
    await page.goto(url);
    await expect(page.locator('#status')).toHaveText('Starting the app…');
    await expect(page.getByText('The app.')).toBeVisible({ timeout: 10_000 });
  });
});

test('after "Try again" the page shows the wait again', async ({ page }) => {
  await hasWhatTheAppNeeds(page);
  const install: Install = { fails: true };
  await visit(install, async (url) => {
    await page.goto(url);
    const retry = page.getByRole('button', { name: 'Try again' });
    await expect(retry).toBeVisible();
    Object.assign(install, STALLS, { fails: false });
    await retry.click();
    await expect(page.locator('#status')).toHaveText(/^Still downloading: about/, { timeout: 8_000 });
    expect(await animations(page)).toBe(1);
    await expect(page.getByRole('button')).toHaveCount(0);
  });
});

test('nothing moves for somebody who asked for that', async ({ page }) => {
  await hasWhatTheAppNeeds(page);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await visit(STALLS, async (url) => {
    await page.goto(url);
    await expect(page.locator('#status')).toHaveText('Downloading the app…');
    expect(await animations(page)).toBe(0);
  });
});

for (const copies of [true, false]) {
  test(`where the app cannot start, the page says why, and the address ${copies ? 'can be copied' : 'is there to read'}`, async ({ page }) => {
    await page.addInitScript((works) => {
      delete (Navigator.prototype as { serviceWorker?: unknown }).serviceWorker;
      navigator.clipboard.writeText = async (text) => {
        if (!works) throw new DOMException('', 'NotAllowedError');
        (window as { copied?: string }).copied = text;
      };
    }, copies);
    await visit({}, async (origin) => {
      const url = `${origin}a/page?next=${'1'.repeat(80)}#part`;
      await page.goto(url);
      const status = page.locator('#status');
      await expect(status).toHaveText(/cannot start in this browser/);
      expect(await status.evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(20);
      await expect(page.getByText(NOTICE)).toBeHidden();
      expect(await animations(page)).toBe(0);
      const copy = page.getByRole('button', { name: 'Copy the address' });
      expect((await copy.boundingBox())!.height).toBeGreaterThanOrEqual(44);
      await copy.click();
      if (copies) {
        await expect(page.getByRole('button')).toHaveText('Copied.');
        expect(await page.evaluate(() => (window as { copied?: string }).copied)).toBe(url);
      } else {
        await expect(page.locator('.loader')).toContainText(`The address is ${url}`);
        // On a small phone, with text twice as large: nothing is cut off.
        await page.setViewportSize({ width: 320, height: 700 });
        await page.addStyleTag({ content: 'html { font-size: 200%; }' });
        expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
        expect((await status.boundingBox())!.x).toBeGreaterThanOrEqual(0);
      }
    });
  });
}

test('without a clipboard there is no button', async ({ page }) => {
  await page.addInitScript(() => {
    delete (Navigator.prototype as { serviceWorker?: unknown }).serviceWorker;
    delete (Navigator.prototype as { clipboard?: unknown }).clipboard;
  });
  await visit({}, async (url) => {
    await page.goto(url);
    await expect(page.locator('#status')).toHaveText(/cannot start in this browser/);
    await expect(page.getByRole('button')).toHaveCount(0);
  });
});

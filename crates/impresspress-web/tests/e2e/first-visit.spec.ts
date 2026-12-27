import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test, expect, type Page } from '@playwright/test';

/**
 * The boot page of `pkg/` while its worker installs, which here takes as long as
 * a test wants, and where the app cannot start.
 */

const PKG = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../pkg');
const NOTICE = 'Getting an example website ready.';

async function visit(installMs: number, body: (origin: string) => Promise<void>) {
  const server = createServer((request, response) => {
    const { pathname } = new URL(request.url!, 'http://x');
    if (pathname === '/sw.js') {
      response.setHeader('content-type', 'text/javascript');
      response.end(`addEventListener('install', (event) => {
        skipWaiting();
        event.waitUntil(new Promise((done) => setTimeout(done, ${installMs})));
      });`);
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
  await visit(60_000, async (url) => {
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
  await visit(60_000, async (url) => {
    await page.addInitScript(() => {
      const left = { cause: 'stopped', stage: 'load', id: 'one', runtime: '/old.wasm', at: Date.now() };
      sessionStorage.setItem('__impresspress_sw_recover', JSON.stringify(left));
    });
    await page.goto(url);
    await expect(page.locator('#status')).toHaveText(/restarting it/);
    await page.waitForTimeout(12_000);
    await expect(page.locator('#status')).toHaveText(/restarting it/);
    await expect(page.getByRole('button')).toHaveCount(0);
  });
});

test('nothing moves for somebody who asked for that', async ({ page }) => {
  await hasWhatTheAppNeeds(page);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await visit(60_000, async (url) => {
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
    await visit(0, async (origin) => {
      const url = `${origin}a/page?next=1#part`;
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
        await expect(page.getByRole('button')).toHaveText('Copied. Paste it into the other browser.');
        expect(await page.evaluate(() => (window as { copied?: string }).copied)).toBe(url);
      } else {
        await expect(page.locator('.loader')).toContainText(`The address is ${url}`);
      }
    });
  });
}

test('without a clipboard there is no button', async ({ page }) => {
  await page.addInitScript(() => {
    delete (Navigator.prototype as { serviceWorker?: unknown }).serviceWorker;
    delete (Navigator.prototype as { clipboard?: unknown }).clipboard;
  });
  await visit(0, async (url) => {
    await page.goto(url);
    await expect(page.locator('#status')).toHaveText(/cannot start in this browser/);
    await expect(page.getByRole('button')).toHaveCount(0);
  });
});

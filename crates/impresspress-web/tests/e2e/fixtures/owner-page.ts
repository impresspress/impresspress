import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import AxeBuilder from '@axe-core/playwright';
import { test as base, expect, type Page } from '@playwright/test';
import { handOverServer, type HandedOver } from './hand-over';
import { LiveSite, oneTimeCode } from './live-site';

/** The page of a site's owner, `/b/site`, for the specs that work with it. */

export { expect };

const KEY = /^site_[0-9a-hjkmnp-tv-z]{32}$/;

/** A test of a site that is not started yet, and gone after it. */
export const test = base.extend<{ site: LiveSite }>({
  site: async ({}, use) => {
    const site = new LiveSite();
    await use(site);
    await site.remove();
  },
});

export const heading = (page: Page) => page.getByRole('heading', { level: 1 });
export const status = (page: Page) => page.getByRole('status');
export const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });

/** Save the key that the page shows, as `Copy` and a password manager would. */
export async function saveKey(page: Page, label = 'The key') {
  const field = page.getByLabel(label, { exact: true });
  await expect(field).toHaveValue(KEY);
  const key = await field.inputValue();
  await page.getByLabel('I have saved the key').check();
  return key;
}

/** Start the site and make its key, by the link with the code. */
export async function makeKey(page: Page, site: LiveSite, settings?: Record<string, string>) {
  const { code, fingerprint } = oneTimeCode();
  await site.start(fingerprint, settings);
  const key = await openLink(page, `${site.address}/b/site#${code}`);
  return { code, fingerprint, key };
}

/** Open the link with the code, and save the key that it gives. */
export async function openLink(page: Page, link: string) {
  await page.goto(link);
  await expect(heading(page)).toHaveText('Save the key to your site');
  const key = await saveKey(page);
  await button(page, 'Open my site').click();
  await expect(heading(page)).toHaveText('Your site');
  return key;
}

export async function signIn(page: Page, key: string) {
  await page.getByLabel('Your key').fill(key);
  await button(page, 'Open my site').click();
}

/**
 * What holds for each state of the page: it fits a screen of 320 px, a thumb
 * hits its buttons, a phone does not zoom into its fields, and a screen reader
 * finds its way.
 */
export async function isFitForAPhone(page: Page) {
  const size = page.viewportSize();
  await page.setViewportSize({ width: 320, height: 640 });
  const widest = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(widest).toBeLessThanOrEqual(320);
  const small = await page.evaluate(() => {
    const has = (it: Element) => it.textContent?.trim() || it.id;
    const low = [
      ...document.querySelectorAll(
        'main button, main a, main summary, main select, main input:not([type=checkbox])',
      ),
    ]
      .filter((it) => it.checkVisibility() && it.getBoundingClientRect().height < 44)
      .map(has);
    const zoomed = [...document.querySelectorAll('main input, main select')]
      .filter(
        (it) =>
          parseFloat(getComputedStyle(it).fontSize) < 16 &&
          (it as HTMLInputElement).type !== 'checkbox',
      )
      .map(has);
    return { low, zoomed };
  });
  expect(small).toEqual({ low: [], zoomed: [] });
  // What is in a frame is the owner's.
  const { violations } = await new AxeBuilder({ page }).exclude('iframe').analyze();
  expect(violations.map((it) => `${it.id}: ${it.nodes.map((node) => node.html)}`)).toEqual([]);
  if (size) await page.setViewportSize(size);
}

// ---------------------------------------------------------------------------
// Pages that a sandbox's tab hands over
// ---------------------------------------------------------------------------

/** The same, with a sandbox that can open the site in a tab. */
export const testWithSandbox = test.extend<{ sandbox: string }>({
  sandbox: async ({}, use) => {
    const server = await handOverServer();
    await use(server.address);
    await server.close();
  },
});

type Heard = { type: string; protocol: number; version?: number; published_at?: string };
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

/** Start a site that takes pages from `sandbox`, and make its key. */
export function siteFor(
  page: Page,
  site: LiveSite,
  sandbox: string,
  more: Record<string, string> = {},
) {
  return makeKey(page, site, { IMPRESSPRESS__SITE__SANDBOX_ADDRESSES: sandbox, ...more });
}

/** Make this tab the sandbox, with `files` made from the version `base`. */
export async function openSandbox(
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
export async function putOnline(page: Page) {
  const tab = page.waitForEvent('popup');
  await button(page, 'Put it online').click();
  return tab;
}

/** Hand over other files to the tab that is open. */
export async function send(sandbox: Page, base: number | null, files: HandedOver[]) {
  await sandbox.evaluate(
    ([base, files]) => {
      window.sandbox.hold(base, files);
      window.sandbox.send();
    },
    [base, files] as const,
  );
}

/** Publish what is shown, as the version `number`. */
export async function publish(tab: Page, number: number) {
  await expect(heading(tab)).toHaveText('New pages for your site');
  await button(tab, 'Publish').click();
  await expect(status(tab)).toHaveText(`Published. This is version ${number}.`);
  await expect(heading(tab)).toHaveText('Your site');
}

// ---------------------------------------------------------------------------
// A site that is taken along
// ---------------------------------------------------------------------------

/** A second site, and a folder for zips. */
export const testWithTwoSites = test.extend<{ other: LiveSite; folder: string }>({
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

/** Choose the zip at `path`, from the page "Your site". */
export async function openZip(page: Page, path: string) {
  await button(page, 'Open a zip').click();
  await expect(heading(page)).toHaveText('Open a zip');
  await page.getByLabel('The zip').setInputFiles(path);
}

/** Download the site into `folder`. The page ends at "Your site". */
export async function download(page: Page, folder: string, withMessages: boolean) {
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
export async function back(page: Page) {
  await button(page, 'Back to your site').click();
  await expect(heading(page)).toHaveText('Your site');
}

/** Say yes to pages that did not start from what is online. */
export async function replaceWholeSite(page: Page) {
  await expect(button(page, 'Publish')).toBeDisabled();
  await page.getByLabel('Replace the whole site').check();
}

/** Send a message with the contact form of the example, as a visitor. */
export async function write(page: Page, site: LiveSite, message: string) {
  await page.goto(`${site.address}/contact.html`);
  await page.getByLabel('Your name').fill('Ada Baker');
  await page.getByLabel('Your e-mail address').fill('ada@example.com');
  await page.getByLabel('Your message').fill(message);
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect(page.locator('impresspress-contact-form').getByRole('status')).toContainText(
    'Thank you. Your message was sent.',
  );
}

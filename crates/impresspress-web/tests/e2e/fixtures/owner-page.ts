import AxeBuilder from '@axe-core/playwright';
import { test as base, expect, type Page } from '@playwright/test';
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
  await page.goto(`${site.address}/b/site#${code}`);
  await expect(heading(page)).toHaveText('Save the key to your site');
  const key = await saveKey(page);
  await button(page, 'Open my site').click();
  await expect(heading(page)).toHaveText('Your site');
  return { code, fingerprint, key };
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
        'main button, main a, main summary, main input:not([type=checkbox])',
      ),
    ]
      .filter((it) => it.checkVisibility() && it.getBoundingClientRect().height < 44)
      .map(has);
    const zoomed = [...document.querySelectorAll('main input')]
      .filter(
        (it) =>
          parseFloat(getComputedStyle(it).fontSize) < 16 &&
          (it as HTMLInputElement).type !== 'checkbox',
      )
      .map(has);
    return { low, zoomed };
  });
  expect(small).toEqual({ low: [], zoomed: [] });
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations.map((it) => `${it.id}: ${it.nodes.map((node) => node.html)}`)).toEqual([]);
  if (size) await page.setViewportSize(size);
}

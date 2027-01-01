import { expect, type Page } from '@playwright/test';
import { bootServiceWorker, runFromConsole } from './dev-sandbox';
import type { LiveSite } from './live-site';
import { button } from './owner-page';

/**
 * The sandbox of pages (`examples/pages-sandbox/build.sh`) as somebody who builds
 * a site there uses it. What the specs press and read there is named here, once.
 */

/** Go to the workspace the way the bar's link does, and wait for its tools. */
export async function enter(page: Page) {
  await page.goto('/b/dev/enter', { waitUntil: 'commit' });
  await isEntered(page);
}

async function isEntered(page: Page) {
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
  await expect(page.locator('#dev-console-run')).toBeEnabled({ timeout: 60_000 });
}

/** Run a tool in the Tool console that has to succeed. */
export async function run(page: Page, tool: string, args: Record<string, unknown>) {
  const { isError, result } = await runFromConsole(page, tool, args);
  expect(isError, JSON.stringify(result)).toBe(false);
  return result;
}

/** Look at the site, and press "Change this site" in the bar below it. */
export async function changeThisSite(page: Page) {
  await page.goto('/');
  await page.getByRole('link', { name: 'Change this site', exact: true }).click();
  await isEntered(page);
}

/** Look at the site, and press "Put it online" in the bar below it. */
export async function goToPutOnline(page: Page) {
  await page.goto('/');
  await page.getByRole('link', { name: 'Put it online', exact: true }).click();
  await isAtPutOnline(page);
}

/** The sandbox with the example site, at "Put it online". */
export async function openPutOnline(page: Page) {
  await bootServiceWorker(page);
  await page.goto('/b/dev/enter?to=online', { waitUntil: 'commit' });
  await isAtPutOnline(page);
}

const isAtPutOnline = (page: Page) =>
  page.waitForURL((url) => url.pathname === '/b/dev/online', { timeout: 60_000 });

/** Choose `zip` on the page that opens one, and wait for the question. */
export async function chooseZip(page: Page, zip: string) {
  // Nothing has the focus in Firefox in a tab behind another.
  await page.bringToFront();
  await page.getByLabel('The zip of the site').setInputFiles(zip);
  await expect(page.getByRole('heading', { name: 'Replace the site that is here?' })).toBeFocused();
}

/** Say yes to the zip that is chosen. */
export async function replaceTheSite(page: Page) {
  await button(page, 'Replace it').click();
  await expect(page.getByRole('heading', { name: 'Your site is here.' })).toBeFocused();
}

export const addressOfSite = (page: Page) => page.getByLabel('The address of your site');

/** Press the button that names the site. */
export const pressPutOnline = (page: Page, site: LiveSite) =>
  button(page, `Put it online at localhost:${site.port}`).click();

/** Type where the site is, and press the button, which opens it in a tab. */
export async function handOver(page: Page, site: LiveSite) {
  await addressOfSite(page).fill(site.address);
  const tab = page.waitForEvent('popup');
  await pressPutOnline(page, site);
  return tab;
}

/** Press the button that publishes what was changed since the last time. */
export const pressPublishTheChange = (page: Page, site: LiveSite) =>
  button(page, `Publish the change at localhost:${site.port}`).click();

/**
 * Press "Change this site" on the page of the site's owner. That opens the
 * workspace in a tab, which has to fetch itself first in a browser that never had
 * it. This returns once it asks about the site at `host`.
 */
export async function pressChangeThisSite(owner: Page, host: string) {
  const opens = owner.waitForEvent('popup');
  await button(owner, 'Change this site').click();
  const page = await opens;
  await asksAbout(page, host);
  return page;
}

/** The question whether the site at `host` is to be changed here. */
export const question = (page: Page, host: string) =>
  page.getByRole('region', { name: `Change ${host} here?` });

export const asksAbout = (page: Page, host: string) =>
  expect(question(page, host)).toBeVisible({ timeout: 120_000 });

/** Say yes to the site at `host`, which is changed here from then on. */
export async function takeTheSite(page: Page, host: string) {
  // Nothing has the focus in Firefox in a tab behind another.
  await page.bringToFront();
  await button(page, `Change ${host} here`).click();
  await expect(page.getByRole('heading', { name: 'Your site is here.' })).toBeFocused();
}

/** What the page says of the site that the pages go to. */
export const says = (page: Page) => page.locator('#online-says');

export const ARRIVED = /^The pages have arrived\. Look at them there and press Publish\./;
export const isOnline = (site: LiveSite) =>
  `Your site is online at localhost:${site.port}. Only this computer can open that address.`;

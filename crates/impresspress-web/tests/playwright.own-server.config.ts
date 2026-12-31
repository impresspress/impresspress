import { devices } from '@playwright/test';
import baseConfig from './playwright.config.ts';

/**
 * A site on its whole way, from the browser workspace to a server of its owner:
 * the bundle that `playwright.pages.config.ts` tests, on `TEST_PORT`, and the
 * program that `IMPRESSPRESS` names, as `playwright.site.config.ts` says.
 *
 * There is no WebKit here: the workspace cannot start in Playwright's, as the
 * first of these says. The site's half runs in it with the second.
 */

const SLEEPS = /sleeps for two minutes/;

export default {
  ...baseConfig,
  testMatch: /own-server\.spec\.ts$/,
  // On a computer that is busy each of the many steps can take its time.
  expect: { timeout: 30_000 },
  use: { ...baseConfig.use, actionTimeout: 30_000 },
  projects: [
    { name: 'desktop-chrome', grepInvert: SLEEPS, use: { ...devices['Desktop Chrome'] } },
    { name: 'pixel', grepInvert: SLEEPS, use: { ...devices['Pixel 7'] } },
    // The suite's launch options are Chromium's flags.
    {
      name: 'firefox',
      grepInvert: SLEEPS,
      use: { ...devices['Desktop Firefox'], launchOptions: {} },
    },
    // Each site has a process of its own here, as in Chrome on a desk. Playwright
    // turns that off, and then a tab that sleeps holds the one it opened, too.
    // Only here: with it, a click in a tab behind another can miss a phone's page.
    {
      name: 'asleep',
      grep: SLEEPS,
      use: { ...devices['Desktop Chrome'], launchOptions: { args: ['--site-per-process'] } },
    },
  ],
};

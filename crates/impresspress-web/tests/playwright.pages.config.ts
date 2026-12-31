import { devices } from '@playwright/test';
import baseConfig from './playwright.config.ts';

/**
 * The sandbox with an example site of plain pages
 * (`examples/pages-sandbox/build.sh`), served on `TEST_PORT` by a plain static
 * host, at the size of a desk and of a phone.
 *
 * Playwright's WebKit has no `navigator.storage` in a context of a test, so the
 * app cannot start there. Its two projects run what needs no running app: what
 * the boot page says before the app is there, and the contact form.
 *
 * `pages-handover.spec.ts` starts the program that `IMPRESSPRESS` names, as
 * `playwright.site.config.ts` says.
 */
const WITHOUT_THE_APP = [/boot-preflight\.spec\.ts$/, /pages-form\.spec\.ts$/, /pages-start\.spec\.ts$/];
const ALL = [...WITHOUT_THE_APP, /pages-(handover|sandbox)\.spec\.ts$/];

export default {
  ...baseConfig,
  // A first visit has minutes; a click or a field that is not there has not.
  use: { ...baseConfig.use, actionTimeout: 30_000 },
  projects: [
    { name: 'desktop-chrome', testMatch: ALL, use: { ...devices['Desktop Chrome'] } },
    { name: 'pixel', testMatch: ALL, use: { ...devices['Pixel 7'] } },
    // The suite's launch options are Chromium's flags.
    {
      name: 'webkit',
      testMatch: WITHOUT_THE_APP,
      use: { ...devices['Desktop Safari'], launchOptions: {} },
    },
    {
      name: 'iphone',
      testMatch: WITHOUT_THE_APP,
      use: { ...devices['iPhone 15'], launchOptions: {} },
    },
  ],
};

import { devices } from '@playwright/test';
import baseConfig from './playwright.config.ts';

/**
 * A site that its owner publishes, at the size of a desk and of a phone. Each
 * test starts sites of its own (`fixtures/live-site.ts`) with the program that
 * `IMPRESSPRESS` names. The default is the one that `just build-debug` builds,
 * `target/debug/impresspress`.
 */
export default {
  ...baseConfig,
  testMatch: /site-(key|messages|move|preview|publish)\.spec\.ts$/,
  // A site writes each message of a zip by itself, which takes its time on a busy disk.
  expect: { timeout: 30_000 },
  use: { ...baseConfig.use, actionTimeout: 15_000 },
  projects: [
    { name: 'desktop-chrome', use: { ...devices['Desktop Chrome'] } },
    { name: 'pixel', use: { ...devices['Pixel 7'] } },
    // The suite's launch options are Chromium's flags.
    { name: 'firefox', use: { ...devices['Desktop Firefox'], launchOptions: {} } },
    { name: 'webkit', use: { ...devices['Desktop Safari'], launchOptions: {} } },
    { name: 'iphone', use: { ...devices['iPhone 15'], launchOptions: {} } },
  ],
};

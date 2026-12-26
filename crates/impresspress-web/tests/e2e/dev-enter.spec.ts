import { test, expect, type Page } from '@playwright/test';
import {
  ADMIN_EMAIL,
  ADMIN_PASSWORD,
  bootServiceWorker,
  enterFromWelcome,
  publishedPageTools,
  runFromConsole,
} from './fixtures/dev-sandbox';

/**
 * The sandbox for an agent that can only drive the page: one-click entry, and
 * the Tool console.
 *
 * Both exist because of one visitor's agent — a cloud browser with no WebMCP —
 * that could not get past the login form and, had it done so, would have found
 * no tools. The suite runs Chromium with WebMCP on
 * (`--enable-features=WebMCPTesting`), so this file pins the browser it is
 * about: every test here launches Chromium with `--disable-features=WebMCP`
 * (the `test.use` below), and `navigator.modelContext` does not exist on these
 * pages. The whole file, not one `describe`: Playwright refuses `launchOptions`
 * inside a `describe`, because a different browser needs a different worker.
 *
 * Each test gets its own browser context, and so its own origin storage — its
 * own service worker, database and seed import (see `dev-workspace.spec.ts`).
 */

// Pinned off, not left to the default. `test.use` replaces the config's
// `launchOptions`, so the enable flag is not in this file's worker's args.
test.use({ launchOptions: { args: ['--disable-features=WebMCP'] } });

/** Every main-frame URL the page visits from here on, as pathnames. */
function recordNavigations(page: Page): string[] {
  const visited: string[] = [];
  page.on('framenavigated', (frame) => {
    if (frame === page.mainFrame()) visited.push(new URL(frame.url()).pathname);
  });
  return visited;
}

test('"Open workspace" lands on /b/dev signed in, with no form', async ({ page }) => {
  test.setTimeout(300_000);
  await bootServiceWorker(page);

  // Anonymous to begin with: the workspace's API refuses this page.
  expect(await page.evaluate(async () => (await fetch('/b/dev/api/status')).status)).toBe(401);
  // The link the seed ships — and no password beside it. The welcome page is
  // a static seed file: a password printed there would go on being printed
  // after somebody changed it, so the page points at the entry link instead
  // (the workspace page prints this instance's CONFIGURED credentials).
  await expect(page.getByRole('link', { name: /open workspace/i })).toHaveAttribute(
    'href',
    '/b/dev/enter',
  );
  await expect(page.locator('body')).not.toContainText(ADMIN_PASSWORD);

  const visited = recordNavigations(page);
  await enterFromWelcome(page);

  // One click, two documents, no login page in between and nothing typed.
  expect(visited).toEqual(['/b/dev/enter', '/b/dev']);
  // Signed in, as the admin the workspace needs.
  expect(await page.evaluate(async () => (await fetch('/b/dev/api/status')).status)).toBe(200);
  // `location.replace`: Back from the workspace is the welcome page, not a
  // page whose only act is to send the visitor forward again.
  await page.goBack({ waitUntil: 'commit' });
  await page.waitForURL((url) => url.pathname === '/', { timeout: 60_000 });

  // Following the link a second time, already signed in, mints no second
  // session: the entry page finds the one that is there and goes straight on.
  const logins: string[] = [];
  page.on('request', (request) => {
    if (new URL(request.url()).pathname === '/b/auth/api/login') logins.push(request.method());
  });
  await page.goto('/b/dev/enter', { waitUntil: 'commit' });
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
  expect(logins).toEqual([]);

  // The messages page is there in a sandbox that offers pages only. Here the
  // name of it leads where every other does, and its address has nothing.
  await page.goto('/b/dev/enter?to=messages', { waitUntil: 'commit' });
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
  expect(await page.evaluate(async () => (await fetch('/b/dev/messages')).status)).toBe(404);
});

test('once the admin password is changed, entry falls back to the login page and says why', async ({
  page,
  context,
}) => {
  test.setTimeout(300_000);
  await bootServiceWorker(page);
  await enterFromWelcome(page);

  // The owner makes the instance theirs.
  const NEW_PASSWORD = 'a-password-of-my-own-1';
  const changed = await page.evaluate(
    async ([current, next]) =>
      (
        await fetch('/b/auth/api/change-password', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ current_password: current, new_password: next }),
        })
      ).status,
    [ADMIN_PASSWORD, NEW_PASSWORD] as const,
  );
  expect(changed).toBe(200);
  // Changing the password ends the sessions made with the old one; cleared
  // here as well so what follows does not depend on that.
  await context.clearCookies();

  // The entry page still tries the seeded password — it is what the instance
  // is configured with — and the login route refuses it.
  await page.goto('/b/dev/enter', { waitUntil: 'commit' });
  await expect(page.locator('#dev-enter-status')).toContainText('One-click entry is off', {
    timeout: 60_000,
  });
  await expect(page.locator('#dev-enter-status')).toContainText('password was changed');
  expect(await page.evaluate(async () => (await fetch('/b/dev/api/status')).status)).toBe(401);

  // The way in is the normal login page, which the page links — and which
  // still works, through the form, with the password the owner chose.
  await page.locator('#dev-enter-login').click();
  await page.waitForURL((url) => url.pathname === '/b/auth/login', { timeout: 60_000 });
  await page.locator('input#email').fill(ADMIN_EMAIL);
  await page.locator('input#password').fill(NEW_PASSWORD);
  await page.getByRole('button', { name: /sign in/i }).click();
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });

  // Signed in again, "Open workspace" works again: the entry page uses the
  // session that is there instead of signing in — which, with the seeded
  // password now wrong, it could not do. Without that check the owner of a
  // sandbox with its own password would be shown "one-click entry is off"
  // every time they followed the welcome page's link.
  await page.goto('/b/dev/enter', { waitUntil: 'commit' });
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
  expect(await page.evaluate(async () => (await fetch('/b/dev/api/status')).status)).toBe(200);
});

test('without WebMCP, the Tool console lists the tools, reads the status and publishes a file', async ({
  page,
}) => {
  test.setTimeout(300_000);
  await bootServiceWorker(page);
  await enterFromWelcome(page);

  // The browser under test: no WebMCP at all.
  expect(await page.evaluate(() => 'modelContext' in navigator)).toBe(false);
  // …and the page says so, where an agent reading it looks first.
  await expect(page.locator('#dev-webmcp-status')).toHaveText(
    'This browser has no WebMCP: use the Tool console below, or the file editor.',
    { timeout: 60_000 },
  );

  // Every tool the page publishes — `tools.json`'s and the page-local ones —
  // is in the console, once (`publishedPageTools` checks both).
  const workspaceTools = await publishedPageTools(page);
  expect(workspaceTools.all.length).toBeGreaterThan(workspaceTools.manifest.length);
  // The log's count is the console's: both come from the one list the page
  // publishes.
  await expect(page.locator('#dev-log')).toContainText(
    `this browser has no WebMCP — ${workspaceTools.all.length} tools are in the Tool console`,
  );
  await expect(page.locator('#dev-console')).toBeVisible();
  await expect(page.locator('#dev-console-run')).toBeEnabled();

  // --- dev_status: the first call the guide tells an agent to make --------
  await page.locator('#dev-console-tool').selectOption('dev_status');
  await expect(page.locator('#dev-console-description')).toContainText('Call this first');
  // A tool that requires nothing is pre-filled with a complete call.
  await expect(page.locator('#dev-console-args')).toHaveValue('{}');
  const status = await runFromConsole(page, 'dev_status', null);
  expect(status.isError).toBe(false);
  expect(status.result.template).toBe('blank');
  expect(status.result.active_generation).toBeTruthy();

  // --- dev_write_file: a new site file, live at its URL -------------------
  await page.locator('#dev-console-tool').selectOption('dev_write_file');
  // Pre-filled from the input schema: the required properties, as
  // placeholders an agent replaces. `expected_sha256` is required and
  // nullable, so its placeholder is `null` — "create this file".
  const prefilled = JSON.parse(await page.locator('#dev-console-args').inputValue());
  expect(Object.keys(prefilled).sort()).toEqual(['content', 'expected_sha256', 'path']);
  expect(prefilled.expected_sha256).toBeNull();

  const CONTENT =
    '<!doctype html><html><head><title>From the console</title></head>' +
    '<body><h1 id="made-by-console">Written from the Tool console</h1></body></html>';
  // Not there yet. (Compared as content, not as a status: the site answers
  // an unknown path with its own fallback document.)
  expect(await page.evaluate(async () => (await fetch('/console.html')).text())).not.toBe(CONTENT);
  const written = await runFromConsole(page, 'dev_write_file', {
    path: 'site/console.html',
    content: CONTENT,
    expected_sha256: null,
  });
  expect(written.isError, JSON.stringify(written)).toBe(false);
  expect(written.result.path).toBe('site/console.html');
  expect(written.result.generation.cause).toBe('site_write');

  // Published: the file serves at its URL, byte for byte.
  expect(await page.evaluate(async () => (await fetch('/console.html')).text())).toBe(CONTENT);
  // …and the page caught up exactly as it does after an agent's call: the
  // file tree shows the new file (the `MUTATING` catch-up in `dev.js`).
  await expect(page.locator('#dev-file-list button[data-path="site/console.html"]')).toBeVisible({
    timeout: 60_000,
  });

  // A refusal comes back as an error result with the server's reason, not as
  // a silent nothing.
  const refused = await runFromConsole(page, 'dev_write_file', {
    path: 'outside/the-workspace.txt',
    content: 'x',
    expected_sha256: null,
  });
  expect(refused.isError).toBe(true);
  expect(String(refused.result)).toMatch(/^Request failed \(4\d\d\): /);
  await expect(page.locator('#dev-console-result')).toHaveAttribute('data-is-error', 'true');
});

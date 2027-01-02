import { expect, type BrowserContext, type Page } from '@playwright/test';
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

/**
 * Getting a page onto the browser development sandbox.
 *
 * Every sandbox spec (`dev-foundations.spec.ts`, `dev-workspace.spec.ts`,
 * `dev-compiler.spec.ts`, `dev-compile.spec.ts`, `dev-scenario.spec.ts`)
 * starts the same way — boot the service worker, sign in as the seeded admin,
 * and for most of them land on `/b/dev` — and none of it is what any of them
 * is testing. The boot wait alone is subtle enough (three separate
 * conditions, each for its own reason) that a second copy of it would be a
 * second thing to get wrong.
 *
 * These helpers are for the SANDBOX bundle (`examples/dev-sandbox/build.sh`,
 * served on `TEST_PORT` by a plain static host), not for the native server the
 * rest of the suite uses. That is why they log in through the form instead of
 * reusing `fixtures/auth.ts`'s saved `storageState`: `global-setup.ts` posts to
 * a server that is not running in this job, and the sandbox's credentials are
 * the seeded ones every fresh origin creates for itself.
 *
 * Through the FORM, deliberately, although the sandbox now ships a one-click
 * entry page (`/b/dev/enter`, which the welcome page's "Open workspace" link
 * leads to). The form is still how a human signs back in after a session
 * expires, and these helpers are what keep it exercised; the entry page is
 * the subject of `dev-enter.spec.ts`, and `dev-workspace.spec.ts` and
 * `dev-bootstrap.spec.ts` walk the welcome link itself.
 */

/**
 * A stable phrase from the real welcome page
 * (`examples/dev-sandbox/seeds/blank/site/index.html`) — the "Open workspace"
 * link text, present on every render regardless of copy edits elsewhere on the
 * page.
 */
export const WELCOME_PHRASE = 'Open workspace';

/**
 * That page's heading. Used where the assertion has to be about what
 * RENDERED rather than what the document contains — an `<h1>` inside the
 * `/b/dev` preview iframe, say, which only has text if the frame really
 * loaded the site.
 */
export const WELCOME_HEADING = 'ImpressPress dev sandbox';

/** The credentials `impresspress-core`'s auth block seeds into a new instance. */
export const ADMIN_EMAIL = 'admin@example.com';
export const ADMIN_PASSWORD = 'admin123';

/**
 * Contexts already carrying a console forwarder, so a spec that boots twice in
 * one context does not print every line twice.
 */
const FORWARDING_CONSOLE = new WeakSet<BrowserContext>();

/**
 * Pages already carrying an uncaught-exception forwarder.
 *
 * A SEPARATE set from `FORWARDING_CONSOLE`, and the separation is the point:
 * `console` is a context-scoped event and `pageerror` is a page-scoped one, so
 * a single guard keyed on the context would arm the console listener on the
 * first page of a context and then silently attach NOTHING to the second —
 * and a second page is what several specs actually put under test (the
 * anonymous visitor in `dev-compile.spec.ts`, the storefront in
 * `dev-scenario.spec.ts` and `dev-workspace.spec.ts`). A listener that
 * silently captures nothing is the exact failure this forwarder exists to
 * prevent.
 */
const FORWARDING_PAGE_ERRORS = new WeakSet<Page>();

/**
 * Print the sandbox's own error and warning logs to the test runner's stdout.
 *
 * The runtime never sends an internal error's cause to the client: `err_internal`
 * sanitizes it to `Internal server error (ref: <id>)` and logs the real cause
 * behind that ref. On the native server that log is the process's stderr. In
 * the browser it is `console.error` **inside the service worker**
 * (`impresspress-browser`'s `tracing` bridge), and by default nothing in a
 * test run records it. So four intermittent sanitized 500s across four
 * unrelated pull requests were each diagnosed with the one piece of evidence
 * that would have named the cause already destroyed.
 *
 * Chromium routes a service worker's console message to the browser context,
 * to the worker handle, and to every page inside the worker's scope — all
 * three, in the Playwright this repo pins (see `playwright-core`'s
 * `browserContext` console dispatch). `dev-scenario.spec.ts` takes the
 * worker-handle route successfully, and that is the better one for a spec that
 * wants the worker ALONE. This forwarder wants both halves, so it takes the
 * context route for two reasons the worker route cannot give it: one listener
 * carries page messages as well as worker ones, and it can be armed before the
 * first navigation without first awaiting a `serviceworker` event — the worker
 * does not exist yet at that point, and its boot-time logs are the ones worth
 * having. `msg.page()` is null for a worker message, which is what labels the
 * origin below.
 *
 * Both halves go to stdout rather than to a Playwright attachment, because CI
 * tees the runner's output into the job log and that survives a run in which
 * the report artifact is not what anyone opens first.
 *
 * Errors and warnings only: the sandbox logs steadily at info while it boots,
 * migrates and seeds, and a forwarder that reprinted all of it would bury the
 * one line worth having.
 */
export function forwardSandboxDiagnostics(page: Page) {
  const context = page.context();
  if (!FORWARDING_CONSOLE.has(context)) {
    FORWARDING_CONSOLE.add(context);
    context.on('console', (msg) => {
      const level = msg.type();
      if (level !== 'error' && level !== 'warning') return;
      // A message with no page came from the service worker; the runtime's own
      // logs are all of that kind, and they are the ones that carry the ref.
      const origin = msg.page() === null ? 'worker' : 'page';
      console.log(`[sandbox ${origin} ${level}] ${msg.text()}`);
    });
  }
  // Page-scoped, so EVERY page a spec boots gets one — including the second
  // page of a context whose console listener is already armed.
  if (!FORWARDING_PAGE_ERRORS.has(page)) {
    FORWARDING_PAGE_ERRORS.add(page);
    page.on('pageerror', (error) => {
      console.log(`[sandbox page uncaught] ${error.message}`);
    });
  }
}

/**
 * What Playwright rejects an `evaluate` with when a navigation replaced the
 * document it ran in before it answered. playwright-core writes it in
 * `server/frames.js` (`Frame._contextCreated` and `Frame._contextDestroyed`)
 * and in each browser's `rewriteError` (`server/chromium/crExecutionContext.js`,
 * `server/webkit/wkExecutionContext.js`, `server/firefox/ffExecutionContext.js`),
 * which add a full stop. The constant leaves the full stop off so that the
 * match covers both spellings.
 */
const NAVIGATED_AWAY = 'Execution context was destroyed, most likely because of a navigation';

/**
 * The `.catch` for a polled `evaluate`. A call whose document a navigation
 * replaced answers `'navigated away'`, which matches no expectation, so
 * `expect.poll` asks again. Any other rejection is rethrown.
 */
function ifNavigatedAway(error: unknown): 'navigated away' {
  if (error instanceof Error && error.message.includes(NAVIGATED_AWAY)) return 'navigated away';
  throw error;
}

/**
 * Load `/` and wait until the service worker is serving it.
 *
 * The first load of an origin gets the static boot shell: `loader.js`
 * registers `sw.js`, the worker claims the page and the loader reloads, and
 * only the *second* document comes from the wasm runtime. The worker
 * initialises lazily on its first fetch, so by the time it controls a page it
 * has already run `initialize()` — wasm boot, migrations, seed import and
 * boot convergence included.
 *
 * Deliberately a *neutral* signal, not "the page renders X": what `/` serves
 * is itself under test in `dev-foundations.spec.ts`, and a boot helper that
 * asserted it would abort every test on one defect instead of reporting each
 * on its own line.
 *
 * `waitUntil: 'commit'` for the same reason `smoke.spec.ts` uses it — the boot
 * shell pulls `/webllm-engine.js` and `/embed-engine.js` as modules, and
 * neither `load` nor `domcontentloaded` fires promptly behind them.
 */
export async function bootServiceWorker(page: Page, address = '/') {
  // Before the navigation that registers the worker: the listener has to be
  // in place before the worker exists, or its boot-time logs are lost.
  forwardSandboxDiagnostics(page);
  await page.goto(address, { waitUntil: 'commit' });
  await page.waitForFunction(() => navigator.serviceWorker.controller !== null, null, {
    timeout: 120_000,
  });
  // `controller !== null` says a worker claimed the page; it does not say the
  // worker has finished `initialize()`, because `sw.js` initialises lazily on
  // its first fetch. One round trip through a route only the runtime can
  // answer (the static host would 404 it) is what makes the wait mean "the
  // sandbox is up" — and it is what the timings the specs print measure.
  //
  // Polled from the test side: `page.waitForFunction` does not await its
  // predicate, so an async one returns a promise, which is truthy — the wait
  // ends on the first call, resolved with whatever that one fetch answered
  // (`false` for the static host's 404) and never asks again.
  //
  // The probe can be in flight when `loader.js` reloads the page (it reloads
  // once the runtime has answered its own probe). When the reload commits,
  // the old document's fetch is aborted and its context destroyed, and which
  // of the two reaches Playwright first is a race. The fetch's rejection
  // arrives as `TypeError: Failed to fetch`; the destroyed context arrives
  // as Playwright's own rejection of the `evaluate`. Neither may escape the
  // callback: `expect.poll` awaits it outside the `try` that retries a failed
  // match, so a rejection fails the whole wait on the spot. So the page
  // answers a failed fetch with its error's text, `ifNavigatedAway` answers
  // the destroyed context with a value of its own, both fail the match, and
  // the poll asks again in the new document. Any other Playwright error
  // still fails the wait, and a fetch that keeps failing shows its error as
  // the value the wait timed out on.
  await expect
    .poll(
      () =>
        page
          .evaluate(() =>
            fetch('/b/auth/login').then(
              (response) => response.status,
              (error) => String(error),
            ),
          )
          .catch(ifNavigatedAway),
      { timeout: 120_000 },
    )
    .toBe(200);
  // …and wait for the boot shell to be replaced. `loader.js` reloads the page
  // once the runtime has answered its probe, on a `setTimeout(…, 0)` this
  // function cannot see. A navigation a caller starts before that reload
  // stands the shell down (`goOn` in `loader.js.tmpl`), and one started
  // after it races the reload already under way; waiting here means a caller
  // starts from the runtime's own page, with neither. `#status` is the
  // shell's own progress line (`index.html.tmpl`) and exists on no page the
  // runtime serves, so its absence means the reload has landed.
  await page.waitForFunction(() => document.getElementById('status') === null, null, {
    timeout: 120_000,
  });
}

/** Sign in as the seeded admin and land anywhere but the login page. */
export async function loginAdmin(page: Page) {
  await page.goto('/b/auth/login?redirect=/b/dev/api/status', { waitUntil: 'commit' });
  await page.locator('input#email').fill(ADMIN_EMAIL);
  await page.locator('input#password').fill(ADMIN_PASSWORD);
  await page.getByRole('button', { name: /sign in/i }).click();
  // The login script honours `?redirect=`, but falls back to the role-aware
  // `default_redirect` the API computed. Either lands a session; which one it
  // is says nothing about the sandbox, so this waits only for "off the login
  // page" and reads the API through `fetch` afterwards.
  await page.waitForURL((url) => !url.pathname.startsWith('/b/auth/login'), {
    timeout: 60_000,
  });
}

/**
 * Boot, sign in, and land on the workspace page with its script running.
 *
 * The last wait is what makes this more than a `goto`. `/b/dev/static/dev.js`
 * is an ES **module** — it imports `BrowserRustCompiler` from
 * `/b/dev/static/compiler-adapter.js` — and a module that fails to parse, or
 * whose import 404s, is dropped by the browser with nothing but a console
 * message: the page would still render, every pane would stay empty, and a
 * spec that only checked for `#dev-workspace` would pass. The progress ladder
 * is drawn by the script's own first status poll, so an element inside it is
 * proof the module loaded, resolved its import and ran.
 */
export async function loginToWorkspace(page: Page) {
  await bootServiceWorker(page);
  await loginAdmin(page);
  await page.goto('/b/dev', { waitUntil: 'commit' });
  await expect(page.locator('#dev-progress-steps li').first()).toBeAttached({ timeout: 60_000 });
}

// ---------------------------------------------------------------------------
// The sandbox as an agent with no WebMCP uses it: the welcome page's link to
// the one-click entry page, then the Tool console. `dev-enter.spec.ts` is
// where both are the subject; `dev-llms.spec.ts` gets in and writes a file
// the same way, because that is the path the sandbox's `llms.txt` describes.
// ---------------------------------------------------------------------------

/** Follow the welcome page's own "Open workspace" link to the workspace. */
export async function enterFromWelcome(page: Page) {
  await expect(page.locator('body')).toContainText(WELCOME_PHRASE, { timeout: 60_000 });
  await page.getByRole('link', { name: /open workspace/i }).first().click();
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });
  // The script ran: the progress ladder is drawn by its first status read.
  await expect(page.locator('#dev-progress-steps li').first()).toBeAttached({ timeout: 60_000 });
}

/** Run one tool from the Tool console and return what the result box shows. */
export async function runFromConsole(
  page: Page,
  tool: string,
  args: Record<string, unknown> | null,
): Promise<{ isError: boolean; result: any }> {
  await page.locator('#dev-console-tool').selectOption(tool);
  if (args !== null) {
    await page.locator('#dev-console-args').fill(JSON.stringify(args));
  }
  // Emptied first, so the wait below is for THIS run's report rather than
  // one a previous run left in the box.
  await page.locator('#dev-console-result').evaluate((el) => {
    el.removeAttribute('data-is-error');
  });
  await page.locator('#dev-console-run').click();
  await expect(page.locator('#dev-console-result')).toHaveAttribute('data-is-error', /^(true|false)$/, {
    timeout: 60_000,
  });
  return JSON.parse((await page.locator('#dev-console-result').textContent()) ?? '');
}

// ---------------------------------------------------------------------------
// What the workspace publishes, and how the exported bundle is served.
//
// Both halves below are read by more than one spec — `dev-workspace.spec.ts`
// pins them as its own subject, and `dev-scenario.spec.ts` walks the whole of
// design §16 through them — so they live here rather than in whichever file
// happened to need them first. A second copy of "read what the page
// publishes", or of "spawn a static host and wait for the port", is a second
// thing to keep in step with the contract it describes.
// ---------------------------------------------------------------------------

/**
 * The tools the `/b/dev` page publishes, read from the page itself — never
 * from a list kept in a spec, so a tool added to `/b/dev/api/tools.json` or
 * to `dev.js`'s page-local registrar needs no test edit.
 *
 * `all` is the Tool console's options: `dev.js` fills the console from
 * `pageTools`, the one list every tool it publishes goes through, WebMCP
 * registration included. `manifest` is the part of it `tools.json` serves
 * this session; the rest are the page-local tools (`dev_compile_block`,
 * `dev_export` — they run in the page, so the server has no endpoint to
 * project). Waits for the console to be rendered first: Run is enabled only
 * once it lists a tool.
 */
export async function publishedPageTools(
  page: Page,
): Promise<{ all: string[]; manifest: string[] }> {
  await expect(page.locator('#dev-console-run')).toBeEnabled({ timeout: 60_000 });
  const all = (
    await page
      .locator('#dev-console-tool option')
      .evaluateAll((options) => options.map((option) => (option as HTMLOptionElement).value))
  ).sort();
  const manifest = (
    await page.evaluate(async () => {
      const response = await fetch('/b/dev/api/tools.json', { credentials: 'same-origin' });
      const served = (await response.json()) as { tools: Array<{ name: string }> };
      return served.tools.map((tool) => tool.name);
    })
  ).sort();
  expect(new Set(all).size, 'the page publishes each name once').toBe(all.length);
  expect(all, 'every tool tools.json serves is published').toEqual(expect.arrayContaining(manifest));
  return { all, manifest };
}

/**
 * The site's own tools for this session: what `webmcp.js`, the other
 * registrar on every page, is handed (`/b/webmcp/manifest.json`).
 */
export async function siteToolNames(page: Page): Promise<string[]> {
  return (
    await page.evaluate(async () => {
      const response = await fetch('/b/webmcp/manifest.json', { credentials: 'same-origin' });
      const manifest = (await response.json()) as { tools: Array<{ name: string }> };
      return manifest.tools.map((tool) => tool.name);
    })
  ).sort();
}

/**
 * Serve an unpacked export bundle from `dir` on `port` with Python's
 * `http.server`, and wait until the port is answering *for this bundle*.
 *
 * The exported bundle has to be SERVED to be proved: a service worker cannot
 * be registered from a `file://` URL, which is the first thing the export's
 * own README says. `python3` is already a hard dependency of this repo's
 * tooling (`examples/dev-sandbox/build.sh` uses it), so this needs nothing
 * installed that CI does not already have.
 *
 * The readiness check is a GET of `/seed/manifest.json` compared against the
 * copy the archive was unpacked to, not a TCP connect. A connect proves only
 * that *something* is listening — and something else listening on that port
 * (a leftover server from an interrupted run, another spec) would be served
 * to the browser in place of the bundle under test, which fails as a wrong
 * site rather than as a port collision. Comparing the one file that describes
 * the whole bundle turns that class into an immediate, named error.
 */
export async function serveDirectory(dir: string, port: number): Promise<ChildProcess> {
  const expected = readFileSync(path.join(dir, 'seed', 'manifest.json'), 'utf8');
  const server = spawn('python3', ['-m', 'http.server', String(port), '--bind', '127.0.0.1'], {
    cwd: dir,
    stdio: 'ignore',
  });
  const deadline = Date.now() + 30_000;
  for (;;) {
    if (server.exitCode !== null) {
      throw new Error(`static server for ${dir} exited with ${server.exitCode}`);
    }
    const served = await fetch(`http://127.0.0.1:${port}/seed/manifest.json`)
      .then((response) => (response.ok ? response.text() : null))
      .catch(() => null);
    if (served !== null) {
      if (served !== expected) {
        server.kill('SIGKILL');
        throw new Error(
          `127.0.0.1:${port} is serving a different bundle than ${dir} — something else is ` +
            `already listening on that port`,
        );
      }
      return server;
    }
    if (Date.now() > deadline) throw new Error(`static server for ${dir} never came up`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

/**
 * The checker `examples/dev-sandbox/build.sh` runs on the two wasms it
 * compiles — the one checker, not a copy of its marker list or its migration
 * subtraction.
 */
const RUNTIME_MARKER_CHECK = fileURLToPath(
  new URL('../../../../../examples/dev-sandbox/check-runtime-markers.mjs', import.meta.url),
);

/**
 * The `browser-devtools` wasm the checker's positive control reads:
 * `DEV_PKG_WASM`, or the `pkg-dev/` `build.sh` compiled the sandbox from.
 */
const DEV_WASM =
  process.env.DEV_PKG_WASM ??
  fileURLToPath(new URL('../../../pkg-dev/impresspress_web_bg.wasm', import.meta.url));

/**
 * Prove an unpacked export runs a SITE runtime: the runtime binary its own
 * `asset-manifest.json` names, checked by `check-runtime-markers.mjs` against
 * the sandbox's devtools wasm — no workspace endpoint, tool or compiler path
 * in it, every one of them in the devtools build. Returns the binary's path
 * within the bundle.
 *
 * Run on the bytes the export actually carried, so it fails if the export
 * ever ships the sandbox's own runtime again — a check on `pkg-site/` alone
 * (which `build.sh` makes) cannot see what the export picked up.
 */
export function expectASiteRuntime(unpacked: string): string {
  const manifest = JSON.parse(readFileSync(path.join(unpacked, 'asset-manifest.json'), 'utf8')) as {
    assets: Record<string, string>;
  };
  const wasm = manifest.assets['impresspress_web_bg.wasm']?.replace(/^\//, '');
  expect(wasm, 'the exported manifest names its runtime binary').toBeTruthy();
  const check = spawnSync('node', [RUNTIME_MARKER_CHECK, path.join(unpacked, wasm!), DEV_WASM], {
    encoding: 'utf8',
  });
  expect(check.status, `check-runtime-markers on the exported ${wasm}:\n${check.stdout}${check.stderr}`).toBe(
    0,
  );
  return wasm!;
}

/**
 * The ports the specs serve a bundle of their own on, beside the sandbox's
 * `TEST_PORT`: the exported bundles, and the bootstrap seed's bundle.
 *
 * One per spec, not one shared constant. `workers: 1` and
 * `fullyParallel: false` make an overlap unlikely rather than impossible —
 * the `finally` that kills each server is not reached if the process dies —
 * and a port two specs share is a port on which one run's leftovers can be
 * served to the next. Distinct ports plus `serveDirectory`'s bundle check
 * mean neither half of that can go unnoticed.
 */
export const WORKSPACE_EXPORT_PORT = 8098;
/** Where `dev-foundations.spec.ts` serves its export of a site with a guest block. */
export const FOUNDATIONS_EXPORT_PORT = 8089;
export const SCENARIO_EXPORT_PORT = 8099;
/** Where `dev-bootstrap.spec.ts` serves the bootstrap seed's own bundle. */
export const BOOTSTRAP_PORT = 8097;
/** Where `dev-llms.spec.ts` serves that same bundle, for its plain GETs. */
export const LLMS_BOOTSTRAP_PORT = 8096;
/** Where `dev-llms.spec.ts` serves the export of a site with its own `llms.txt`. */
export const LLMS_EXPORT_PORT = 8092;
/** Where `sw-update.spec.ts` serves one deployment and then the next. */
export const SW_UPDATE_PORT = 8095;

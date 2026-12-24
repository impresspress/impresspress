// What the rendered boot loader says in a browser that cannot start the app,
// and that it says so before it has touched anything.
//
// The worker is a module, and it keeps the app's database and files with
// `navigator.storage.getDirectory()` and `createWritable()`. Where one of them
// is missing, registering the worker or starting it fails with an error
// written for whoever built the app. The page asks first instead
// (`whatIsMissing` in `loader.js.tmpl`), and shows one sentence about what the
// person can do:
//
//   no `navigator.serviceWorker`                        ANOTHER_BROWSER
//   a storage call the browser does not have            A_NEWER_BROWSER
//   a `register()` that cannot take a module            A_NEWER_BROWSER
//   a storage call this window refuses                  ANOTHER_WINDOW
//
// (A page that is not secure is asked about before all of these; its test is
// the first one in `loader_recovery.test.mjs`.)
import test from 'node:test';
import assert from 'node:assert/strict';
import { BREAKER, loadShell, SEEDED_CACHES, STOP_CACHE } from './loader_harness.mjs';

// `Kiln & Co` is the name the harness's page shows.
const ANOTHER_BROWSER =
  'Kiln & Co cannot start in this browser. Open this page in Chrome, Edge, Firefox or Safari ' +
  'itself, not inside another app and not in a private window.';
const A_NEWER_BROWSER =
  'Kiln & Co needs a newer browser. On an iPhone or iPad, update to iOS 26 or newer. ' +
  'Anywhere else, update your browser.';
const ANOTHER_WINDOW =
  'Kiln & Co keeps its data in your browser, and this window does not allow that. ' +
  'If this is a private window, open the page in a normal one.';

const LACKING = [
  { what: 'a browser with no service workers', browser: { serviceWorkers: false }, reads: ANOTHER_BROWSER },
  { what: 'a browser with no navigator.storage', browser: { directory: 'no storage' }, reads: A_NEWER_BROWSER },
  { what: 'a browser without getDirectory()', browser: { directory: 'missing' }, reads: A_NEWER_BROWSER },
  { what: 'a browser without createWritable()', browser: { writable: false }, reads: A_NEWER_BROWSER },
  { what: 'a browser whose service workers cannot be modules', browser: { moduleWorkers: false }, reads: A_NEWER_BROWSER },
  { what: 'a window that stores nothing', browser: { directory: 'rejects' }, reads: ANOTHER_WINDOW }
];

/// The page said `sentence`, only that, and did nothing else: no worker was
/// registered, replaced or spoken to, nothing was erased, and it went nowhere.
function assertOnlySaid(shell, sentence) {
  assert.deepEqual(shell.statusLines, [sentence]);
  assert.deepEqual(shell.registerCalls, [], 'the browser was asked to register the worker');
  assert.deepEqual(shell.events, [], 'something was registered or erased');
  assert.equal(shell.unregistered(), 0);
  assert.equal(shell.updates(), 0);
  assert.deepEqual(shell.asked, []);
  assert.deepEqual(shell.lockRequests, []);
  assert.deepEqual(shell.session.writes, []);
  assert.deepEqual(shell.probes, []);
  assert.deepEqual(shell.location.replaced, []);
  assert.equal(shell.location.reloads, 0);
}

for (const { what, browser, reads } of LACKING) {
  test(`${what} reads what to do, and nothing is registered`, async () => {
    const shell = loadShell(browser);
    await shell.booted;

    assertOnlySaid(shell, reads);
  });

  // Somebody who comes back: an earlier visit left a worker and data, and what
  // that worker last reported is the one failure a build like this one erases
  // the data for. This page neither acts on the report nor uses it up.
  test(`${what} keeps the worker and the data an earlier visit left`, async () => {
    const now = 1_000_000;
    const session = {
      [BREAKER]: JSON.stringify({ cause: 'it stopped', stage: 'initialize', id: '', runtime: '', at: now })
    };
    const shell = loadShell({
      ...browser,
      registeredUrl: '/sw.js',
      stop: { reason: 'it stopped', stage: 'initialize', at: now - 1_000 },
      session,
      now,
      wipe: true
    });
    await shell.booted;

    assertOnlySaid(shell, reads);
    assert.deepEqual(shell.opfs(), ['app.sqlite']);
    assert.deepEqual(shell.cacheNames(), [...SEEDED_CACHES, STOP_CACHE]);
    assert.deepEqual(Object.fromEntries(shell.session.map), session);
  });
}

// What the browser lacks comes before what this window refuses. A private
// window of a browser that is too old would otherwise send the person to a
// normal window first, and only there tell them that it is the browser.
test('a private window of a browser that is too old is told about the browser', async () => {
  for (const old of [{ writable: false }, { moduleWorkers: false }]) {
    const shell = loadShell({ ...old, directory: 'rejects' });
    await shell.booted;

    assertOnlySaid(shell, A_NEWER_BROWSER);
    assert.deepEqual(shell.storageAsked, []);
  }
});

test('a browser that has everything registers the worker', async () => {
  const shell = loadShell();
  await shell.booted;

  assert.deepEqual(shell.registerCalls, ['/sw.js']);
  assert.deepEqual(shell.statusLines, ['Registering Service Worker...', 'Loading Kiln & Co...']);
  // Asked once, while nothing was registered yet.
  assert.deepEqual(shell.storageAsked, [0]);
});

// Whether a service worker can be a module is asked of `register()` itself,
// by whether it reads the `type` it is handed. The call has no address to
// register, so in a browser it ends there: this is what keeps asking apart
// from registering.
test('whether the worker can be a module is asked once, of a call that registers nothing', async () => {
  for (const [moduleWorkers, registers] of [[true, ['/sw.js']], [false, []]]) {
    const shell = loadShell({ moduleWorkers });
    await shell.booted;

    assert.equal(shell.notAddresses.length, 1);
    assert.deepEqual(shell.registerCalls, registers);
    assert.deepEqual(shell.warnings, [], 'the question leaves no line in the console');
  }
});

// The sentence is for the person. Why the window refused is for whoever built
// the app, and is nowhere else.
test('why a window refuses to store is left in the console', async () => {
  const shell = loadShell({ directory: 'rejects' });
  await shell.booted;

  assert.equal(shell.warnings.length, 1);
  assert.match(shell.warnings[0], /SecurityError: Security error when calling GetDirectory/);
});

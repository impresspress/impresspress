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
// A question that is answered in any other way, or never, is not the page's to
// judge: it goes on to the worker, and to the recovery when the worker fails
// too.
//
// (A page that is not secure is asked about before all of these; its test is
// the first one in `loader_recovery.test.mjs`.)
import test from 'node:test';
import assert from 'node:assert/strict';
import { BREAKER, loadShell, SEEDED_CACHES, STOP_CACHE, stoppedResponse } from './loader_harness.mjs';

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
  { what: 'a browser without FileSystemFileHandle', browser: { writable: 'no handle' }, reads: A_NEWER_BROWSER },
  { what: 'a browser without createWritable()', browser: { writable: false }, reads: A_NEWER_BROWSER },
  { what: 'a browser whose service workers cannot be modules', browser: { moduleWorkers: false }, reads: A_NEWER_BROWSER },
  { what: 'a browser that refuses a service worker over being a module', browser: { moduleWorkers: 'refused' }, reads: A_NEWER_BROWSER },
  { what: 'a window that stores nothing', browser: { directory: 'refuses' }, reads: ANOTHER_WINDOW }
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
  // that worker last reported is a failure to recover from. This page neither
  // acts on the report nor uses it up.
  test(`${what} keeps the worker and the data an earlier visit left`, async () => {
    const now = 1_000_000;
    const session = {
      [BREAKER]: JSON.stringify({ cause: 'it stopped', stage: 'start', id: '', runtime: '', at: now })
    };
    const shell = loadShell({
      ...browser,
      registeredUrl: '/sw.js',
      stop: { reason: 'it stopped', stage: 'start', at: now - 1_000 },
      session,
      now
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
  for (const old of [{ writable: false }, { moduleWorkers: false }, { moduleWorkers: 'refused' }]) {
    const shell = loadShell({ ...old, directory: 'refuses' });
    await shell.booted;

    assertOnlySaid(shell, A_NEWER_BROWSER);
    assert.deepEqual(shell.storageAsked, []);
  }
});

test('a browser that has everything registers the worker', async () => {
  const shell = loadShell();
  await shell.booted;

  assert.deepEqual(shell.registerCalls, ['/sw.js']);
  assert.deepEqual(shell.statusLines, ['Downloading the app…', 'Loading Kiln & Co...']);
  assert.equal(shell.slowDownloads(), 0, 'nothing downloads any more');
  // Asked once, while nothing was registered yet.
  assert.deepEqual(shell.storageAsked, [0]);
});

test('a browser that has the app says nothing of a download', async () => {
  const shell = loadShell({ registeredUrl: '/sw.js' });
  await shell.booted;

  assert.deepEqual(shell.statusLines, ['Starting the app…', 'Loading Kiln & Co...']);
});

// A disk can fail under any window, and a private window of Safari gives the
// same error. Neither is a refusal, and the page does not call it one. Nor does
// it wait for an answer that never comes: only once the worker is registered
// can the page say that this takes long, and offer something to do about it.
for (const [what, directory] of [['fails', 'fails'], ['never answers', 'hangs']]) {
  test(`a storage call that ${what} goes on to the worker`, async () => {
    const shell = loadShell({ directory });
    await shell.booted;

    assert.deepEqual(shell.registerCalls, ['/sw.js']);
    assert.deepEqual(shell.statusLines, ['Downloading the app…', 'Loading Kiln & Co...']);
    assert.deepEqual(shell.warnings, [], 'the worker says what failed');
  });
}

// The worker meets the same error and reports it with the stage `open`. What
// follows is what the app has for that: one restart, then the choice.
test('storage that goes on failing ends on the two buttons, with the data kept', async () => {
  const visit = {
    directory: 'fails',
    registeredUrl: '/sw.js',
    probe: () => stoppedResponse('the stored database could not be read', 'open')
  };
  const loads = [];
  for (let load = 0; load < 3; load += 1) {
    const session = Object.fromEntries(loads.at(-1)?.session.map ?? []);
    loads.push(loadShell({ ...visit, session }));
    await loads.at(-1).booted;
    assert.deepEqual(loads.at(-1).opfs(), ['app.sqlite']);
  }

  const [comesBack, restarts, stops] = loads;
  assert.deepEqual(comesBack.registerCalls, ['/sw.js']);
  assert.deepEqual(restarts.registerCalls, ['/sw.js?recovery=1000000']);
  assert.deepEqual(stops.registerCalls, []);
  assert.equal(stops.stuck('impresspress-stopped-title').textContent, "Kiln & Co couldn't start");
  assert.equal(stops.stuck('impresspress-retry').textContent, 'Try again');
  assert.equal(stops.stuck('impresspress-reset').textContent, 'Reset local data and reload');
});

// To the question about modules, an answer the page does not know, or none at
// all, does not make the browser too old. What counts is the name of the
// error: the text of this refusal speaks of the module too.
for (const [what, noAddress] of [['forbidden', 'forbids'], ['never answered', 'hangs']]) {
  test(`a question about modules that is ${what} goes on to the worker`, async () => {
    const shell = loadShell({ noAddress });
    await shell.booted;

    assert.deepEqual(shell.registerCalls, ['/sw.js']);
    assert.deepEqual(shell.statusLines, ['Downloading the app…', 'Loading Kiln & Co...']);
  });
}

test('a private window that forbids both questions is told about the window', async () => {
  const shell = loadShell({ noAddress: 'forbids', directory: 'refuses' });
  await shell.booted;

  assertOnlySaid(shell, ANOTHER_WINDOW);
});

// Whether a service worker can be a module is asked of `register()` itself, by
// whether it reads the `type` it is handed and what it refuses the call over.
// The call has no address to register, so in a browser it ends there: this is
// what keeps asking apart from registering.
test('whether the worker can be a module is asked once, of a call that registers nothing', async () => {
  for (const [moduleWorkers, registers] of [[true, ['/sw.js']], [false, []], ['refused', []]]) {
    const shell = loadShell({ moduleWorkers });
    await shell.booted;

    assert.equal(shell.notAddresses.length, 1);
    assert.deepEqual(shell.registerCalls, registers);
    assert.deepEqual(shell.warnings, [], 'the question leaves no line in the console');
  }
});

// `events` has every registration made and undone. By the URL standard what
// the page asks with is no address, on whatever page, so no browser has
// anything to register for it (`boot-preflight.spec.ts` looks what a real one
// has afterwards). Should one take it all the same, nothing of it is left when
// the app's own worker is registered.
test('asking whether the worker can be a module leaves nothing registered', async () => {
  const refuses = loadShell();
  await refuses.booted;
  assert.deepEqual(refuses.notAddresses.map((a) => URL.canParse(a, 'https://app.example/a/page')), [false]);
  assert.deepEqual(refuses.events, ['register /sw.js']);

  const takes = loadShell({ noAddress: 'takes' });
  await takes.booted;
  const [address] = takes.notAddresses;
  assert.deepEqual(takes.events, [`register ${address}`, `unregister ${address}`, 'register /sw.js']);
});

// The sentence is for the person. Why the window refused is for whoever built
// the app, and is nowhere else.
test('why a window refuses to store is left in the console', async () => {
  const shell = loadShell({ directory: 'refuses' });
  await shell.booted;

  assert.equal(shell.warnings.length, 1);
  assert.match(shell.warnings[0], /SecurityError: Security error when calling GetDirectory/);
});

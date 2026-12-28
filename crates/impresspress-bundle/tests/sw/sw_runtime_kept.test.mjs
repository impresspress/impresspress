// How the rendered service worker gets its two binaries: the runtime, and the
// database engine (`ENGINE_URL`).
//
// The incident: a returning visitor's worker had been stopped by the browser
// while idle. The visit after a deploy started that OLD worker again, which
// fetched its hashed runtime binary from the host — deleted by the deploy, a
// 404 — died at stage `load`, and sent the page into the boot shell's
// recovery while the browser was installing the new deployment's worker.
// `sw-update.spec.ts` timed out on it.
//
// So a worker keeps its own binaries in Cache Storage at `install` and boots
// from there (`RUNTIME_CACHE` in `sw.js.tmpl`). Who replaces a worker that
// dies anyway — the recovery or an update — is the loader's to decide
// (`updateUnderway`, `loader_recovery.test.mjs`).
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  captureConsole,
  CLIENT_URL,
  ENGINE_BYTES,
  ENGINE_URL,
  loadWorker,
  RUNTIME_BYTES,
  RUNTIME_CACHE,
  RUNTIME_URL,
  SHELL_HTML
} from './harness.mjs';

const LOGIN = '/b/auth/api/login';

/// `init()` as wasm-bindgen's glue does it: the binary it is handed is
/// awaited — handed none, it fetches the one it was built for from the host —
/// and one the host did not serve cannot be compiled.
const compiles = async (options) => {
  const binary = await (options?.module_or_path ?? fetch(RUNTIME_URL));
  if (!binary.ok) {
    throw new TypeError("Failed to execute 'compile' on 'WebAssembly': HTTP status code is not ok");
  }
};

/// A host that has the boot shell and nothing else: the deploy after this
/// worker's has deleted its runtime binary.
const deployedOver = async (request) =>
  request === '/'
    ? new Response(SHELL_HTML, { status: 200, headers: { 'Content-Type': 'text/html' } })
    : new Response('no such file', { status: 404 });

/// The binary the worker handed `init()` on its `n`th call, as text.
const handed = async (worker, n = 0) => {
  const options = worker.inits[n];
  assert.ok(options?.module_or_path, 'init() was handed the binary to load');
  return new Uint8Array(await (await options.module_or_path).arrayBuffer());
};

/// Both binaries. The worker handles them side by side, so what it asked for and
/// what it kept is compared `sorted`.
const sorted = (urls) => [...urls].sort();
const BINARIES = sorted([RUNTIME_URL, ENGINE_URL]);

/// The engine `bridge.js` finds when `initialize()` opens the database.
const engineHandedOver = () => new Uint8Array(globalThis.__impresspressDatabaseEngine);

/// No network at all.
const offline = async () => {
  throw new TypeError('Failed to fetch');
};

test('both binaries are keyed by the hashed name the bundler gave them', () => {
  assert.match(ENGINE_URL, /^\/vendor\/sql-wasm-[0-9a-f]{8}\.wasm$/);
  assert.match(RUNTIME_URL, /^\/app_bg-[0-9a-f]{8}\.wasm$/);
});

test('installing keeps both binaries, and the app is loaded from what was kept', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ kept: false, init: compiles });

  await worker.lifecycle('install');
  assert.deepEqual(sorted(worker.runtimesKept()), BINARIES);
  assert.deepEqual(sorted(worker.network), BINARIES);

  worker.network.length = 0;
  const { response } = await worker.request(LOGIN, { method: 'POST' });
  assert.equal(await response.text(), 'from the runtime');
  assert.deepEqual(await handed(worker), RUNTIME_BYTES);
  assert.deepEqual(engineHandedOver(), ENGINE_BYTES);
  assert.deepEqual(worker.network, [], 'the host is not asked for either again');
});

test('an installed worker starts without a network', async (t) => {
  const errors = captureConsole(t);
  let engine;
  const worker = await loadWorker({
    init: compiles,
    host: offline,
    initialize: async () => {
      engine = engineHandedOver();
    }
  });

  const { response } = await worker.request('/', { mode: 'navigate' });

  assert.equal(await response.text(), 'from the runtime');
  assert.deepEqual(engine, ENGINE_BYTES, 'the engine is there when the database is opened');
  assert.deepEqual(worker.network, []);
  assert.deepEqual(errors, []);
});

test('…and one whose kept binaries have gone says so, and that nothing was erased', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ kept: false, init: compiles, host: offline });

  const { response } = await worker.request('/', { mode: 'navigate' });

  assert.equal(response.status, 503);
  assert.match(response.headers.get('Content-Type'), /^text\/html/);
  const said = await response.text();
  assert.match(said, /can't start: a part of it .*internet connection/);
  assert.match(said, /Nothing you saved here was erased/);
  assert.equal(worker.leftForBootShell().stage, 'load');
});

test('without a network, a worker that failed for another reason does not blame a missing part', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({
    host: offline,
    initialize: async () => {
      throw Object.assign(new Error('gone'), { name: 'DatabaseMissing' });
    }
  });

  const { response } = await worker.request('/', { mode: 'navigate' });

  assert.equal(response.status, 503);
  const said = await response.text();
  assert.match(said, /internet connection/);
  assert.doesNotMatch(said, /a part of it|erased/);
});

test('a restarted worker boots the runtime it kept, after a deploy deleted it from the host', async (t) => {
  const errors = captureConsole(t);
  const worker = await loadWorker({ init: compiles, host: deployedOver });

  const { response } = await worker.request('/b/auth/login', { mode: 'navigate' });

  assert.equal(await response.text(), 'from the runtime');
  assert.deepEqual(await handed(worker), RUNTIME_BYTES);
  assert.deepEqual(worker.network, []);
  assert.deepEqual(worker.posted, []);
  assert.deepEqual(worker.navigated, []);
  assert.equal(worker.leftForBootShell(), undefined);
  assert.deepEqual(errors, []);
});

test('a version whose runtime binary cannot be fetched does not install', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ kept: false, host: deployedOver });

  await assert.rejects(worker.lifecycle('install'), /could not be fetched: HTTP 404/);
  assert.deepEqual(worker.runtimesKept(), []);
});

// Both or neither: a version that took over with one of them could not start,
// and the version it replaced would be gone.
test('a version whose database engine cannot be fetched does not install', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({
    kept: false,
    host: async (url) => (url === RUNTIME_URL ? new Response(RUNTIME_BYTES) : new Response('gone', { status: 404 }))
  });

  await assert.rejects(worker.lifecycle('install'), /sql-wasm-[0-9a-f]{8}\.wasm could not be fetched: HTTP 404/);
});

test('a version installed again — a recovery’s replacement — keeps the binaries it already has', async (t) => {
  captureConsole(t);
  const worker = await loadWorker();

  await worker.lifecycle('install');

  assert.deepEqual(worker.network, []);
  assert.deepEqual(sorted(worker.runtimesKept()), BINARIES);
});

test('a version that installs says how much of what it fetches is here', async (t) => {
  captureConsole(t);
  /// What the worker says to a page that has seen `done`.
  const far = async (worker, done = 0) => {
    const answers = [];
    await worker.message({ type: 'impresspress-download', done }, [{ postMessage: (said) => answers.push({ ...said }) }]);
    return answers;
  };
  // The runtime's host stops after three bytes until it is let go.
  let goOn;
  const held = new Promise((resolve) => (goOn = resolve));
  const inPieces = async (url) => {
    const bytes = url === RUNTIME_URL ? RUNTIME_BYTES : ENGINE_BYTES;
    if (url !== RUNTIME_URL) return new Response(bytes);
    return new Response(
      new ReadableStream({
        async start(out) {
          out.enqueue(bytes.slice(0, 3));
          await held;
          out.enqueue(bytes.slice(3));
          out.close();
        }
      })
    );
  };
  const worker = await loadWorker({ kept: false, host: inPieces });
  const total = RUNTIME_BYTES.length + ENGINE_BYTES.length;
  const installed = worker.lifecycle('install');
  for (let turn = 0; turn < 100; turn += 1) await new Promise((resolve) => setImmediate(resolve));
  const sofar = 3 + ENGINE_BYTES.length;
  assert.deepEqual(await far(worker), [{ done: sofar, total }]);
  // Two pages know that much already: each is answered once, when more is here.
  const waiting = [await far(worker, sofar), await far(worker, sofar)];
  assert.deepEqual(waiting, [[], []]);
  goOn();
  await installed;
  assert.deepEqual(waiting, [[{ done: total, total }], [{ done: total, total }]]);

  // What is kept already is not part of the download.
  const again = await loadWorker({});
  await again.lifecycle('install');
  assert.deepEqual(await far(again, 1), [{ done: 0, total: 0 }]);
  for (const [gone, bytes] of [[RUNTIME_URL, RUNTIME_BYTES], [ENGINE_URL, ENGINE_BYTES]]) {
    const partly = await loadWorker({});
    await (await caches.open(RUNTIME_CACHE)).delete(gone);
    await partly.lifecycle('install');
    assert.deepEqual(await far(partly), [{ done: bytes.length, total: bytes.length }]);
  }
  // With one size unknown nothing is said to be the whole.
  const unsure = await loadWorker({ kept: false, engineSizeUnknown: true });
  await unsure.lifecycle('install');
  assert.deepEqual(await far(unsure), [{ done: total, total: 0 }]);
});

test('a version asked to take over skips waiting once more', async (t) => {
  captureConsole(t);
  const worker = await loadWorker();
  let skipped = 0;
  self.skipWaiting = async () => {
    skipped += 1;
  };
  await worker.lifecycle('install');
  await worker.message({ type: 'impresspress-activate' });
  assert.equal(skipped, 2);
});

test('activating drops the binaries other versions kept, and claims the pages', async (t) => {
  captureConsole(t);
  const worker = await loadWorker();
  const cache = await caches.open(RUNTIME_CACHE);
  await cache.put('/app_bg-00000000.wasm', new Response('the previous version’s runtime'));
  await cache.put('/vendor/sql-wasm-00000000.wasm', new Response('the previous version’s engine'));
  assert.equal(worker.runtimesKept().length, 4);

  await worker.lifecycle('activate');

  assert.deepEqual(sorted(worker.runtimesKept()), BINARIES);
  assert.equal(worker.claimed(), 1);
});

test('a worker whose kept binaries have gone loads them from the host, and keeps them', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ kept: false, init: compiles });

  const { response } = await worker.request(LOGIN, { method: 'POST' });

  assert.equal(await response.text(), 'from the runtime');
  assert.deepEqual(await handed(worker), RUNTIME_BYTES);
  assert.deepEqual(engineHandedOver(), ENGINE_BYTES);
  assert.deepEqual(sorted(worker.network), BINARIES);
  assert.deepEqual(sorted(worker.runtimesKept()), BINARIES);
});

test('…and where neither has it, the worker dies at stage load and sends the pages to the boot shell', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ kept: false, init: compiles, host: deployedOver });

  const { response } = await worker.request('/', { method: 'GET' });

  const body = await response.json();
  assert.equal(response.status, 503);
  assert.equal(body.stage, 'load');
  assert.match(body.cause, /could not be fetched: HTTP 404/);
  assert.equal(worker.leftForBootShell().stage, 'load');
  assert.deepEqual(worker.navigated, [CLIENT_URL]);
});

// Two versions can ask the host for the same runtime binary at once: a
// recovery's replacement installing while the browser restarts the old worker
// for another tab, its kept copy dropped by that recovery. Chromium's HTTP
// cache lets one request for a URL write its entry and holds a second request
// for that URL until the first has its response headers — giving up only
// after 20 seconds — so the restarted worker's start waited 20 s behind the
// install (`recovery.spec.ts` measured it). The HTTP cache has nothing to
// give these requests: the worker keeps the binary itself, in RUNTIME_CACHE,
// and a recovery's replacement is to fetch its own afresh. So neither goes
// through it.
test('the binaries are fetched past the HTTP cache, at install and when the kept copy has gone', async (t) => {
  captureConsole(t);
  const installing = await loadWorker({ kept: false });
  await installing.lifecycle('install');
  const restarted = await loadWorker({ kept: false, init: compiles });
  await restarted.request(LOGIN, { method: 'POST' });

  for (const worker of [installing, restarted]) {
    assert.deepEqual(sorted(worker.network), BINARIES);
    assert.deepEqual(
      worker.networkInits.map((init) => init?.cache),
      ['no-store', 'no-store']
    );
  }
});

// A host that falls back to its app shell for unknown paths (the dev
// sandbox's `not_found_handling = "single-page-application"`) answers a
// binary it no longer has with a 200 and an HTML page. Kept, it would be a
// version that can never load — and its `activate` would drop the binary of
// the version that worked.
test('a 200 that is another file is not kept, and the version does not install', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({
    kept: false,
    host: async () =>
      new Response('<!doctype html><title>the app shell</title>', {
        status: 200,
        headers: { 'Content-Type': 'text/html' }
      })
  });

  await assert.rejects(worker.lifecycle('install'), /is not what the host answered \(\d+ bytes, text\/html\)/);
  assert.deepEqual(worker.runtimesKept(), []);
});

// An answer without a length that breaks off looks complete.
test('a binary that was cut short is not kept, and the version does not install', async (t) => {
  captureConsole(t);
  for (const cut of BINARIES) {
    const whole = (url) => (url === RUNTIME_URL ? RUNTIME_BYTES : ENGINE_BYTES);
    const worker = await loadWorker({
      kept: false,
      host: async (url) => new Response(url === cut ? whole(url).slice(0, -1) : whole(url))
    });

    await assert.rejects(worker.lifecycle('install'), new RegExp(`${cut} is not what the host answered`));
    while (worker.runtimesKept().length === 0) await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(sorted(worker.runtimesKept()), BINARIES.filter((url) => url !== cut));
  }
});

test('the binary is kept as WebAssembly, whatever the host labelled it', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({
    kept: false,
    host: async (url) =>
      new Response(url === RUNTIME_URL ? RUNTIME_BYTES : ENGINE_BYTES, {
        status: 200,
        headers: { 'Content-Type': 'application/octet-stream' }
      })
  });

  await worker.lifecycle('install');

  const kept = worker.keptEntry(RUNTIME_URL);
  assert.deepEqual([...kept.body], [...RUNTIME_BYTES]);
  assert.deepEqual(kept.headers, [['content-type', 'application/wasm']]);
});

// A full quota must not refuse the version: the binary is on the host, and
// refusing would leave "Reset" — which erases only once its replacement is
// in — no way to free the space.
test('a full quota does not fail the install: the runtime is loaded from the host', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ kept: false, quotaFull: true, init: compiles });

  await worker.lifecycle('install');
  assert.deepEqual(worker.runtimesKept(), []);

  worker.network.length = 0;
  const { response } = await worker.request(LOGIN, { method: 'POST' });
  assert.equal(await response.text(), 'from the runtime');
  assert.deepEqual(await handed(worker), RUNTIME_BYTES);
  assert.deepEqual(sorted(worker.network), BINARIES);
});

test('a start whose kept binaries have gone and cannot be kept again goes on with the host’s', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ kept: false, putFails: true, init: compiles });

  const { response } = await worker.request(LOGIN, { method: 'POST' });

  assert.equal(await response.text(), 'from the runtime');
  assert.deepEqual(engineHandedOver(), ENGINE_BYTES);
  assert.equal(worker.leftForBootShell(), undefined);
});

// Once a version is active, a death an earlier version left for the boot
// shell is no longer anyone's to recover from: a shell opened within the
// minute it stays fresh would otherwise replace the version now in place.
test('activating drops the cause a replaced worker left for the boot shell', async (t) => {
  captureConsole(t);
  const worker = await loadWorker();
  const cache = await caches.open('__impresspress_sw_stopped');
  await cache.put('/__impresspress_sw_stopped', new Response(JSON.stringify({ reason: 'x', at: 1 })));
  assert.ok(worker.leftForBootShell());

  await worker.lifecycle('activate');

  assert.equal(worker.leftForBootShell(), undefined);
});

// Which version a worker is — dead or alive — is what the boot shell
// compares a death with (`updateUnderway` in `loader.js`).
test('a worker says which runtime it was built for, dead or alive', async (t) => {
  captureConsole(t);
  for (const runtime of [{}, { initialize: async () => { throw new Error('dead'); } }]) {
    const worker = await loadWorker(runtime);
    await worker.request('/', { method: 'GET' });
    const { port1, port2 } = new MessageChannel();
    const answer = new Promise((resolve) => {
      port1.onmessage = (event) => {
        port1.close();
        resolve(event.data);
      };
    });
    await worker.message({ type: 'impresspress-runtime' }, [port2]);
    assert.deepEqual(await answer, { runtime: RUNTIME_URL });
  }
});


// …and it never holds the lock while it starts, so a start that takes long
// holds up no tab's erase or recovery.
test('a slow start holds no lock: an erase elsewhere is not held up', async (t) => {
  captureConsole(t);
  let finishStart;
  const started = new Promise((resolve) => {
    finishStart = resolve;
  });
  const worker = await loadWorker({ initialize: () => started });

  const answered = worker.request(LOGIN, { method: 'POST' });
  while (!worker.timeline.includes('initialize')) await new Promise((resolve) => setImmediate(resolve));

  assert.equal(await worker.requestLock('__impresspress_erase', async () => 'erased'), 'erased');

  finishStart();
  assert.equal(await (await answered).response.text(), 'from the runtime');
});

// The runtime loads the app's database into memory and writes it back on
// every flush, so an erase must come BEFORE it loads, never after: whoever
// erases holds ERASE_LOCK from before the worker the erase is for even
// exists until it is done. And no worker may WAIT for that lock inside a
// request's event: the erase may be a reset's, waiting for its replacement
// to activate — which the browser does only once the worker being replaced
// is between events. So every version only looks at the lock and, while an
// erase is pending, answers without loading anything — and without dying:
// once the erase is over it loads as usual.
for (const superseded of [false, true]) {
  test(`while an erase is pending a worker loads nothing and answers that the app is being reset${superseded ? ' — a worker being replaced too' : ''}`, async (t) => {
    captureConsole(t);
    let finishErase;
    const erasePending = new Promise((resolve) => {
      finishErase = resolve;
    });
    const worker = await loadWorker({ erasePending, superseded });

    const { response } = await worker.request(LOGIN, { method: 'POST' });
    assert.equal(response.status, 503);
    assert.deepEqual(await response.json(), {
      error: 'Unavailable',
      message: 'The app is being reset. Reload the page in a moment.',
      code: 'app_resetting'
    });
    assert.deepEqual(worker.timeline, ['look __impresspress_erase'], 'it neither waited nor loaded');
    assert.equal(worker.leftForBootShell(), undefined, 'no death was reported');

    // A navigation gets the boot shell, with no cause for it.
    const navigation = await worker.request('/b/auth/login', { mode: 'navigate' });
    assert.equal(await navigation.response.text(), SHELL_HTML);
    assert.equal(worker.leftForBootShell(), undefined);

    // Not poisoned: once the erase is over, it starts as usual.
    finishErase();
    await erasePending;
    const later = await worker.request(LOGIN, { method: 'POST' });
    assert.equal(await later.response.text(), 'from the runtime');
    assert.equal(worker.timeline.at(-1), 'initialize');
    assert.ok(!worker.timeline.some((step) => step.startsWith('lock ')), 'it never waited for the lock');
  });
}

// A reset drops the kept binaries while it is in progress. A worker that asked
// the host for them again, and got none, would take the page of the reset away.
test('a start repeated after an erase loads neither binary again', async (t) => {
  captureConsole(t);
  let finishErase;
  const erasePending = new Promise((resolve) => {
    finishErase = resolve;
  });
  const worker = await loadWorker({ erasePending, init: compiles, host: offline });
  await worker.request(LOGIN, { method: 'POST' });
  await caches.delete(RUNTIME_CACHE);

  for (const during of [true, false]) {
    const { response } = await worker.request(LOGIN, { method: 'POST' });
    assert.equal(response.status, during ? 503 : 200);
    finishErase();
    await erasePending;
  }

  assert.equal(worker.inits.length, 1);
  assert.deepEqual(engineHandedOver(), ENGINE_BYTES);
  assert.deepEqual(worker.network, []);
  assert.deepEqual(worker.navigated, []);
});

test('with no erase pending a worker starts as usual, having only looked', async (t) => {
  captureConsole(t);
  const worker = await loadWorker();

  const { response } = await worker.request(LOGIN, { method: 'POST' });

  assert.equal(await response.text(), 'from the runtime');
  assert.deepEqual(worker.timeline, ['look __impresspress_erase', 'initialize']);
  assert.deepEqual(worker.initializeHeld, [[]]);
});

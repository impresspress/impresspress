// What the rendered service worker answers once its wasm runtime is dead.
//
// The incident these pin: a login `POST /b/auth/api/login` whose
// `handle_request` threw was handed to the static host, which answered an
// empty 405; the login page could only say "Something went wrong", and the
// cause was in the worker's console, which neither the person nor the agent
// driving the browser could read. See `runtimeStopped` in `sw.js.tmpl`.
//
// And what came after: a dead worker STAYS REGISTERED, so that every
// navigation in its scope still reaches it and gets the boot shell — on a
// plain file server, which answers a path only the runtime serves with its
// own 404, that is the only way the person ever sees the cause. It reports
// WHERE it failed (`stage`) beside the cause, on every road to the loader.
import test from 'node:test';
import assert from 'node:assert/strict';
import { captureConsole, CLIENT_URL, loadWorker, RUNTIME_URL, SHELL_HTML } from './harness.mjs';

const LOGIN = '/b/auth/api/login';

const trap = (message = 'unreachable executed') => async () => {
  throw new Error(message);
};

// What the answer says a reload of the page does — see `runtimeStopped`.
const RESTART = 'Reload the page to restart it; the data this browser stores for the app is kept.';
const ERASES =
  'Reloading the page may run a recovery that erases the data this browser stores for the app.';

const TRAPPED = 'error handling request: Error: unreachable executed';

// What `initialize()` rejects with when the database this browser stores
// could not be read: the error `dbInit` makes (impresspress-browser's
// `js/bridge.js`), which the runtime hands back untouched.
const UNREADABLE_MESSAGE = 'the stored database could not be read: NotReadableError: the file could not be read';
const unreadable = () => async () => {
  const error = new Error(UNREADABLE_MESSAGE);
  error.name = 'DatabaseUnreadable';
  throw error;
};
const UNREADABLE = `runtime initialize() failed: DatabaseUnreadable: ${UNREADABLE_MESSAGE}`;

// What `initialize()` rejects with when the database's migration ledger and
// the bundle disagree: the error impresspress-browser's boot makes
// (`boot::MIGRATION_REFUSED`), which the runtime hands back untouched.
const REFUSED_MESSAGE =
  'apply the admin migrations: impresspress/admin: this database has applied migrations this build does not ship (010_newer)';
const refusedMigration = () => async () => {
  const error = new Error(REFUSED_MESSAGE);
  error.name = 'MigrationRefused';
  throw error;
};
const REFUSED = `runtime initialize() failed: MigrationRefused: ${REFUSED_MESSAGE}`;

// What `initialize()` rejects with when the database this browser saved is not
// there any more: the error `dbInit` makes, its message shortened here.
const DATABASE_GONE = "The app's database is no longer in this browser's storage";
const databaseGone = () => async () => {
  const error = new Error(DATABASE_GONE);
  error.name = 'DatabaseMissing';
  throw error;
};

// What `initialize()` rejects with when the bundle offers what this runtime
// does not know (`[sandbox] offer`): the error impresspress-web makes before
// it opens the database.
const UNKNOWN_OFFER_MESSAGE =
  'this bundle\'s service worker names an offer its runtime does not know ("all" is not an offer; it is "everything" or "pages") — rebuild the bundle';
const unknownOffer = () => async () => {
  const error = new Error(UNKNOWN_OFFER_MESSAGE);
  error.name = 'OfferUnknown';
  throw error;
};
const UNKNOWN_OFFER = `runtime initialize() failed: OfferUnknown: ${UNKNOWN_OFFER_MESSAGE}`;

// What `initialize()` rejects with when the files of the site this browser
// keeps are not what was stored, and nothing is left to put them right from:
// the error impresspress-web makes (`site_runtime::SITE_UNREADABLE`). Its
// message is a sentence for whoever opened the site.
const FILES_LOST = 'The files of this site can no longer be read in this browser';
const filesLost = () => async () => {
  const error = new Error(FILES_LOST);
  error.name = 'SiteUnreadable';
  throw error;
};

// What a worker built with no sandbox ('none', the default rendering) says
// over a runtime compiled as `compiled`.
const builtFor = (compiled) =>
  `this bundle's service worker is built for sandbox mode 'none' but its runtime was compiled as '${compiled}' — rebuild the bundle`;

/// The 503, whole. Answers the death's `id`, which is the worker's to make:
/// a test checks its shape here and its constancy across roads where that
/// is the subject.
async function assertStoppedAnswer(response, cause, stage, next = RESTART) {
  assert.equal(response.status, 503);
  assert.equal(response.headers.get('content-type'), 'application/json');
  assert.equal(response.headers.get('cache-control'), 'no-store');
  const { id, ...body } = await response.json();
  assert.deepEqual(body, {
    error: 'Unavailable',
    message: `The app's runtime stopped (${cause}). ${next}`,
    code: 'runtime_stopped',
    cause,
    stage,
    runtime: RUNTIME_URL
  });
  assert.match(id, /^[0-9a-f-]{36}$/);
  return id;
}

/// The navigation was answered with the boot shell the host has at the
/// shell's path (`/` by default), and the host was asked for nothing else —
/// in particular not for the path that was navigated to, which it would
/// answer with its 404.
async function assertAnsweredWithBootShell(worker, response) {
  assert.equal(response.status, 200);
  assert.equal(response.headers.get('content-type'), 'text/html');
  assert.equal(await response.text(), SHELL_HTML);
  assert.deepEqual(worker.network, [worker.shellUrl]);
}

/// The page is left exactly as it is: not told, not navigated, nothing left
/// for a boot shell it is not going to.
function assertPageLeftAlone(worker) {
  assert.deepEqual(worker.posted, []);
  assert.deepEqual(worker.navigated, []);
  assert.equal(worker.leftForBootShell(), undefined);
}

/// Every open page is sent to the boot shell — by a navigation to its OWN
/// address, which this still-registered worker answers with the shell — with
/// the cause and the stage both ways they can arrive there.
function assertSentToBootShell(worker, cause, stage) {
  assert.equal(worker.posted.length, 1);
  const { id, ...message } = worker.posted[0];
  assert.deepEqual(message, { type: 'sw-self-destruct', reason: cause, stage, runtime: RUNTIME_URL });
  assert.deepEqual(worker.navigated, [CLIENT_URL]);
  const left = worker.leftForBootShell();
  assert.equal(left.reason, cause);
  assert.equal(left.stage, stage);
  assert.equal(left.runtime, RUNTIME_URL);
  assert.equal(typeof left.at, 'number');
  // The message and the entry are about the same death.
  assert.match(id, /^[0-9a-f-]{36}$/);
  assert.equal(left.id, id);
  return id;
}

test('a request from a page that the runtime dies on gets the cause, and the page is left alone', async (t) => {
  const errors = captureConsole(t);
  const worker = await loadWorker({ handle_request: trap() });

  const { response } = await worker.request(LOGIN, { method: 'POST' });

  await assertStoppedAnswer(response, TRAPPED, 'request');
  assert.deepEqual(worker.network, [], 'the static host must not be asked');
  assert.ok(errors.some((line) => line.includes('Error handling request')), errors.join('\n'));
  // NOT navigated, which would replace the page the answer above was for.
  assertPageLeftAlone(worker);
});

test('a dead worker stays registered, whatever killed it', async (t) => {
  captureConsole(t);
  for (const runtime of [
    { init: trap() },
    { compiledSandboxMode: 'site' },
    { initialize: trap() },
    { handle_request: trap() }
  ]) {
    for (const mode of ['cors', 'navigate']) {
      const worker = await loadWorker(runtime);
      await worker.request('/b/auth/login', { mode });
      await worker.request('/b/auth/login', { mode });
      assert.equal(worker.unregistered(), 0);
    }
  }
});

test('a poisoned worker answers later requests the same way, with the first cause', async (t) => {
  captureConsole(t);
  let calls = 0;
  const worker = await loadWorker({
    handle_request: async () => {
      calls += 1;
      throw new Error(`trap ${calls}`);
    }
  });
  await worker.request(LOGIN, { method: 'POST' });

  const api = await worker.request('/b/auth/api/signup', { method: 'POST' });
  await assertStoppedAnswer(api.response, 'error handling request: Error: trap 1', 'request');
  assert.equal(calls, 1, 'a dead runtime is not called again');
  assert.deepEqual(worker.network, []);
  assertPageLeftAlone(worker);

  // The reload the answer speaks of — or any other navigation in scope, to a
  // path only the runtime served — is answered with the boot shell, which is
  // left the cause and the stage.
  const navigation = await worker.request('/b/products/', { mode: 'navigate' });
  await assertAnsweredWithBootShell(worker, navigation.response);
  assert.equal(worker.leftForBootShell().reason, 'error handling request: Error: trap 1');
  assert.equal(worker.leftForBootShell().stage, 'request');
  assert.equal(calls, 1);
});

// The harness's host is a plain file server: it has the shell at `/` and a
// 404 for `/b/auth/login`. Handing it the navigation — which is what this did
// before — gets the 404, the shell never loads, and the cause is never shown.
test('a navigation the runtime dies on is answered with the boot shell, whatever the host does with unknown paths', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ handle_request: trap() });

  const { response } = await worker.request('/b/auth/login', { mode: 'navigate' });

  await assertAnsweredWithBootShell(worker, response);
  assertSentToBootShell(worker, TRAPPED, 'request');
});

test('a deep link opened after the runtime failed to start gets the boot shell too', async (t) => {
  captureConsole(t);
  let starts = 0;
  const worker = await loadWorker({
    initialize: async () => {
      starts += 1;
      throw new Error('migration 0007 failed');
    }
  });
  await worker.request('/', { method: 'GET' });
  worker.network.length = 0;

  const { response } = await worker.request('/b/products/42', { mode: 'navigate' });

  await assertAnsweredWithBootShell(worker, response);
  assert.equal(worker.leftForBootShell().stage, 'initialize');
  assert.equal(starts, 1, 'this instance does not try the runtime again');
});

// An app that keeps a landing page of its own at `/` serves its shell
// elsewhere and says so (`[app] shell_path = "/chat"`, rendered into
// `SW_JS_SHELL`). The dead worker fetches the shell from THERE — never the
// landing page, which loads no loader, so no recovery would ever run — for a
// navigation to the shell's own path and to any other page alike.
test('a worker whose shell is not at `/` answers a dead-runtime navigation with the shell from its path', async (t) => {
  captureConsole(t);
  for (const pathname of ['/chat', '/b/auth/login']) {
    const worker = await loadWorker({ handle_request: trap() }, { variable: 'SW_JS_SHELL' });
    assert.equal(worker.shellUrl, '/chat');

    const { response } = await worker.request(pathname, { mode: 'navigate' });

    await assertAnsweredWithBootShell(worker, response);
    assert.deepEqual(worker.network, ['/chat'], pathname);
  }
  // The landing page itself is on the bypass list: the worker leaves it to
  // the host, dead runtime or not.
  const worker = await loadWorker({ handle_request: trap() }, { variable: 'SW_JS_SHELL' });
  const { response } = await worker.request('/', { mode: 'navigate' });
  assert.equal(response, undefined);
});

// The default rendering's shell is at `/`.
test('a worker built with no shell path fetches the shell from `/`', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ handle_request: trap() });
  assert.equal(worker.shellUrl, '/');

  const { response } = await worker.request('/chat', { mode: 'navigate' });

  await assertAnsweredWithBootShell(worker, response);
  assert.deepEqual(worker.network, ['/']);
});

test('the shell answer is a document of its own, not the host’s response handed on', async (t) => {
  captureConsole(t);
  // A host that answers `/` by redirecting gives a response marked
  // `redirected`, which a browser refuses as the answer to a navigation.
  const fromHost = new Response(SHELL_HTML, { status: 200, headers: { 'Content-Type': 'text/html' } });
  Object.defineProperty(fromHost, 'redirected', { value: true });
  const worker = await loadWorker({ handle_request: trap(), host: async () => fromHost });

  const { response } = await worker.request('/b/auth/login', { mode: 'navigate' });

  assert.notEqual(response, fromHost);
  assert.equal(response.redirected, false);
  assert.equal(await response.text(), SHELL_HTML);
});

test('a host with no shell at its address is passed on as it answered', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({
    handle_request: trap(),
    host: async () => new Response('no such file', { status: 404 })
  });

  const { response } = await worker.request('/b/auth/login', { mode: 'navigate' });

  assert.equal(response.status, 404);
  assert.equal(await response.text(), 'no such file');
});

// The last sentence of the answer says what a reload does, and it follows
// the same gate as the loader's recovery: only a failure of `initialize()`
// on the data it read (stage `initialize`, not `open`), in a build rendered
// to erase, costs data.
test('the answer says what a reload will do, and erasing is said only where it happens', async (t) => {
  captureConsole(t);
  const post = (worker) => worker.request(LOGIN, { method: 'POST' });
  const cases = [
    [{ handle_request: trap() }, TRAPPED, 'request'],
    [{ init: trap() }, 'wasm module load failed: Error: unreachable executed', 'load'],
    [{ initialize: trap() }, 'runtime initialize() failed: Error: unreachable executed', 'initialize'],
    [{ initialize: unreadable() }, UNREADABLE, 'open'],
    [{ compiledSandboxMode: 'workspace' }, builtFor('workspace'), 'build']
  ];
  for (const [runtime, cause, stage] of cases) {
    for (const wipe of [false, true]) {
      const worker = await loadWorker(runtime, { wipe });
      const next = wipe && stage === 'initialize' ? ERASES : RESTART;
      await assertStoppedAnswer((await post(worker)).response, cause, stage, next);
    }
  }
});

test('a runtime that fails to initialize answers with the cause and sends the pages to the boot shell', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ initialize: trap('migration 0007 failed') });
  const cause = 'runtime initialize() failed: Error: migration 0007 failed';

  // The boot shell's probe is the usual first request: not a navigation.
  const { response } = await worker.request('/', { method: 'GET' });

  await assertStoppedAnswer(response, cause, 'initialize');
  assertSentToBootShell(worker, cause, 'initialize');
});

// A database that could not be read is not one found unusable: nothing was
// learned about it, so it is stage `open`, which no recovery erases for —
// in a build rendered to erase on recovery too.
test('a database that could not be read stops the worker at stage `open`, and erases nothing', async (t) => {
  captureConsole(t);
  for (const wipe of [false, true]) {
    const worker = await loadWorker({ initialize: unreadable() }, { wipe });

    const { response } = await worker.request('/', { method: 'GET' });

    await assertStoppedAnswer(response, UNREADABLE, 'open', RESTART);
    assertSentToBootShell(worker, UNREADABLE, 'open');
    assert.equal(worker.leftForBootShell().stage, 'open');
  }
});

// The two failures whose cause is a sentence for the person who opened the
// site. It is passed on as it is, on every road, and a reload is said to lead
// to a choice: it neither restarts nor erases anything, whatever the build.
for (const [what, initialize, sentence] of [
  ['files that can no longer be read', filesLost, FILES_LOST],
  ['a database that is gone', databaseGone, DATABASE_GONE]
]) {
  test(`${what}: the worker stops at stage \`content\`, in words for the person`, async (t) => {
    captureConsole(t);
    for (const wipe of [false, true]) {
      const worker = await loadWorker({ initialize: initialize() }, { wipe });

      const { response } = await worker.request('/', { method: 'GET' });

      assert.equal(response.status, 503);
      const { message, code, cause, stage } = await response.json();
      assert.equal(
        message,
        `${sentence}. Reload the page to see what you can do; the data this browser stores for the app is kept.`
      );
      assert.deepEqual({ code, cause, stage }, { code: 'runtime_stopped', cause: sentence, stage: 'content' });
      assertSentToBootShell(worker, sentence, 'content');
    }
  });
}

// The `open` stage rests on the error's `name`, which `dbInit` sets, not on
// its text: an initialize() failure whose message happens to say
// "DatabaseUnreadable" is still stage `initialize`.
test('the open stage comes from the error’s name, not its message', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ initialize: trap(`DatabaseUnreadable: ${UNREADABLE_MESSAGE}`) });

  await worker.request('/', { method: 'GET' });

  assert.equal(worker.leftForBootShell().stage, 'initialize');
});

// A migration the runtime refused is the code's verdict against the record
// of what ran, not a finding about the data: stage `migration`, which no
// recovery erases for — in a build rendered to erase on recovery too, where
// a database started afresh would run the refused migration cleanly and hide
// the error.
test('a refused migration stops the worker at stage `migration`, and erases nothing', async (t) => {
  captureConsole(t);
  for (const wipe of [false, true]) {
    const worker = await loadWorker({ initialize: refusedMigration() }, { wipe });

    const { response } = await worker.request('/', { method: 'GET' });

    await assertStoppedAnswer(response, REFUSED, 'migration', RESTART);
    assertSentToBootShell(worker, REFUSED, 'migration');
  }
});

// An offer the runtime does not know is a bundle put together wrong, found
// before the database is opened: stage `build`, like a runtime of another
// sandbox mode, which no recovery erases for.
test('an offer the runtime does not know stops the worker at stage `build`, and erases nothing', async (t) => {
  captureConsole(t);
  for (const wipe of [false, true]) {
    const worker = await loadWorker({ initialize: unknownOffer() }, { wipe });

    const { response } = await worker.request('/', { method: 'GET' });

    await assertStoppedAnswer(response, UNKNOWN_OFFER, 'build', RESTART);
    assertSentToBootShell(worker, UNKNOWN_OFFER, 'build');
  }
});

// Like `open`, the `migration` stage rests on the error's name, not its text.
test('the migration stage comes from the error’s name, not its message', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ initialize: trap(`MigrationRefused: ${REFUSED_MESSAGE}`) });

  await worker.request('/', { method: 'GET' });

  assert.equal(worker.leftForBootShell().stage, 'initialize');
});

test('a wasm module that fails to load does the same, as its own stage', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ init: trap('Failed to fetch') });
  const cause = 'wasm module load failed: Error: Failed to fetch';

  const { response } = await worker.request('/', { method: 'GET' });

  await assertStoppedAnswer(response, cause, 'load');
  assertSentToBootShell(worker, cause, 'load');
});

// A worker built for one sandbox mode over a runtime compiled as another is a
// bundle assembled from the wrong runtime. It is found before `initialize()`
// is ever called — so before anything opens the database — and reported as
// stage `build`, which no recovery erases data for: nothing about the data
// is in question, and only a rebuild fixes it.
test('a runtime compiled for another sandbox mode is never initialized', async (t) => {
  captureConsole(t);
  for (const wipe of [false, true]) {
    let initialized = 0;
    const worker = await loadWorker(
      {
        compiledSandboxMode: 'site',
        initialize: async () => {
          initialized += 1;
        }
      },
      { wipe }
    );
    const cause = builtFor('site');

    const { response } = await worker.request('/', { method: 'GET' });

    assert.equal(initialized, 0, 'initialize() must not be called over the wrong runtime');
    assert.ok(!worker.timeline.includes('initialize'));
    // Asked once, after the module was loaded — the binding only exists then.
    assert.deepEqual(worker.modeChecks, [1]);
    // The cause names both modes, and the answer promises no erase even in a
    // build rendered to erase.
    assert.match(cause, /'none'.*'site'/);
    await assertStoppedAnswer(response, cause, 'build', RESTART);
    assertSentToBootShell(worker, cause, 'build');

    // Poisoned: a later request neither asks again nor initializes.
    await worker.request(LOGIN, { method: 'POST' });
    assert.equal(initialized, 0);
    assert.deepEqual(worker.modeChecks, [1]);
  }
});

// The stage is stated by the code that caught the failure, never read back
// out of the text: a request-stage error whose message happens to quote the
// initialize failure's wording is still a request-stage error.
test('the stage does not come from the wording of the cause', async (t) => {
  captureConsole(t);
  const worker = await loadWorker(
    { handle_request: trap('runtime initialize() failed: not really') },
    { wipe: true }
  );

  const { response } = await worker.request(LOGIN, { method: 'POST' });

  const body = await response.json();
  assert.equal(body.stage, 'request');
  assert.ok(body.message.endsWith(RESTART), body.message);
});

// One death, one stamp: made when the worker is poisoned and repeated on
// every road and every later answer, so that however many tabs are told,
// they can tell it is the same failure — and only one of them recovers.
test('every road carries the same death id, however often it is taken', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ initialize: trap('migration 0007 failed') });
  const cause = 'runtime initialize() failed: Error: migration 0007 failed';

  const first = await assertStoppedAnswer(
    (await worker.request('/', { method: 'GET' })).response,
    cause,
    'initialize'
  );
  const told = assertSentToBootShell(worker, cause, 'initialize');
  assert.equal(told, first);

  // Later: another tab's navigation, another request. `at` on the entry is
  // when it was left and moves; the death's id does not.
  const firstLeft = worker.leftForBootShell().at;
  await new Promise((resolve) => setTimeout(resolve, 5));
  await worker.request('/b/products/', { mode: 'navigate' });
  const left = worker.leftForBootShell();
  assert.equal(left.id, first);
  assert.ok(left.at > firstLeft, 'the entry is dated when it was left');
  const again = await assertStoppedAnswer(
    (await worker.request(LOGIN, { method: 'POST' })).response,
    cause,
    'initialize'
  );
  assert.equal(again, first);

  // And another worker's death is another death.
  const other = await loadWorker({ initialize: trap('migration 0007 failed') });
  const { id } = await (await other.request('/', { method: 'GET' })).response.json();
  assert.notEqual(id, first);
});

test('a shell that asks to be controlled is claimed', async (t) => {
  captureConsole(t);
  const worker = await loadWorker();

  await worker.message({ type: 'impresspress-claim' });
  assert.equal(worker.claimed(), 1);

  await worker.message({ type: 'something-else' });
  assert.equal(worker.claimed(), 1);
});

test('a client that refuses to be navigated is a warning, not an unhandled rejection', async (t) => {
  captureConsole(t);
  const warned = [];
  t.mock.method(console, 'warn', (...args) => warned.push(args.map(String).join(' ')));
  const unhandled = [];
  const onUnhandled = (reason) => unhandled.push(reason);
  process.on('unhandledRejection', onUnhandled);
  t.after(() => process.off('unhandledRejection', onUnhandled));
  const worker = await loadWorker({
    initialize: trap(),
    navigate: () => Promise.reject(new TypeError('not the active worker'))
  });

  await worker.request('/', { method: 'GET' });
  await new Promise((resolve) => setImmediate(resolve));

  assert.deepEqual(unhandled, []);
  assert.ok(warned.some((line) => line.includes('not the active worker')), warned.join('\n'));
});

test('a long cause is cut, not sent whole', async (t) => {
  captureConsole(t);
  const worker = await loadWorker({ handle_request: trap('x'.repeat(5000)) });

  const { response } = await worker.request(LOGIN, { method: 'POST' });
  const { message, cause } = await response.json();

  assert.ok(message.endsWith(`…). ${RESTART}`), message);
  assert.ok(message.length < 440, `message is ${message.length} characters`);
  assert.ok(cause.endsWith('…') && cause.length < 320, `cause is ${cause.length} characters`);
});

test('a working runtime still answers, and a bypassed request is still left alone', async (t) => {
  captureConsole(t);
  const worker = await loadWorker();

  const handled = await worker.request(LOGIN, { method: 'POST' });
  assert.equal(await handled.response.text(), 'from the runtime');

  const bypassed = await worker.request('/loader.js');
  assert.equal(bypassed.response, undefined, 'the worker must not answer a bypassed path');
});

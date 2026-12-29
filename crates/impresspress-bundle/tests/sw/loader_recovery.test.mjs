// What the rendered boot loader does with a dead runtime, and with one that
// has not answered.
//
// Five things here guard something that cannot be taken back or that never
// ends: nothing ERASES the app's local data but a button a person presses; a
// recovery acts only on a cause that is about this load, and runs by itself at
// most once per failure (so the cause stays on screen instead of looping) and
// once per death across tabs (so one
// tab does not undo another's); a boot probe the runtime dies on must not be
// mistaken for a boot that worked; and a start that is only slow must not be
// killed by the page waiting for it.
//
// A recovery replaces the worker IN PLACE — it registers the same script
// under a new URL over the live registration — and then boots on the same
// document. Nothing is unregistered and nothing navigates until the app has
// answered a probe.
//
// Every road into a recovery, and what it does to local data (OPFS):
//
//   reported by the worker — its `sw-self-destruct` message (the breaker),
//   the cause it left in Cache Storage, or its 503 to the boot probe —
//     with stage `load`, `build`, `open`,
//       `migration`, `start` or `request`       restarts once, keeps data
//     with stage `content`                      the stopped screen, keeps data
//     with no stage, or one not known           restarts once, keeps data
//     for a death another tab recovered from    nothing replaced or erased
//     while an update has installed a newer version, or already put one in
//                                               nothing replaced or erased:
//                                               the update owns it
//     while an update's install fails           restarts once, as above
//     and the replacement cannot be brought in  the stopped screen, and the
//                                               death is not on record
//   a cause entry or breaker that is stale, undated or malformed   no recovery
//   the boot probe ran out of time (either branch)       waits; asks; keeps data
//   the worker does not take the page                    asks; keeps data
//   the boot probe could not be made (it threw)          no recovery; asks again
//   the worker could not be registered                   the stopped screen
//   the host does not answer for the worker              the app on the version
//                                               in place, unless that one is
//                                               dead; else says so; keeps data
//   a step fails after a button                          the stopped screen
//   "Try again" on the stopped screen                    keeps data
//   "Keep waiting" / "Restart it" on the waiting screen  keep data
//   "Reset local data and reload"                        the person's choice: erases
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  BREAKER,
  ERASE_LOCK,
  loadShell,
  NEW_RUNTIME,
  OLD_RUNTIME,
  MODEL_CACHES,
  NON_ROOT_SHELL,
  ORIGIN,
  SHELL_IS_BOOT,
  RECOVERED_CACHE,
  RECOVERY_DONE,
  RECOVERY_LOCK,
  RUNTIME_CACHE,
  SEEDED_CACHES,
  STOP_CACHE,
  stoppedResponse
} from './loader_harness.mjs';

const NOW = 1_000_000;
const CAUSE = 'runtime initialize() failed: Error: migration 0007 failed';
const STOPPED = `The app's runtime stopped: ${CAUSE}`;
const KEEPING = `${STOPPED} — restarting it; the data stored locally in this browser is kept…`;
// The script URL a recovery registers its replacement under.
const REPLACEMENT = `/sw.js?recovery=${NOW}`;
const DEATH = { id: '0f8fad5b-d9cb-469f-a165-70867728950e' };

// The steps of an erase of the one file there is.
const ERASED = ['create impresspress.erasing', 'erase app.sqlite', 'erase impresspress.erasing'];
// What a reset empties once that is done.
const CLEARED = ['clear localStorage', 'clear sessionStorage'];
// The breaker as the loader writes it: what the worker reported, and when
// this page was told. A report with no death id is held as `''`.
const breaker = (cause, stage, { id = '', at = NOW } = {}) =>
  JSON.stringify({ cause, stage: typeof stage === 'string' ? stage : '', id, runtime: '', at });
const left = (stage, at = NOW - 2_000, death = {}) => ({ reason: CAUSE, stage, at, ...death });
const sessionOf = (shell) => Object.fromEntries(shell.session.map);

/// The page has two buttons, and both can be pressed.
function assertChoices(shell) {
  for (const id of ['impresspress-retry', 'impresspress-reset']) {
    assert.ok(shell.stuck(id), `${id} is shown`);
    assert.equal(shell.stuck(id).disabled, false, `${id} can be pressed`);
  }
}

/// The worker was replaced in place — by the automatic recovery, or by a
/// button: nothing unregistered, the app's own caches dropped and every other
/// cache left (`caches`: the model weights the engines keep, and the record
/// of deaths), the replacement registered under a new script URL, and what
/// was done noted. The local data is kept.
function assertReplaced(shell, { automatic = true, caches = MODEL_CACHES } = {}) {
  if (automatic) assert.ok(shell.statusLines.includes(KEEPING), shell.statusLines);
  assert.deepEqual(shell.written(RECOVERY_DONE).slice(-1), ['restarted']);
  assert.equal(shell.unregistered(), 0, 'a dead worker is replaced, never unregistered');
  assert.deepEqual(shell.cacheNames(), caches);
  assert.equal(shell.registeredUrls.filter((url) => url === REPLACEMENT).length, 1);
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
}

/// …and, the app having answered the probe that follows on the same
/// document, the recovery is over and the page has gone to `to`: its own
/// address (a reload) when `to` is `null`.
function assertEntered(shell, to = null) {
  assert.equal(shell.session.getItem(RECOVERY_DONE), null, 'the app answered: the recovery is over');
  if (to === null) {
    assert.equal(shell.probes[shell.probes.length - 1].url, shell.location.href);
    assert.equal(shell.location.reloads, 1);
    assert.deepEqual(shell.location.replaced, []);
  } else {
    assert.equal(shell.probes[shell.probes.length - 1].url, to);
    assert.deepEqual(shell.location.replaced, [to]);
    assert.equal(shell.location.reloads, 0);
  }
}

/// Nothing was done to the worker, the caches or the data, and the page went
/// nowhere.
function assertUntouched(shell) {
  assert.equal(shell.unregistered(), 0);
  assert.ok(!shell.registeredUrls.includes(REPLACEMENT), 'no replacement was registered');
  assert.deepEqual(shell.cacheNames(), SEEDED_CACHES);
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.deepEqual(shell.location.replaced, []);
  assert.equal(shell.location.reloads, 0);
}

/// An ordinary boot: nothing recovered, nothing erased.
function assertBootedNormally(shell) {
  assert.deepEqual(shell.registeredUrls, ['/sw.js']);
  assert.equal(shell.unregistered(), 0);
  assert.deepEqual(shell.written(RECOVERY_DONE), []);
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.equal(shell.stuck('impresspress-stopped-cause'), null);
  assert.equal(shell.probes.length, 1);
  assert.equal(shell.location.reloads, 1);
}

// ---------------------------------------------------------------------------
// An insecure page
// ---------------------------------------------------------------------------

test('an insecure page says to use https or localhost, and touches nothing', async () => {
  // A browser offers no service worker to a page that is not a secure
  // context, so the shell must say that rather than blame the browser — and
  // must not reach for a worker, a cause or the local data on the way.
  const shell = loadShell({ stop: left('start'), now: NOW, secure: false });
  await shell.booted;

  assert.equal(shell.statusLines.length, 1, String(shell.statusLines));
  assert.match(shell.statusLines[0], /only runs over https or on localhost/);
  assert.ok(shell.statusLines[0].includes(`${ORIGIN} is not one`), shell.statusLines[0]);
  assert.equal(shell.registered(), 0);
  assert.deepEqual(shell.events, []);
  assert.deepEqual(shell.probes, []);
  assert.equal(shell.location.reloads, 0);
});

// ---------------------------------------------------------------------------
// No start erases
// ---------------------------------------------------------------------------

// A recovery drops the caches that are the app's — the runtime binary the
// worker kept, any stop cause still left — BY NAME, and nothing else: the
// model weights the page engines' libraries keep in Cache Storage (WebLLM,
// transformers.js) are hundreds of MB to several GB, and no runtime failure
// is fixed by downloading them again. (The cause this load
// acted on is gone before `dropCaches` runs —
// `takeStopCause` deletes it as it reads it — so the stop-cause drop is
// checked by the next test.)
test('a recovery drops the app’s own caches by name and keeps the model weights', async () => {
  const shell = loadShell({ stop: left('start'), now: NOW });
  await shell.booted;

  assertReplaced(shell);
  for (const name of MODEL_CACHES) {
    assert.ok(shell.cacheNames().includes(name), `${name} survived the recovery`);
  }
  assert.ok(!shell.cacheNames().includes(RUNTIME_CACHE), 'the kept runtime binary was dropped');
});

// A cause the dead worker leaves AFTER this load read its own — another of
// its navigations failed while the stopped screen was up — is about the
// death this recovery replaces the worker for. `dropCaches` drops it under
// RECOVERY_LOCK; left in place, the next tab's shell would read it once the
// lock is let go and replace the replacement.
test('a recovery drops a stop cause the dead worker left after this load read its own', async () => {
  const shell = loadShell({
    path: '/b/auth/login',
    stop: left('request', NOW),
    now: NOW,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await shell.booted;
  assert.ok(shell.stuck('impresspress-retry'), 'the stopped screen is up');
  assert.ok(!shell.cacheNames().includes(STOP_CACHE), 'the cause this load acted on was consumed');

  shell.leaveCause(left('request', NOW));
  await shell.stuck('impresspress-retry').click();

  assert.ok(!shell.cacheNames().includes(STOP_CACHE), 'the cause left since was dropped');
  for (const name of MODEL_CACHES) {
    assert.ok(shell.cacheNames().includes(name), `${name} survived the recovery`);
  }
});

// Whatever stopped the runtime, a start keeps what is stored. Most of these
// say nothing about it: a module that could not be
// fetched is a network blip or a deploy in progress, a runtime compiled for
// another sandbox mode than its worker is a build defect found before
// `initialize()` opened anything, a database that could not be read was never
// looked at, a migration the runtime refused is the code's verdict against
// the record of what ran, and a runtime that died on a request had started on
// that data. A start that failed on the data
// (`start`; `initialize` from a worker of an earlier build) can mean that it is
// not what this build can use, and as well that the build is wrong or the
// storage full. Whether it goes is the person's to say.
for (const [name, stage] of [
  ['the wasm module could not be loaded (`load`)', 'load'],
  ['the runtime was compiled for another sandbox mode (`build`)', 'build'],
  ['the database could not be read (`open`)', 'open'],
  ['the runtime refused a migration (`migration`)', 'migration'],
  ['a started runtime died on a request (`request`)', 'request'],
  ['the start failed after the database was read (`start`)', 'start'],
  ['a worker of an earlier build says the same (`initialize`)', 'initialize'],
  ['the worker gave no stage', undefined],
  ['the worker gave a stage this build does not know', 'INITIALIZE'],
  ['the stage is not a string', { initialize: true }]
]) {
  test(`the data is kept when ${name} — on every road`, async () => {
    const viaEntry = loadShell({ stop: left(stage), now: NOW });
    await viaEntry.booted;
    assertReplaced(viaEntry);

    const viaBreaker = loadShell({
      session: { [BREAKER]: breaker(CAUSE, stage) },
      now: NOW
    });
    await viaBreaker.booted;
    assertReplaced(viaBreaker);

    // The 503 to the boot probe: this load sets the breaker, the next acts.
    const probing = loadShell({ probe: stoppedResponse(CAUSE, stage), now: NOW });
    await probing.booted;
    assert.deepEqual(probing.opfs(), ['app.sqlite']);
    assert.deepEqual(probing.registeredUrls, ['/sw.js']);
    const viaProbe = loadShell({ session: sessionOf(probing), now: NOW });
    await viaProbe.booted;
    assertReplaced(viaProbe);
  });
}

// ---------------------------------------------------------------------------
// The cause entry and the breaker: about this load, read once
// ---------------------------------------------------------------------------

// Each of these is an entry that cannot be shown to be about THIS load; each
// must leave everything untouched.
for (const [name, stop] of [
  ['older than a minute', { reason: CAUSE, stage: 'start', at: NOW - 60_001 }],
  ['with no timestamp', { reason: CAUSE, stage: 'start' }],
  ['with a timestamp that is not a number', { reason: CAUSE, stage: 'start', at: String(NOW) }],
  ['from the future', { reason: CAUSE, stage: 'start', at: NOW + 1 }],
  ['that is not an object', null]
]) {
  test(`a cause ${name} is discarded, not acted on`, async () => {
    const shell = loadShell({ stop, now: NOW });
    await shell.booted;

    assertBootedNormally(shell);
    // Discarded, so it is not there to be misread by the next load either.
    assert.ok(!shell.cacheNames().includes(STOP_CACHE));
  });
}

test('the age window is inclusive at both ends', async () => {
  for (const at of [NOW, NOW - 60_000]) {
    const shell = loadShell({ stop: left('start', at), now: NOW });
    await shell.booted;
    assertReplaced(shell);
  }
});

test('a cause is read once: the entry is gone after the load that took it', async () => {
  // On the stopped screen, which deletes nothing else.
  const shell = loadShell({
    stop: left('start', NOW),
    now: NOW,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await shell.booted;

  assert.deepEqual(shell.cacheNames(), SEEDED_CACHES);
});

// The breaker is this tab's own note, and like the entry it is about the load
// that follows it. One that was never followed by a shell load — the worker's
// navigation failed, the tab sat there — must not be acted on by some shell
// load hours later.
for (const [name, value] of [
  ['that this script did not write', 'not json'],
  ['from before breakers were dated', JSON.stringify({ cause: CAUSE, stage: 'start' })],
  ['older than a minute', breaker(CAUSE, 'start', { at: NOW - 60_001 })],
  ['from the future', breaker(CAUSE, 'start', { at: NOW + 1 })]
]) {
  test(`a breaker ${name} is discarded, not acted on`, async () => {
    const shell = loadShell({ session: { [BREAKER]: value }, now: NOW });
    await shell.booted;

    assertBootedNormally(shell);
    assert.equal(shell.session.getItem(BREAKER), null);
  });
}

// ---------------------------------------------------------------------------
// The worker's other two roads
// ---------------------------------------------------------------------------

test('what the worker posts to a listening shell is what the next load acts on', async () => {
  const first = loadShell({ probe: () => new Promise(() => {}) });
  // Registered before the probe; give boot() the turns to get there.
  await new Promise((resolve) => setImmediate(resolve));
  first.post({ type: 'sw-self-destruct', reason: CAUSE, stage: 'start' });
  assert.equal(first.session.getItem(BREAKER), breaker(CAUSE, 'start'));

  const next = loadShell({ session: sessionOf(first), now: NOW });
  await next.booted;
  assertReplaced(next);
  assert.equal(next.session.getItem(BREAKER), null, 'the breaker is consumed');
});

test('a probe the runtime dies on is not a boot that worked', async () => {
  // sw.js answers the probe 503 and navigates nobody. Going on as if it had
  // worked would land on the shell, probe and get the same answer — forever.
  const shell = loadShell({ probe: stoppedResponse(CAUSE, 'start'), now: NOW });
  await shell.booted;

  assert.equal(shell.session.getItem(BREAKER), breaker(CAUSE, 'start'));
  // A reload: the dead worker is still registered and answers it with this
  // shell, whatever the static host has at this address.
  assert.equal(shell.location.reloads, 1);
  assert.deepEqual(shell.location.replaced, []);
  assert.deepEqual(shell.written(RECOVERY_DONE), []);
  assert.deepEqual(shell.registeredUrls, ['/sw.js'], 'nothing is recovered on this load');
  assert.deepEqual(shell.opfs(), ['app.sqlite']);

  // The load that reload starts recovers — and when the replacement's probe
  // dies the same way, the recovery stays spent…
  const second = loadShell({
    session: sessionOf(shell),
    probe: stoppedResponse(CAUSE, 'start'),
    now: NOW
  });
  await second.booted;
  assertReplaced(second);
  assert.equal(second.session.getItem(RECOVERY_DONE), 'restarted', 'a dead probe does not reset the guard');
  assert.equal(second.location.reloads, 1);

  // …so the third load stops with the cause instead of going round.
  const third = loadShell({ session: sessionOf(second), now: NOW });
  await third.booted;
  assert.equal(third.stuck('impresspress-stopped-cause').textContent, STOPPED);
  assert.deepEqual(third.location.replaced, []);
  assert.equal(third.location.reloads, 0);
  assert.deepEqual(third.registeredUrls, []);
});

test('a 503 that is not the worker’s stopped-runtime answer is an ordinary answer', async () => {
  const shell = loadShell({
    probe: new Response(JSON.stringify({ error: 'Unavailable', message: 'busy' }), { status: 503 })
  });
  await shell.booted;

  assert.equal(shell.session.getItem(BREAKER), null);
  assert.equal(shell.location.reloads, 1, 'the ordinary reload into the app');
});

test('once the app answers a probe, the next failure gets its own recovery', async () => {
  const shell = loadShell({ session: { [RECOVERY_DONE]: 'restarted' } });
  await shell.booted;

  assert.equal(shell.session.getItem(RECOVERY_DONE), null);
  assert.equal(shell.location.reloads, 1);
});

// ---------------------------------------------------------------------------
// The stopped screen: the recovery has been spent
// ---------------------------------------------------------------------------

const RESTART_FAILED = "Restarting it didn't help.";
const ERASE_NOT_DONE =
  "The data stored locally in this browser could not be erased, and restarting didn't help.";
const OFFER_KEEPS =
  'You can try again, which keeps the data stored locally in this browser, or reset, which erases it. Both start the app from its first page. Any AI models already downloaded are kept.';
// Said where the database could not be read, before what the buttons do:
// that is what a private window of Safari ends on.
const NORMAL_WINDOW = 'If this is a private window, open the page in a normal one.';

// Every stage, and each recovery that can have been spent. The first sentence is
// about what was actually done; the second about what the buttons do.
for (const { spent, stage, tried, offer = OFFER_KEEPS } of [
  { spent: 'restarted', stage: 'request', tried: RESTART_FAILED },
  { spent: 'restarted', stage: 'load', tried: RESTART_FAILED },
  { spent: 'restarted', stage: 'build', tried: RESTART_FAILED },
  { spent: 'restarted', stage: 'open', tried: RESTART_FAILED, offer: `${NORMAL_WINDOW} ${OFFER_KEEPS}` },
  { spent: 'restarted', stage: 'migration', tried: RESTART_FAILED },
  { spent: 'restarted', stage: 'start', tried: RESTART_FAILED },
  { spent: 'restarted', stage: 'initialize', tried: RESTART_FAILED },
  { spent: 'erase-failed', stage: 'start', tried: ERASE_NOT_DONE }
]) {
  test(`a second failure stops on the cause and waits (${stage} after ${spent})`, async () => {
    const stuck = () =>
      loadShell({
        path: '/b/auth/login',
        stop: left(stage, NOW),
        now: NOW,
        session: { [RECOVERY_DONE]: spent }
      });

    const shell = stuck();
    await shell.booted;
    assert.equal(shell.stuck('impresspress-stopped-title').textContent, "Kiln & Co couldn't start");
    assert.equal(shell.stuck('impresspress-stopped-cause').textContent, STOPPED);
    assert.equal(shell.stuck('impresspress-stopped-next').textContent, `${tried} ${offer}`);
    assert.equal(shell.stuck('impresspress-retry').textContent, 'Try again');
    assert.equal(shell.stuck('impresspress-reset').textContent, 'Reset local data and reload');
    // Nothing happens by itself: no reload, no erase, no registration.
    assertUntouched(shell);
    assert.deepEqual(shell.registeredUrls, []);

    // The retry is the recovery for this failure, by choice this time — and
    // it goes on to the app's boot URL, not back to this page: one return to
    // it has already failed.
    await shell.stuck('impresspress-retry').click();
    assertReplaced(shell, { automatic: false });
    assertEntered(shell, `${ORIGIN}/`);

    // "Reset" erases whatever the failure, and keeps nothing
    // of this tab's state — but the model weights are not the app's state,
    // and stay.
    const other = stuck();
    await other.booted;
    await other.stuck('impresspress-reset').click();
    assert.deepEqual(other.opfs(), []);
    assert.ok(!other.cacheNames().includes(RUNTIME_CACHE));
    assert.deepEqual(other.cacheNames().filter((name) => MODEL_CACHES.includes(name)), MODEL_CACHES);
    assert.equal(other.unregistered(), 0);
    assert.deepEqual(other.registeredUrls, [REPLACEMENT]);
    assert.deepEqual(other.location.replaced, [`${ORIGIN}/`]);
    assert.equal(other.session.map.size, 0);
  });
}

// The files of the site this browser keeps are not what was stored, and there
// is nothing left to put them right from. A restart would find the same, so
// the person is asked at once, in the worker's own words:
// what else is stored may well be good, so nothing is erased unless they reset.
const FILES_LOST = 'The files of this site can no longer be read in this browser';
test('files that can no longer be read are shown at once', async () => {
  const lost = (session = {}) =>
    loadShell({
      path: '/b/dev',
      stop: { ...left('content', NOW), reason: FILES_LOST },
      now: NOW,
      session
    });
  const assertAsked = (shell, next) => {
    assert.equal(shell.stuck('impresspress-stopped-title').textContent, "Kiln & Co couldn't start");
    assert.equal(shell.stuck('impresspress-stopped-cause').textContent, `${FILES_LOST}.`);
    assert.equal(shell.stuck('impresspress-stopped-next').textContent, next);
    assert.equal(shell.stuck('impresspress-retry').textContent, 'Try again');
    assert.equal(shell.stuck('impresspress-reset').textContent, 'Reset local data and reload');
    assertUntouched(shell);
    assert.deepEqual(shell.registeredUrls, []);
    assert.deepEqual(shell.written(RECOVERY_DONE), []);
  };

  // Nothing has been tried, so nothing is said to have been.
  const shell = lost();
  await shell.booted;
  assertAsked(shell, OFFER_KEEPS);
  // The same by the breaker, the road of a page that was listening.
  const listening = loadShell({
    session: { [BREAKER]: breaker(FILES_LOST, 'content') },
    now: NOW
  });
  await listening.booted;
  assertAsked(listening, OFFER_KEEPS);

  // "Try again" is one new start on the same data. When that finds the
  // same, the screen says that it did not help.
  await shell.stuck('impresspress-retry').click();
  assertReplaced(shell, { automatic: false });
  assertEntered(shell, `${ORIGIN}/`);
  const again = lost({ [RECOVERY_DONE]: 'restarted' });
  await again.booted;
  assertAsked(again, `${RESTART_FAILED} ${OFFER_KEEPS}`);

  await again.stuck('impresspress-reset').click();
  assert.deepEqual(again.opfs(), []);
  assert.deepEqual(again.location.replaced, [`${ORIGIN}/`]);
});

// ---------------------------------------------------------------------------
// Where a boot goes
// ---------------------------------------------------------------------------

// A shell standing at the shell's own address is the app being opened, and
// goes to the boot URL. A shell standing anywhere else is a page of the app
// that was asked for — a navigation sw.js answered with the shell because
// its runtime is dead — and since the worker is replaced in place, the same
// document can go straight on to that page: the person ends where they were.
test('a recovery on a page of the app goes on to that page', async () => {
  const shell = loadShell({
    path: '/b/auth/login',
    search: '?redirect=%2Fb%2Fadmin',
    stop: left('request'),
    now: NOW
  });
  await shell.booted;

  assertReplaced(shell);
  assert.equal(shell.probes[0].url, `${ORIGIN}/b/auth/login?redirect=%2Fb%2Fadmin`);
  assertEntered(shell);
});

// The boot URL here is the shell's own address, so the app is opened where
// it was opened: what the address carried — a query, a fragment — is the
// app's to read, and a first visit must not lose it.
test('a first visit keeps the query and the fragment it came with', async () => {
  const shell = loadShell({ search: '?invite=abc#welcome', now: NOW });
  await shell.booted;

  assert.equal(shell.probes[0].url, `${ORIGIN}/?invite=abc#welcome`);
  assertEntered(shell);
});

// The shell's own address is `[app] shell_path`, not always `/`: an app may
// keep another document at `/` (a landing page the worker never intercepts)
// and have its host serve the shell at `/chat`. A shell standing at THAT
// path is the app being opened, and goes on to the boot URL…
test('a shell at its configured path is the app being opened, and goes on to the boot URL', async () => {
  const boot = `${ORIGIN}${NON_ROOT_SHELL.bootUrl}`;
  const shell = loadShell({ nonRootShell: true, path: NON_ROOT_SHELL.path, now: NOW });
  await shell.booted;

  assert.equal(shell.probes[0].url, boot);
  assertEntered(shell, boot);
});

// …and so does one a dead runtime's navigation to it was answered with,
// once the recovery has brought a runtime back.
test('a recovery on a shell at its configured path goes on to the boot URL', async () => {
  const boot = `${ORIGIN}${NON_ROOT_SHELL.bootUrl}`;
  const shell = loadShell({
    nonRootShell: true,
    path: NON_ROOT_SHELL.path,
    stop: left('request'),
    now: NOW
  });
  await shell.booted;

  assertReplaced(shell);
  assertEntered(shell, boot);
});

// …while `/` is then just another page of the app — the shell standing
// there was asked for, and stays.
test('where the shell is not at `/`, a shell answered at `/` is a page of the app', async () => {
  const shell = loadShell({ nonRootShell: true, path: '/', now: NOW });
  await shell.booted;

  assert.equal(shell.probes[0].url, `${ORIGIN}/`);
  assertEntered(shell);
});

// gizza.ai's shape: the shell at `/chat` IS the boot URL, with a landing
// page at `/`. A visit to `/chat` is the app being opened where it was
// opened — the query and fragment it came with are the app's — and a
// recovery there comes back to the same address. Neither is sent to `/`.
test('where the boot URL is the shell at its configured path, the app is opened where it was opened', async () => {
  const shell = loadShell({
    shellIsBoot: true,
    path: SHELL_IS_BOOT.path,
    search: '?model=small#new',
    now: NOW
  });
  await shell.booted;

  assert.equal(shell.probes[0].url, `${ORIGIN}/chat?model=small#new`);
  assertEntered(shell);
});

test('where the boot URL is the shell at its configured path, a recovery there stays there', async () => {
  const shell = loadShell({
    shellIsBoot: true,
    path: SHELL_IS_BOOT.path,
    stop: left('request'),
    now: NOW
  });
  await shell.booted;

  assertReplaced(shell);
  assert.equal(shell.probes[0].url, `${ORIGIN}/chat`);
  assertEntered(shell);
});

// The shell goes on to the app only while this document is still the one
// the tab is showing. A navigation that began while the app was starting —
// the person followed a link, typed an address, an agent opened `/llms.txt`
// — is where the tab is going: the worker answers it once the app is up, so
// the shell's own reload would only cancel it and put the tab back here.
// (Both live runs on 2026-10-08 landed on `/` that way.)
test('a navigation that began while the app was starting is left to finish', async () => {
  const shell = loadShell({ onProbe: ({ leave }) => leave(), now: NOW });
  await shell.booted;

  assert.equal(shell.probes.length, 1);
  assert.equal(shell.location.reloads, 0);
  assert.deepEqual(shell.location.replaced, []);
  // The app did answer, so the recovery is over all the same.
  assert.equal(shell.session.getItem(RECOVERY_DONE), null);
  assert.match(shell.status.textContent, /If this page stays, reload it\.$/);

  // Back to this page from the back/forward cache: the shell is on screen
  // again, with nothing left to run — so it goes on to the app now.
  shell.comeBack();
  assert.equal(shell.location.reloads, 1);
});

// …and a probe the runtime died on still leaves its breaker for the next
// load, which is the navigation under way: the dead worker answers it with
// this shell, and that shell recovers.
test('a navigation that began as the probe met a dead runtime still carries the breaker', async () => {
  const shell = loadShell({
    onProbe: ({ leave }) => leave(),
    probe: stoppedResponse(CAUSE, 'start'),
    now: NOW
  });
  await shell.booted;

  assert.equal(shell.session.getItem(BREAKER), breaker(CAUSE, 'start'));
  assert.equal(shell.location.reloads, 0);
  assert.deepEqual(shell.location.replaced, []);
});

// The loop guard for the return itself: if the page the person was on is
// what kills the runtime, going back to it kills the replacement too.
test('a page that traps the replacement as well ends on the stopped screen, not in a loop', async () => {
  const TRAP = 'error handling request: Error: unreachable executed';

  // 1. The navigation to /b/trap died; the shell replaces the worker and
  //    probes /b/trap — and the fresh runtime dies on it.
  const first = loadShell({
    path: '/b/trap',
    stop: { reason: TRAP, stage: 'request', at: NOW },
    probe: stoppedResponse(TRAP, 'request'),
    now: NOW
  });
  await first.booted;
  assert.deepEqual(first.registeredUrls, [REPLACEMENT]);
  assert.equal(first.probes[0].url, `${ORIGIN}/b/trap`);
  assert.equal(first.location.reloads, 1);
  assert.equal(first.session.getItem(RECOVERY_DONE), 'restarted', 'the recovery stays spent');
  assert.deepEqual(first.opfs(), ['app.sqlite']);

  // 2. The reload finds the breaker with the recovery spent: it stops.
  const second = loadShell({ path: '/b/trap', session: sessionOf(first), now: NOW });
  await second.booted;
  assert.equal(
    second.stuck('impresspress-stopped-cause').textContent,
    `The app's runtime stopped: ${TRAP}`
  );
  assert.equal(
    second.stuck('impresspress-stopped-next').textContent,
    `${RESTART_FAILED} ${OFFER_KEEPS}`
  );
  assertUntouched(second);

  // 3. And the way out starts the app from its boot URL, not from /b/trap.
  await second.stuck('impresspress-retry').click();
  assert.equal(second.probes[0].url, `${ORIGIN}/`);
  assert.deepEqual(second.location.replaced, [`${ORIGIN}/`]);
  assert.deepEqual(second.opfs(), ['app.sqlite']);
});

// ---------------------------------------------------------------------------
// Being controlled
// ---------------------------------------------------------------------------

// A page the registered worker does not control cannot probe it — its
// requests go to the static host. The worker's `activate` claims the pages
// there are, so that is rare: a shell the host served after the worker had
// activated, a page loaded past the worker, a shell still under a worker
// that has just been replaced. In each the shell asks to be taken and then
// probes, so that every boot — and every recovery — ends in a probe.
for (const controlled of [false, 'dead']) {
  test(`a shell the registered worker does not control asks for control, then probes (${controlled === false ? 'no controller' : 'another worker'})`, async () => {
    const shell = loadShell({ controlled, session: { [RECOVERY_DONE]: 'restarted' } });
    await shell.booted;

    assert.deepEqual(shell.asked, [{ type: 'impresspress-claim' }]);
    assert.equal(shell.probes.length, 1);
    assert.equal(shell.location.reloads, 1);
    assert.equal(shell.session.getItem(RECOVERY_DONE), null, 'the recovery is over');
  });
}

test('a worker that controls the page is not asked', async () => {
  const shell = loadShell();
  await shell.booted;

  assert.deepEqual(shell.asked, []);
});

test('a worker that never takes the page is waited for and asked about, not navigated to blind', async () => {
  const shell = loadShell({
    path: '/b/auth/login',
    controlled: false,
    claims: false,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await shell.booted;

  assert.equal(shell.probes.length, 0);
  assert.deepEqual(shell.location.replaced, []);
  assert.equal(shell.location.reloads, 0);
  assert.equal(
    shell.stuck('impresspress-stopped-title').textContent,
    'Kiln & Co is taking a long time to start'
  );
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The app has not answered for 10 seconds.'
  );
  assert.equal(shell.session.getItem(RECOVERY_DONE), 'restarted', 'nothing answered: nothing is over');

  await shell.stuck('impresspress-wait').click();
  assert.equal(shell.asked.length, 2);
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The app has not answered for 20 seconds.'
  );
});

// ---------------------------------------------------------------------------
// A boot that has not answered
// ---------------------------------------------------------------------------

// A boot URL that does not answer within the probe's 60 s has proved that the
// app is slow — a cold start, a slow device, a long first migration — and
// nothing else. So the shell never erases for it and never replaces the
// worker on its own: that would kill the very start it is waiting for. It
// waits once more by itself, then asks.
const WAITING_NEXT =
  'It may only be slow: a first start, a large update or a slow device can take longer than this. You can keep waiting. Or restart it, which keeps the data stored locally in this browser, or reset, which erases it; both start the app from its first page, and neither helps an app that is only slow. A restart or reset takes effect only once the app has finished what it is doing now, or the browser has given up on it; nothing is erased before then. Any AI models already downloaded are kept.';

for (const [branch, search, destination] of [
  ['reload', '', null],
  ['reload with a query', '?utm=1', null]
]) {
  test(`a probe that runs out of time is waited for, not recovered from (${branch} branch)`, async () => {
    // One timeout, then the app answers: the boot simply completes.
    const slow = loadShell({ timesOut: 1, search, now: NOW });
    await slow.booted;
    assert.equal(slow.probes.length, 2);
    assert.equal(slow.probes[1].url, slow.probes[0].url);
    assert.equal(
      slow.status.textContent,
      'The app has not answered for 60 seconds. Still waiting — it may only be slow…'
    );
    assert.equal(slow.stuck('impresspress-stopped-cause'), null);
    assert.deepEqual(slow.registeredUrls, ['/sw.js'], 'the worker that is starting is left alone');
    assert.deepEqual(slow.cacheNames(), SEEDED_CACHES);
    assert.deepEqual(slow.opfs(), ['app.sqlite']);
    assert.deepEqual(slow.written(RECOVERY_DONE), []);
    if (destination === null) {
      assert.equal(slow.location.reloads, 1);
      assert.deepEqual(slow.location.replaced, []);
    } else {
      assert.deepEqual(slow.location.replaced, [destination]);
    }
  });

  test(`a second timeout asks, and every choice does what it says (${branch} branch)`, async () => {
    const waiting = (timesOut) => loadShell({ timesOut, search, now: NOW });

    const shell = waiting(true);
    await shell.booted;
    assert.equal(shell.probes.length, 2);
    // Said as what it is: not "the runtime stopped", which nothing reported.
    assert.equal(
      shell.stuck('impresspress-stopped-title').textContent,
      'Kiln & Co is taking a long time to start'
    );
    assert.equal(
      shell.stuck('impresspress-stopped-cause').textContent,
      'The app has not answered for 120 seconds.'
    );
    assert.equal(shell.stuck('impresspress-stopped-next').textContent, WAITING_NEXT);
    assert.equal(shell.stuck('impresspress-wait').textContent, 'Keep waiting');
    assert.equal(shell.stuck('impresspress-restart').textContent, 'Restart it');
    assert.equal(shell.stuck('impresspress-reset').textContent, 'Reset local data and reload');
    assert.equal(shell.stuck('impresspress-retry'), null);
    // Nothing happens by itself, and nothing was spent.
    assertUntouched(shell);
    assert.deepEqual(shell.written(RECOVERY_DONE), []);

    // "Keep waiting" asks the SAME worker again; still nothing, so it says
    // how long it has been and offers the choice again.
    await shell.stuck('impresspress-wait').click();
    assert.equal(shell.probes.length, 3);
    assert.equal(
      shell.stuck('impresspress-stopped-cause').textContent,
      'The app has not answered for 180 seconds.'
    );
    assertUntouched(shell);

    // "Keep waiting" on an app that then answers is how a slow start ends:
    // the boot completes, with the worker it started with.
    const patient = waiting(2);
    await patient.booted;
    await patient.stuck('impresspress-wait').click();
    assert.equal(patient.probes.length, 3);
    assert.deepEqual(patient.registeredUrls, ['/sw.js']);
    assert.deepEqual(patient.opfs(), ['app.sqlite']);
    if (destination === null) {
      assert.equal(patient.location.reloads, 1);
    } else {
      assert.deepEqual(patient.location.replaced, [destination]);
    }

    // "Restart it" replaces the worker, keeps the data, and starts the
    // app from its boot URL once the replacement answers.
    const restarting = waiting(2);
    await restarting.booted;
    await restarting.stuck('impresspress-restart').click();
    // What the page says meanwhile is what is happening: the replacement
    // waits for the worker it replaces to stop.
    assert.ok(restarting.statusLines.includes('Waiting for the app to stop…'));
    assert.deepEqual(restarting.registeredUrls, ['/sw.js', REPLACEMENT]);
    assert.deepEqual(restarting.written(RECOVERY_DONE), ['restarted']);
    assert.deepEqual(restarting.opfs(), ['app.sqlite']);
    assert.equal(restarting.unregistered(), 0);
    assert.equal(restarting.probes[2].url, `${ORIGIN}/`);
    assert.equal(restarting.session.getItem(RECOVERY_DONE), null);

    // "Reset" erases — the person's choice. The worker it was waiting on
    // may well be running, so the replacement is brought in FIRST and the
    // data erased after: erased under a running worker, it could be
    // written straight back.
    const resetting = waiting(2);
    await resetting.booted;
    await resetting.stuck('impresspress-reset').click();
    assert.ok(resetting.statusLines.includes('Waiting for the app to stop…'));
    assert.deepEqual(resetting.opfs(), []);
    assert.deepEqual(resetting.events, [
      'register /sw.js',
      `register ${REPLACEMENT}`,
      ...ERASED,
      ...CLEARED
    ]);
    assert.equal(resetting.probes[2].url, `${ORIGIN}/`);
  });
}

test('a timeout after a recovery is still only a timeout', async () => {
  // The replacement a recovery brought in is slow to start: that is not a
  // second failure.
  const shell = loadShell({
    stop: left('start'),
    timesOut: true,
    now: NOW
  });
  await shell.booted;

  assertReplaced(shell);
  assert.equal(
    shell.stuck('impresspress-stopped-title').textContent,
    'Kiln & Co is taking a long time to start'
  );
  assert.equal(shell.session.getItem(RECOVERY_DONE), 'restarted');
  assert.deepEqual(shell.registeredUrls, [REPLACEMENT], 'and it is not replaced again');
});

test('a worker that reports a failure as the probe times out is what is acted on', async () => {
  // sw.js posted its cause and is navigating this page itself; the timer
  // firing in the same moment must not start anything of its own.
  const shell = loadShell({
    timesOut: true,
    now: NOW,
    onProbe: ({ post }) => post({ type: 'sw-self-destruct', reason: CAUSE, stage: 'start' })
  });
  await shell.booted;

  assert.equal(shell.session.getItem(BREAKER), breaker(CAUSE, 'start'));
  assert.equal(shell.probes.length, 1, 'it does not probe again either');
  assert.equal(shell.stuck('impresspress-stopped-cause'), null);
  assert.deepEqual(shell.written(RECOVERY_DONE), []);
  assertUntouched(shell);
});

/// Let the shell run until `done()` holds, a turn at a time.
async function until(done, what) {
  for (let turn = 0; turn < 1_000; turn += 1) {
    if (done()) return;
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  assert.fail(`never happened: ${what}`);
}

// A probe that could not be made has no answer in it. It is not acted on, so
// it erases and clears nothing — and the shell does not go on to the app on
// it either: it asks again, within the same 60 s.
test('a probe that threw proves nothing, clears nothing and erases nothing', async () => {
  const shell = loadShell({
    session: { [RECOVERY_DONE]: 'restarted' },
    probe: () => {
      throw new TypeError('Failed to fetch');
    }
  });
  await until(() => shell.probes.length >= 3, 'the probe is asked again');

  assert.equal(shell.session.getItem(RECOVERY_DONE), 'restarted');
  assert.deepEqual(shell.registeredUrls, ['/sw.js']);
  assert.deepEqual(shell.cacheNames(), SEEDED_CACHES);
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.equal(shell.stuck('impresspress-stopped-cause'), null);
  assertUntouched(shell);

  // Asking again goes on for as long as a probe that hangs is waited for,
  // and ends the same way: the shell says so, waits once more, then asks the
  // person. The page has a way in, and nothing was erased on the way.
  shell.deadline();
  await until(
    () => shell.status.textContent.startsWith('The app has not answered for 60 seconds.'),
    'the first 60 s run out'
  );
  const asked = shell.probes.length;
  await until(() => shell.probes.length >= asked + 2, 'asked again after the first 60 s');
  shell.deadline();
  await shell.booted;
  assert.equal(
    shell.stuck('impresspress-stopped-title').textContent,
    'Kiln & Co is taking a long time to start'
  );
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The app has not answered for 120 seconds.'
  );
  assertUntouched(shell);
  assert.equal(shell.session.getItem(RECOVERY_DONE), 'restarted');
});

// What makes the probe throw in WebKit: a navigation away from the shell
// beginning. WebKit rejects the request under way and every one the
// document makes after it, and — on iOS — fires no `beforeunload` first. A
// shell that went on to the app on that would reload over the navigation:
// the tab would land back here, on `/`, instead of where it was sent.
// Reproduced in Playwright's WebKit with `beforeunload` withheld.
//
// Here the navigation is under way for the first three probes and then ends
// without replacing the document (a download, a 204): the shell must do
// nothing while it is under way, and the app's answer decides after.
function navigationUnderWay(underWay, during) {
  let calls = 0;
  return () => {
    calls += 1;
    if (calls <= underWay) {
      during(calls);
      throw new TypeError('Load failed');
    }
    return new Response('<html>', { status: 200 });
  };
}

test('a navigation that cut the probe off is not reloaded over, with no beforeunload', async () => {
  const whileUnderWay = [];
  const shell = loadShell({
    now: NOW,
    probe: navigationUnderWay(3, () =>
      whileUnderWay.push([shell.location.reloads, shell.location.replaced.length])
    )
  });
  await shell.booted;

  assert.deepEqual(whileUnderWay, [[0, 0], [0, 0], [0, 0]], 'nothing navigated while it was under way');
  assert.equal(shell.probes.length, 4);
  // No `beforeunload` came, and the navigation left this document in
  // place: the shell is still what the tab shows, so it goes on to the app.
  assert.equal(shell.location.reloads, 1);
  // One line in the console for the whole ask, not one a second.
  assert.equal(shell.warnings.filter((w) => w.includes('Boot probe failed')).length, 1);
});

// Desktop WebKit fires `beforeunload` as well: once the navigation ends and
// the app answers, the shell stands down as in Chromium.
test('a navigation that cut the probe off and fired beforeunload is stood down from', async () => {
  const shell = loadShell({
    now: NOW,
    onProbe: ({ leave }) => leave(),
    probe: navigationUnderWay(3, () => {})
  });
  await shell.booted;

  assert.equal(shell.probes.length, 4);
  assert.equal(shell.location.reloads, 0);
  assert.deepEqual(shell.location.replaced, []);
  assert.match(shell.status.textContent, /If this page stays, reload it\.$/);
});

// A probe that failed for a reason that passes — the worker was stopped
// under it and started again — is followed by one that is answered, and that
// answer is what the shell goes on with.
test('a probe that threw is asked again, and the answer is what the shell goes on with', async () => {
  let calls = 0;
  const shell = loadShell({
    session: { [RECOVERY_DONE]: 'restarted' },
    probe: () => {
      calls += 1;
      if (calls === 1) throw new TypeError('Failed to fetch');
      return new Response('<html>', { status: 200 });
    },
    now: NOW
  });
  await shell.booted;

  assert.equal(shell.probes.length, 2);
  assert.equal(shell.probes[1].url, shell.probes[0].url);
  assertEntered(shell);
});

// …and an answer that says the runtime died is acted on like any other.
test('a probe asked again that meets a dead runtime sets the breaker', async () => {
  let calls = 0;
  const shell = loadShell({
    probe: () => {
      calls += 1;
      if (calls === 1) throw new TypeError('Failed to fetch');
      return stoppedResponse(CAUSE, 'start');
    },
    now: NOW
  });
  await shell.booted;

  assert.equal(shell.probes.length, 2);
  assert.equal(shell.session.getItem(BREAKER), breaker(CAUSE, 'start'));
  assert.equal(shell.location.reloads, 1);
});

// …and one whose notice arrives while the shell pauses between probes:
// looked for again after the pause, so no further probe is made.
test('a worker that reports its death during the pause is not asked again', async () => {
  const shell = loadShell({
    now: NOW,
    probe: () => {
      // Delivered in the next turn: after the shell has looked once, during
      // its pause.
      setTimeout(() => shell.post({ type: 'sw-self-destruct', reason: CAUSE, stage: 'start' }), 0);
      throw new TypeError('Failed to fetch');
    }
  });
  await shell.booted;

  assert.equal(shell.probes.length, 1);
  assert.equal(shell.session.getItem(BREAKER), breaker(CAUSE, 'start'));
  assertUntouched(shell);
});

// A worker that posts its self-destruct notice is navigating this page
// itself: the shell stops asking.
test('a probe that threw as the worker reported its death is not asked again', async () => {
  const shell = loadShell({
    now: NOW,
    onProbe: ({ post }) => post({ type: 'sw-self-destruct', reason: CAUSE, stage: 'start' }),
    probe: () => {
      throw new TypeError('Failed to fetch');
    }
  });
  await shell.booted;

  assert.equal(shell.probes.length, 1);
  assert.equal(shell.session.getItem(BREAKER), breaker(CAUSE, 'start'));
  assertUntouched(shell);
});

test('a worker that cannot be registered is said, and nothing is recovered or erased', async () => {
  const shell = loadShell({ registerFails: new Error('script evaluation failed') });
  await shell.booted;

  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The app could not be loaded: script evaluation failed'
  );
  assertChoices(shell);
  assert.deepEqual(shell.written(RECOVERY_DONE), []);
  assertUntouched(shell);
  assert.equal(shell.probes.length, 0);
});

// ---------------------------------------------------------------------------
// Several tabs, one death
// ---------------------------------------------------------------------------

// Every tab of the origin shares the worker and the data, and a dead worker
// tells each of them. The tab that recovers does so for all: it works holding
// a lock, and records the death it recovered from; a tab that comes to the
// same death afterwards must not replace the worker that recovery brought
// in, nor erase the data written since.
test('a recovery reads, decides and registers holding the lock, and records the death', async () => {
  const shell = loadShell({ stop: left('start', NOW, DEATH), now: NOW });
  await shell.booted;

  // One request, made before anything was touched…
  assert.deepEqual(shell.lockRequests, [
    { name: RECOVERY_LOCK, registrations: 0, unregistered: 0, opfs: ['app.sqlite'] }
  ]);
  // …and everything was done under it.
  assertReplaced(shell, { caches: [...MODEL_CACHES, RECOVERED_CACHE] });
  assert.deepEqual(shell.recoveryRecord(), [{ id: DEATH.id, at: NOW }]);
});

test('an ordinary boot takes the lock too, and finds nothing to do', async () => {
  const shell = loadShell({ now: NOW });
  await shell.booted;

  assert.equal(shell.lockRequests.length, 1);
  assertBootedNormally(shell);
});

for (const [road, source] of [
  ['the breaker', { session: { [BREAKER]: breaker(CAUSE, 'start', DEATH) } }],
  ['the cache entry', { stop: left('start', NOW, DEATH) }]
]) {
  test(`a tab told of a death another tab recovered from joins it, erasing nothing (${road})`, async () => {
    // Tab B: a shell at the person's page. Tab A replaced the worker and
    // recorded the death; its replacement is the registered worker.
    const registered = `${ORIGIN}/sw.js?recovery=${NOW - 1_000}`;
    const shell = loadShell({
      ...source,
      path: '/b/auth/login',
      search: '?next=1',
      registeredUrl: registered,
      recovered: [{ id: DEATH.id, at: NOW - 1_000 }],
      now: NOW
    });
    await shell.booted;

    assert.deepEqual(shell.registeredUrls, [registered], 'the worker tab A registered is the one used');
    assert.deepEqual(shell.opfs(), ['app.sqlite'], 'the data written since is left alone');
    assert.deepEqual(shell.cacheNames(), [...SEEDED_CACHES, RECOVERED_CACHE], 'no cache was dropped');
    assert.equal(shell.session.getItem(BREAKER), null, 'the breaker is consumed');
    assert.deepEqual(shell.written(RECOVERY_DONE), [], 'nothing was spent');
    assert.equal(shell.stuck('impresspress-stopped-cause'), null);
    // It boots here like any shell at a page of the app.
    assertEntered(shell);
    assert.deepEqual(shell.recovered(), [DEATH.id]);
  });
}

test('after a recovery in another tab, a version that cannot be installed leaves the one in place to start', async () => {
  const shell = loadShell({
    stop: left('start', NOW, DEATH),
    registeredUrl: `${ORIGIN}/sw.js?recovery=1`,
    recovered: [{ id: DEATH.id, at: NOW - 1_000 }],
    now: NOW
  });
  await shell.failElsewhere();
  await shell.booted;
  assert.deepEqual(shell.events, ['update discarded']);
  assertEntered(shell);
});

test('a different death is recovered from, and both are on record', async () => {
  const shell = loadShell({
    stop: left('start', NOW, DEATH),
    recovered: [{ id: 'another-death', at: NOW - 1_000 }],
    now: NOW
  });
  await shell.booted;

  assertReplaced(shell, { caches: [...MODEL_CACHES, RECOVERED_CACHE] });
  assert.deepEqual(shell.recovered(), ['another-death', DEATH.id]);
});

test('a death recorded long ago is forgotten, and a cause with no id matches none', async () => {
  const day = 24 * 60 * 60 * 1000;
  const old = loadShell({
    stop: left('start', NOW, DEATH),
    recovered: [{ id: DEATH.id, at: NOW - day - 1 }],
    now: NOW
  });
  await old.booted;
  assert.deepEqual(old.registeredUrls, [REPLACEMENT]);
  assert.deepEqual(old.recoveryRecord(), [{ id: DEATH.id, at: NOW }]);

  const anonymous = loadShell({
    stop: left('start', NOW),
    recovered: [{ id: '', at: NOW }],
    now: NOW
  });
  await anonymous.booted;
  assert.deepEqual(anonymous.registeredUrls, [REPLACEMENT]);
});

test('"Try again" does not redo a recovery another tab has done', async () => {
  // This tab sat on the stopped screen while another recovered from the
  // same death: the harness's Cache Storage is this one tab's, so the other
  // tab's record is written into it between the screen and the click.
  const shell = loadShell({
    path: '/b/auth/login',
    stop: left('start', NOW, DEATH),
    registeredUrl: `${ORIGIN}/sw.js?recovery=77`,
    now: NOW,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await shell.booted;
  await shell.recordElsewhere(DEATH.id);

  await shell.stuck('impresspress-retry').click();
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.deepEqual(shell.registeredUrls, [`${ORIGIN}/sw.js?recovery=77`], 'nothing is replaced again');
  assert.deepEqual(shell.location.replaced, [`${ORIGIN}/`], 'it boots onto what the other tab left');
  assert.equal(shell.lockRequests.length, 2, 'the button took the lock');

  // With no such record the button does the recovery, and records it.
  const alone = loadShell({
    stop: left('start', NOW, DEATH),
    now: NOW,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await alone.booted;
  await alone.stuck('impresspress-reset').click();
  assert.deepEqual(alone.recovered(), [DEATH.id]);
  // The boot's and the replacement's. The erase that follows holds the
  // erase lock, taken before the replacement was registered.
  assert.equal(alone.lockRequests.length, 2);
  assert.ok(alone.erasedHolding[0].includes('__impresspress_erase'));
});

test('a reset erases, whatever another tab has recovered', async () => {
  // As above, with the other button: the app the other tab brought back runs
  // on the data this person now wants gone.
  const shell = loadShell({
    path: '/b/auth/login',
    stop: left('start', NOW, DEATH),
    registeredUrl: `${ORIGIN}/sw.js?recovery=77`,
    now: NOW,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await shell.booted;
  await shell.recordElsewhere(DEATH.id);

  await shell.stuck('impresspress-reset').click();
  assert.deepEqual(shell.opfs(), []);
  assert.deepEqual(shell.registeredUrls, [REPLACEMENT], 'on a replacement of its own');
  assert.deepEqual(shell.events, [`register ${REPLACEMENT}`, ...ERASED, ...CLEARED]);
  assert.ok(shell.erasedHolding[0].includes('__impresspress_erase'));
  assert.deepEqual(shell.heldNow(), []);
  assert.equal(shell.session.getItem(RECOVERY_DONE), null);
  assert.deepEqual(shell.location.replaced, [`${ORIGIN}/`]);
});

test('a browser with no Web Locks recovers and resets the same', async () => {
  const shell = loadShell({ stop: left('start', NOW, DEATH), now: NOW, locks: false });
  await shell.booted;

  assertReplaced(shell, { caches: [...MODEL_CACHES, RECOVERED_CACHE] });
  assert.deepEqual(shell.lockRequests, []);

  const stuck = loadShell({
    stop: left('start', NOW, DEATH),
    now: NOW,
    locks: false,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await stuck.booted;
  await stuck.stuck('impresspress-reset').click();
  assert.deepEqual(stuck.opfs(), []);
});

// ---------------------------------------------------------------------------
// The worker's script URL
// ---------------------------------------------------------------------------

// A dead worker is replaced by registering the same file under a script URL
// the registration has not had: a browser installs that as a new version,
// which takes the dead one's place in every tab. The same URL again would be
// no update at all — the bytes have not changed — and the dead instance
// would stay.
test('a recovery registers its replacement under a new script URL, over the live registration', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    registeredUrl: `${ORIGIN}/sw.js`,
    now: NOW
  });
  await shell.booted;

  assert.deepEqual(shell.registeredUrls, [REPLACEMENT]);
  assert.equal(shell.unregistered(), 0);
});

// "The script URL the origin already has" is its NEWEST version's. While a
// replacement another tab has just registered is still installing, the
// registration's active worker is still the dead one, under the old URL —
// and registering that URL would be a registration over the replacement,
// which discards it and leaves the tab that made it with nothing.
test('a boot that meets a replacement still installing waits for that replacement, and registers nothing over it', async () => {
  const turns = async () => {
    for (let turn = 0; turn < 100; turn += 1) await new Promise((resolve) => setImmediate(resolve));
  };
  const replacing = { active: `${ORIGIN}/sw.js`, installing: `${ORIGIN}${REPLACEMENT}` };

  // A tab that was told of the death and finds it recorded…
  const joining = loadShell({
    session: { [BREAKER]: breaker(CAUSE, 'start', DEATH) },
    recovered: [{ id: DEATH.id, at: NOW }],
    registeredUrl: replacing,
    now: NOW
  });
  await turns();
  assert.deepEqual(joining.registeredUrls, []);

  // …a tab that was told nothing…
  const ordinary = loadShell({ registeredUrl: replacing, now: NOW });
  await turns();
  assert.deepEqual(ordinary.registeredUrls, []);
  assert.deepEqual(ordinary.statusLines, ['Starting the app…']);

  // …and a button pressed on a death that has since been recovered from.
  const stuck = loadShell({
    stop: left('start', NOW, DEATH),
    registeredUrl: replacing,
    now: NOW,
    session: { [RECOVERY_DONE]: 'restarted' }
  });
  await stuck.booted;
  await stuck.recordElsewhere(DEATH.id);
  stuck.stuck('impresspress-retry').click();
  await turns();
  assert.deepEqual(stuck.registeredUrls, []);

  // A waiting version counts the same way.
  const waiting = loadShell({
    registeredUrl: { active: `${ORIGIN}/sw.js`, waiting: `${ORIGIN}${REPLACEMENT}` },
    now: NOW
  });
  await waiting.booted;
  assert.deepEqual(waiting.registeredUrls, [`${ORIGIN}${REPLACEMENT}`]);
});

test('every other boot registers the script URL the origin already has', async () => {
  // A healthy replacement is not replaced by a boot that has no reason to.
  const kept = loadShell({ registeredUrl: `${ORIGIN}${REPLACEMENT}`, now: NOW });
  await kept.booted;
  assert.deepEqual(kept.registeredUrls, [`${ORIGIN}${REPLACEMENT}`]);

  // No registration: the worker's script, plainly.
  const first = loadShell({ now: NOW });
  await first.booted;
  assert.deepEqual(first.registeredUrls, ['/sw.js']);

  // A registration that is not the worker's script is not followed.
  const odd = loadShell({ registeredUrl: `${ORIGIN}/other.js`, now: NOW });
  await odd.booted;
  assert.deepEqual(odd.registeredUrls, ['/sw.js']);
});

// ---------------------------------------------------------------------------
// An erase that did not complete
// ---------------------------------------------------------------------------

test('a button’s erase that does not complete is shown, and the app is not entered as though it had', async () => {
  const failing = () =>
    loadShell({
      path: '/b/auth/login',
      stop: left('start', NOW, DEATH),
      now: NOW,
      session: { [RECOVERY_DONE]: 'restarted' },
      opfsFiles: ['impresspress.db', 'uploads'],
      eraseFails: ['impresspress.db']
    });

  const shell = failing();
  await shell.booted;
  await shell.stuck('impresspress-reset').click();

  assert.equal(
    shell.stuck('impresspress-stopped-title').textContent,
    "Kiln & Co's local data could not be erased"
  );
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The data stored locally in this browser could not be erased.'
  );
  assert.equal(shell.stuck('impresspress-retry').textContent, 'Erase local data and try again');
  assert.equal(shell.stuck('impresspress-continue').textContent, 'Continue without erasing');
  assert.equal(shell.stuck('impresspress-reset'), null);
  // Not entered, and the note of what happened kept.
  assert.equal(shell.probes.length, 0);
  assert.deepEqual(shell.location.replaced, []);
  assert.equal(shell.session.getItem(RECOVERY_DONE), 'erase-failed');
  assert.deepEqual(shell.opfs(), ['impresspress.db', 'uploads']);

  // Trying again tries the erase again, on another replacement…
  await shell.stuck('impresspress-retry').click();
  assert.equal(shell.events.filter((event) => event === 'erase impresspress.db').length, 2);
  assert.equal(shell.probes.length, 0);
  // …and going on without it is the person's to choose.
  await shell.stuck('impresspress-continue').click();
  assert.deepEqual(shell.location.replaced, [`${ORIGIN}/`]);
  assert.deepEqual(shell.opfs(), ['impresspress.db', 'uploads']);
});

// The page can be closed after any step. bridge.js's `dbInit` starts anew where
// it finds the mark and no database, and keeps a database it finds: its test
// (`js/test/db_init.test.mjs`) ends an erase after each of these steps.
test('an erase says that it has begun, removes the database first, and last what it said', async () => {
  const erase = async (options) => {
    const shell = loadShell({
      stop: left('start'),
      now: NOW,
      session: { [RECOVERY_DONE]: 'restarted' },
      opfsFiles: ['a', 'impresspress.saved', 'impresspress.db', 'storage'],
      ...options
    });
    await shell.booted;
    await shell.stuck('impresspress-reset').click();
    return shell;
  };
  const steps = ['impresspress.db', 'a', 'impresspress.saved', 'storage'].map((name) => `erase ${name}`);
  const whole = await erase({});
  assert.deepEqual(whole.events.slice(1), ['create impresspress.erasing', ...steps, 'erase impresspress.erasing', ...CLEARED]);
  assert.deepEqual(whole.opfs(), []);

  const part = await erase({ eraseFails: ['storage'] });
  assert.deepEqual(part.events.slice(1), ['create impresspress.erasing', ...steps]);
  assert.deepEqual(part.opfs(), ['storage', 'impresspress.erasing']);
  // The database is gone, so the page offers no data to go on with.
  const said = (id) => part.stuck(`impresspress-${id}`).textContent;
  assert.equal(said('stopped-title'), "Kiln & Co's local data was only partly erased");
  assert.equal(
    said('stopped-cause'),
    'The app’s database is gone, but some of its files in this browser could not be erased.'
  );
  assert.match(said('stopped-next'), /or continue: the app then starts empty and tries to remove those files/);
  assert.doesNotMatch(said('stopped-next'), /data as it is/);
  assert.equal(said('retry'), 'Erase the rest and try again');
  assert.equal(said('continue'), 'Continue with an empty app');

  // A database that something holds open stays with all that belongs to it.
  const held = await erase({ eraseFails: ['impresspress.db'] });
  assert.deepEqual(held.events.slice(1), ['create impresspress.erasing', steps[0], 'erase impresspress.erasing']);
  assert.deepEqual(held.opfs(), ['a', 'impresspress.saved', 'impresspress.db', 'storage']);
  assert.deepEqual(held.written(RECOVERY_DONE), ['restarted', 'erase-failed']);
  assert.match(held.stuck('impresspress-stopped-next').textContent, /or continue with the data as it is\./);
  assert.equal(held.stuck('impresspress-continue').textContent, 'Continue without erasing');

  // One that was begun before is not listed twice, and a full disk stops none.
  const again = await erase({ opfsFiles: ['impresspress.erasing', 'storage'] });
  assert.deepEqual(again.opfs(), []);
  const full = await erase({ eraseFails: ['impresspress.erasing'] });
  assert.deepEqual(full.opfs(), []);
  assert.deepEqual(full.location.replaced.length + full.location.reloads, 1, 'and the app is entered');
});

// The dead worker is still the one in place when its replacement cannot be
// brought in, so the app is not entered: the stopped screen shows the cause,
// with the retry (another new script URL) and the reset.
test('a replacement that cannot be installed ends on the stopped screen, with the cause', async () => {
  const shell = loadShell({ stop: left('request'), now: NOW, installs: false });
  await shell.booted;

  assert.equal(shell.stuck('impresspress-stopped-cause').textContent, STOPPED);
  assert.ok(shell.stuck('impresspress-retry'));
  assert.ok(shell.stuck('impresspress-reset'));
  assert.equal(shell.probes.length, 0);
  assert.equal(shell.session.getItem(RECOVERY_DONE), 'restarted');
});

// A CDN that answers `/sw.js?recovery=T` with the previous deployment's
// worker: its import of a deleted glue file fails and `register()` rejects.
test('a replacement that cannot be registered ends on the stopped screen too', async () => {
  const shell = loadShell({
    stop: left('request'),
    now: NOW,
    registerFails: new TypeError('Failed to register a ServiceWorker: ServiceWorker script evaluation failed')
  });
  await shell.booted;

  assert.equal(shell.stuck('impresspress-stopped-cause').textContent, STOPPED);
  assert.ok(shell.stuck('impresspress-retry'));
  assert.equal(shell.probes.length, 0);
});

// ---------------------------------------------------------------------------
// One owner of each transition: the recovery, or a deployment's update
// ---------------------------------------------------------------------------

// A deployment's update replaces a worker too, and the browser discards an
// installing version when another is registered over it. A recovery that
// registered its replacement while an update was installing raced it — the
// `sw-update.spec.ts` timeout. The update, once it has installed, owns the
// transition: nothing is replaced, and nothing erased (the new version may
// start on the data the dead one could not).
test('a dead worker an update is replacing is left to the update: nothing replaced or erased', async () => {
  const shell = loadShell({
    stop: left('start', NOW, DEATH),
    registeredUrl: `${ORIGIN}/sw.js`,
    update: 'installs',
    now: NOW
  });
  await shell.booted;

  assert.ok(shell.updates() >= 1, 'the host was asked for an update');
  assert.deepEqual(shell.registeredUrls, [], 'nothing was registered over the update');
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.deepEqual(shell.written(RECOVERY_DONE), [], 'no recovery was spent');
  assert.deepEqual(shell.cacheNames().sort(), [...SEEDED_CACHES, RECOVERED_CACHE].sort());
  // What it waited on, in turn: the check, then the new version's install.
  const waits = shell.statusLines.filter((line) => !line.startsWith('The app') && line.endsWith('…'));
  assert.deepEqual(waits.slice(0, 2), ['Checking for a new version…', 'Updating the app…']);
  assert.ok(
    shell.statusLines.includes(
      `${STOPPED} — a new version of the app is starting; the data stored locally in this browser is kept…`
    ),
    shell.statusLines
  );
  // Other tabs with the same death join it instead of recovering.
  assert.deepEqual(shell.recovered(), [DEATH.id]);
  // The page is the new version's, and was entered.
  assert.equal(shell.controller().scriptURL, `${ORIGIN}/sw.js`);
  assert.equal(shell.controller().state, 'activated');
  assertEntered(shell);
});

// Files that can no longer be read are the update's as well: a newer version
// may have a way to put them right.
test('a new version is waited for before the person is asked about files that cannot be read', async () => {
  const shell = loadShell({
    stop: { ...left('content', NOW, DEATH), reason: FILES_LOST },
    registeredUrl: `${ORIGIN}/sw.js`,
    update: 'installs',
    now: NOW
  });
  await shell.booted;

  assert.deepEqual(shell.registeredUrls, []);
  assert.ok(
    shell.statusLines.includes(
      `${FILES_LOST} — a new version of the app is starting; the data stored locally in this browser is kept…`
    ),
    shell.statusLines
  );
  assertEntered(shell);
});

test('…on the probe road too: a 503 to the boot probe ends in the update, not a recovery', async () => {
  // The probe of an ordinary boot meets the dead worker: the breaker is set
  // and the page reloads, which is all the probe road does by itself…
  const probed = loadShell({
    probe: () => stoppedResponse(CAUSE, 'start'),
    registeredUrl: `${ORIGIN}/sw.js`,
    now: NOW
  });
  await probed.booted;
  assert.equal(probed.location.reloads, 1);
  assert.deepEqual(probed.registeredUrls, [`${ORIGIN}/sw.js`]);

  // …and the load that acts on it finds the update and leaves it to it.
  const next = loadShell({
    session: sessionOf(probed),
    registeredUrl: `${ORIGIN}/sw.js`,
    update: 'installs',
    now: NOW
  });
  await next.booted;
  assert.deepEqual(next.registeredUrls, []);
  assert.deepEqual(next.opfs(), ['app.sqlite']);
  assertEntered(next);
});

// "Already in place" is decided by VERSION — the runtime the death names
// against the one the active worker answers with — never by which worker
// controls this page: a shell opened fresh (a hard reload, a new tab) within
// the minute a cause stays fresh has no controller at all, and one an
// update's `clients.claim()` reached first is controlled by the new worker.
// Either way the healthy new version must not be replaced, nor the data
// erased under it.
for (const [how, controlled] of [
  ['a shell with no controller', false],
  ['a shell the new version has already claimed', true]
]) {
  test(`an update already in place owns it as well — ${how}`, async () => {
    const shell = loadShell({
      stop: left('start', NOW, { ...DEATH, runtime: OLD_RUNTIME }),
      registeredUrl: `${ORIGIN}/sw.js`,
      update: 'active',
      controlled,
      now: NOW
    });
    await shell.booted;

    assert.deepEqual(shell.registeredUrls, []);
    assert.deepEqual(shell.opfs(), ['app.sqlite']);
    assert.deepEqual(shell.recovered(), [DEATH.id]);
    assertEntered(shell);
  });
}

// The same question about a death of the version that is still active: it
// IS that worker, and the recovery replaces it. (A recovery's own
// replacement, under `?recovery=`, is the same version too.)
test('a death of the version still active is recovered from', async () => {
  const shell = loadShell({
    stop: left('request', NOW, { ...DEATH, runtime: OLD_RUNTIME }),
    registeredUrl: `${ORIGIN}/sw.js`,
    controlled: false,
    now: NOW
  });
  await shell.booted;

  assert.deepEqual(shell.registeredUrls, [REPLACEMENT]);
  assert.ok(shell.statusLines.includes('Checking for a new version…'), shell.statusLines);
  assert.ok(!shell.statusLines.includes('Updating the app…'), shell.statusLines);
});

// An update counts only once it has INSTALLED. One whose install fails —
// the runtime binary it must keep is not there, the quota is exhausted —
// replaces nothing, and the dead worker must still be replaced: left to an
// update that never lands, the page would have no way out.
test('an update that fails to install leaves the recovery to run', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    registeredUrl: `${ORIGIN}/sw.js`,
    update: 'fails',
    now: NOW
  });
  await shell.booted;

  assert.deepEqual(shell.events, ['update discarded', `register ${REPLACEMENT}`]);
  assertReplaced(shell, { caches: [...MODEL_CACHES, RECOVERED_CACHE] });
  assertEntered(shell);
});

test('a button pressed while an update is installing leaves it to the update', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    registeredUrl: `${ORIGIN}/sw.js`,
    update: 'installs',
    now: NOW
  });
  await shell.booted;
  assert.ok(shell.stuck('impresspress-retry'), 'the stopped screen is shown');

  await shell.stuck('impresspress-retry').click();

  assert.deepEqual(shell.registeredUrls, []);
  assert.deepEqual(shell.recovered(), [DEATH.id]);
  assert.equal(shell.controller().state, 'activated');
  assert.equal(shell.probes.length, 1);
});

// ---------------------------------------------------------------------------
// Naming the app
// ---------------------------------------------------------------------------

// What a person reads names the app by what the PAGE says it is, not by a
// name rendered into this script: a shell that is copied and retitled (the
// development sandbox's export) must not go on naming where it came from.
test('visible text names the app the page shows, not the build', async () => {
  const stuckLoad = (page) =>
    loadShell({
      stop: left('request', NOW),
      now: NOW,
      session: { [RECOVERY_DONE]: 'restarted' },
      ...page
    });

  const shown = stuckLoad({ title: 'Kiln & Co', documentTitle: 'Something else' });
  await shown.booted;
  assert.equal(shown.stuck('impresspress-stopped-title').textContent, "Kiln & Co couldn't start");

  // A boot page with no title element of the shell's: the document's title.
  const overlaid = stuckLoad({ title: null, documentTitle: 'My own page' });
  await overlaid.booted;
  assert.equal(
    overlaid.stuck('impresspress-stopped-title').textContent,
    "My own page couldn't start"
  );

  // And a page that names nothing at all still says something true.
  const bare = stuckLoad({ title: null, documentTitle: '' });
  await bare.booted;
  assert.equal(bare.stuck('impresspress-stopped-title').textContent, "The app couldn't start");

  // The ordinary boot's progress line, the same way.
  const booting = loadShell({ now: NOW, title: 'Kiln & Co' });
  await booting.booted;
  assert.match(booting.status.textContent, /Loading Kiln & Co\.\.\.$/);
});

// With a full quota a version still installs — it keeps no runtime and loads
// it from the host (`installBinaries` in sw.js; `sw_runtime_kept.test.mjs`) —
// so "Reset" keeps its order: the replacement is brought in and activated,
// then the data is erased, which is what frees the space, then the app is
// entered.
test('a reset completes in its order: replacement in, then the erase, then the app', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    now: NOW
  });
  await shell.booted;

  await shell.stuck('impresspress-reset').click();

  assert.deepEqual(shell.events, [`register ${REPLACEMENT}`, ...ERASED, ...CLEARED]);
  assert.deepEqual(shell.opfs(), []);
  assert.equal(shell.probes.length, 1);
  assert.equal(shell.location.reloads, 1);
});

// ---------------------------------------------------------------------------
// The three bounds and the erase lock
// ---------------------------------------------------------------------------

// A deployment rolled back to a build from before versions were asked: its
// worker never answers the question. That is not a hang — the answer is
// waited for briefly (`RUNTIME_ANSWER_MS`) — and a worker that does not name
// the version that died is not that version.
test('an active worker that never says its version is another version than the one that died', async () => {
  const shell = loadShell({
    stop: left('start', NOW, { ...DEATH, runtime: NEW_RUNTIME }),
    registeredUrl: `${ORIGIN}/sw.js`,
    answersRuntime: false,
    now: NOW
  });
  await shell.booted;

  assert.deepEqual(shell.registeredUrls, []);
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.deepEqual(shell.recovered(), [DEATH.id]);
  assertEntered(shell);
});

// The erase and the start of a worker that would open the data take turns
// on one Web Lock (`ERASE_LOCK`; sw.js takes it around `initialize()`).
test('the erase holds the erase lock', async () => {
  const reset = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    now: NOW
  });
  await reset.booted;
  await reset.stuck('impresspress-reset').click();
  assert.ok(reset.erasedHolding.length > 0);
  for (const locks of reset.erasedHolding) assert.ok(locks.includes('__impresspress_erase'), locks);
});

// A version can install and then not activate — Chromium has been seen to
// leave one `installed` with nothing in its way. A shell does not wait on it
// silently: after the control wait it says so and offers the choices.
/// Resolve once `shell` shows the element `id` — for a boot that is still
/// waiting (its `booted` does not settle while the version it waits for has
/// not activated).
async function shown(shell, id) {
  while (!shell.stuck(id)) await new Promise((resolve) => setImmediate(resolve));
}

test('a new version that does not activate is waited for, then asked about', async () => {
  const shell = loadShell({ installs: 'stalls', now: NOW });
  await shown(shell, 'impresspress-wait');

  assert.equal(shell.stuck('impresspress-stopped-title').textContent, 'Kiln & Co is taking a long time to start');
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The new version has not started yet, after 10 seconds.'
  );
  assert.ok(shell.stuck('impresspress-restart'));
  assert.ok(shell.stuck('impresspress-reset'));
  assert.equal(shell.probes.length, 0, 'nothing was asked of a version that is not in place');

  shell.stuck('impresspress-wait').click();
  await shown(shell, 'impresspress-wait');
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The new version has not started yet, after 20 seconds.'
  );
});

// The version the not-started screen is about is the one that has not
// activated — installed and waiting, as Chromium has been seen to leave one
// with nothing in its way. "Restart it" and the reset there register a
// replacement over it: one more wait for that same version is no way out.
// (Registering anew is what gives the browser a new install to activate on.)
// Stuck either way: installed and waiting, or still installing.
for (const [button, label] of [
  ['impresspress-restart', 'Restart it'],
  ['impresspress-reset', 'the reset']
]) {
  for (const [installs, slot, state] of [
    ['stalls', 'waiting', 'installed'],
    ['stalls-installing', 'installing', 'installing']
  ]) {
    test(`${label} on the not-started screen registers a replacement over the version that has not started (${state})`, async () => {
      const shell = loadShell({ installs, registeredUrl: `${ORIGIN}/sw.js`, now: NOW });
      await shown(shell, button);
      const stalled = shell.registration()[slot];
      assert.equal(stalled.state, state);

      shell.stuck(button).click();
      // Bounded: a button that only waits again registers nothing, ever.
      for (let turn = 0; turn < 1_000 && shell.registeredUrls.length < 2; turn += 1) {
        await new Promise((resolve) => setImmediate(resolve));
      }

      assert.deepEqual(shell.registeredUrls, [`${ORIGIN}/sw.js`, REPLACEMENT]);
      const replacing = shell.registration()[slot];
      assert.notEqual(replacing, stalled);
      assert.equal(replacing.scriptURL, `${ORIGIN}${REPLACEMENT}`);
    });
  }
}

// The erase comes BEFORE the replacement loads anything: the runtime holds
// the database in memory and writes it back on every flush, so an erase
// after it has loaded would be undone. ERASE_LOCK is taken before the
// replacement is registered (no worker that could load the data exists
// before then) and let go once the erase is done; sw.js waits for it before
// loading.
test('a reset whose replacement cannot be registered erases nothing and lets the lock go', async () => {
  const shell = loadShell({
    stop: left('start'),
    now: NOW,
    session: { [RECOVERY_DONE]: 'restarted' },
    registerFails: new TypeError('Failed to register a ServiceWorker: ServiceWorker script evaluation failed')
  });
  await shell.booted;
  await shell.stuck('impresspress-reset').click();

  assert.ok(shell.registeredHolding[0].includes('__impresspress_erase'));
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.deepEqual(shell.heldNow(), []);
});

// A button may find the old worker ALIVE: it erases only once its
// replacement has activated (the old worker is then done writing), and
// holds the erase lock from before registering until then, so the
// replacement cannot load the data first.
test('a reset holds the erase lock from before registering until its erase, after activation', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    now: NOW
  });
  await shell.booted;

  await shell.stuck('impresspress-reset').click();

  assert.deepEqual(shell.events, [`register ${REPLACEMENT}`, ...ERASED, ...CLEARED]);
  for (const locks of [shell.registeredHolding[0], shell.erasedHolding[0]]) {
    assert.ok(locks.includes('__impresspress_erase'), locks);
  }
  assert.deepEqual(shell.heldNow(), []);
  assert.deepEqual(shell.opfs(), []);
});

test('"Restart it" takes no erase lock', async () => {
  const shell = loadShell({ installs: 'stalls', now: NOW });
  await shown(shell, 'impresspress-restart');

  shell.stuck('impresspress-restart').click();
  while (shell.registeredHolding.length < 2) await new Promise((resolve) => setImmediate(resolve));

  assert.ok(shell.registeredHolding.slice(1).every((locks) => !locks.includes('__impresspress_erase')));
});

// A button that ERASES does not leave the transition to a version already
// in place: that version may have loaded the data — into memory, written
// back on its next flush — and the erase after it would be undone. It brings
// in its own replacement, which waits for the erase before it loads.
test('a reset registers its own replacement even over a version already in place', async () => {
  const shell = loadShell({
    stop: left('start', NOW, { ...DEATH, runtime: OLD_RUNTIME }),
    session: { [RECOVERY_DONE]: 'restarted' },
    registeredUrl: `${ORIGIN}/sw.js`,
    update: 'active',
    now: NOW
  });
  await shell.booted;

  await shell.stuck('impresspress-reset').click();

  assert.deepEqual(shell.registeredUrls, [REPLACEMENT]);
  assert.deepEqual(shell.opfs(), []);
});

// …while one that keeps the data still leaves it to that version.
test('a button that keeps the data leaves the transition to a version already in place', async () => {
  const shell = loadShell({
    stop: left('request', NOW, { ...DEATH, runtime: OLD_RUNTIME }),
    session: { [RECOVERY_DONE]: 'restarted' },
    registeredUrl: `${ORIGIN}/sw.js`,
    update: 'active',
    now: NOW
  });
  await shell.booted;

  await shell.stuck('impresspress-retry').click();

  assert.deepEqual(shell.registeredUrls, []);
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
});

// The choice screen does not stop the wait under it. A reset waiting there
// holds the erase lock its replacement waits for: when the replacement
// activates, the reset erases and enters the app without anyone clicking.
test('a reset whose replacement activates after the choice is shown carries on by itself', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    installs: 'late',
    now: NOW
  });
  await shell.booted;

  shell.stuck('impresspress-reset').click();
  await shown(shell, 'impresspress-wait');
  while (shell.location.reloads === 0) await new Promise((resolve) => setTimeout(resolve, 5));

  assert.deepEqual(shell.events, [`register ${REPLACEMENT}`, 'activated late', ...ERASED, ...CLEARED]);
  assert.deepEqual(shell.opfs(), []);
  assert.deepEqual(shell.heldNow(), []);
});

// A browser can leave an installed version waiting although it asked to skip that
// (`whenActivated` in loader.js), so the page asks it once more. Only the first ask
// counts, so there is no second.
test('each installed version is asked once to take over', async () => {
  const shell = loadShell({ installs: 'stalls', registeredUrl: `${ORIGIN}/sw.js`, now: NOW });
  await shown(shell, 'impresspress-wait');
  const asked = [];
  const version = (name) => ({ state: 'installed', postMessage: ({ type }) => asked.push([name, type]) });
  for (const next of [version('second'), version('third')]) {
    shell.registration().waiting = next;
    shell.everySoOften();
    shell.everySoOften();
  }
  assert.deepEqual(asked, [
    ['second', 'impresspress-activate'],
    ['third', 'impresspress-activate']
  ]);
});

test('the page stops looking for a version to ask once it has activated, or could not be installed', async () => {
  const shell = loadShell({ installs: 'late', now: NOW });
  const asks = () => shell.asked.filter(({ type }) => type === 'impresspress-activate').length;
  await shown(shell, 'impresspress-wait');
  assert.equal(shell.everySoOften(), 1);
  assert.equal(asks(), 1);
  await shell.booted;
  assert.equal(shell.everySoOften(), 0);

  const failed = loadShell({ installs: false, now: NOW });
  await failed.booted;
  assert.equal(failed.everySoOften(), 0);
});

test('a version that is still installing, and one the person has given up on, is not asked to take over', async () => {
  for (const [installs, slot, expected] of [
    ['stalls-installing', 'installing', 0],
    ['stalls', 'waiting', 1]
  ]) {
    const shell = loadShell({ installs, registeredUrl: `${ORIGIN}/sw.js`, now: NOW });
    await shown(shell, 'impresspress-reset');
    const asked = [];
    shell.registration()[slot].postMessage = ({ type }) => asked.push(type);
    shell.everySoOften();
    assert.equal(asked.length, expected);
    shell.stuck('impresspress-reset').click();
    assert.equal(shell.everySoOften(), 0);
  }
});

// A probe answered "the app is being reset" (sw.js's `beingReset`: an erase
// is under way, so the worker loaded nothing) is not the app answering: the
// recovery flag stays, nothing navigates, and the shell waits for the
// erase and for the version it is for, then asks again.
test('a probe told the app is being reset waits and asks again, leaving the recovery flag alone', async () => {
  const resetting = () =>
    new Response(
      JSON.stringify({ error: 'Unavailable', message: 'x', code: 'app_resetting' }),
      { status: 503, headers: { 'Content-Type': 'application/json' } }
    );
  let asked = 0;
  let flagAtSecondProbe = null;
  const shell = loadShell({
    session: { [RECOVERY_DONE]: 'restarted' },
    registeredUrl: `${ORIGIN}/sw.js`,
    now: NOW,
    probe: () => {
      asked += 1;
      if (asked === 1) return resetting();
      flagAtSecondProbe = shell.session.getItem(RECOVERY_DONE);
      return new Response('<html>', { status: 200 });
    }
  });
  await shell.booted;

  assert.equal(shell.probes.length, 2);
  assert.ok(shell.statusLines.includes('The app is being reset…'), shell.statusLines);
  assert.equal(flagAtSecondProbe, 'restarted', 'the flag was left alone by the first answer');
  assert.equal(shell.session.getItem(RECOVERY_DONE), null, 'and cleared by the real one');
  assert.equal(shell.location.reloads, 1);
});

// ---------------------------------------------------------------------------
// A step that fails ends on a page with buttons that work
// ---------------------------------------------------------------------------

/// Load the shell again and again, as a browser does while the page navigates,
/// until a load stays: each load has the session and the record the one before
/// left. `options` are every load's. Throws if none stays.
async function untilItStays(first, options) {
  let next = first;
  for (let loads = 1; loads <= 5; loads += 1) {
    const shell = loadShell({ ...options, ...next });
    await shell.booted;
    if (shell.location.reloads + shell.location.replaced.length === 0) return { shell, loads };
    next = { session: sessionOf(shell), recovered: shell.recoveryRecord() };
  }
  throw new Error('the page never stops loading');
}

const deadAnswer = () => stoppedResponse(CAUSE, 'request', { ...DEATH, runtime: OLD_RUNTIME });

test('a replacement that is not installed leaves no record, and "Try again" brings in the next one', async () => {
  const shell = loadShell({ stop: left('request', NOW, DEATH), now: NOW, installs: 'after one' });
  await shell.booted;
  assertChoices(shell);
  assert.deepEqual(shell.recovered(), []);

  await shell.stuck('impresspress-retry').click();
  assert.deepEqual(shell.registeredUrls, [REPLACEMENT, REPLACEMENT]);
  assert.deepEqual(shell.recovered(), [DEATH.id], 'recorded once the replacement is in place');
  assertEntered(shell);
});

for (const button of ['retry', 'reset']) {
  for (const [how, options] of [
    ['installed', { installs: false }],
    ['registered', { registerFails: new TypeError('script evaluation failed') }]
  ]) {
    test(`"${button}", when the replacement cannot be ${how}: the two buttons are back, nothing is erased`, async () => {
      const shell = loadShell({
        stop: left('request', NOW, DEATH),
        session: { [RECOVERY_DONE]: 'restarted' },
        now: NOW,
        ...options
      });
      await shell.booted;
      for (let press = 1; press <= 2; press += 1) {
        await shell.stuck(`impresspress-${button}`).click();
        assert.equal(shell.stuck('impresspress-stopped-cause').textContent, STOPPED);
        assert.equal(
          shell.stuck(`impresspress-${button}`).textContent,
          button === 'retry' ? 'Try again' : 'Reset local data and reload'
        );
        assertChoices(shell);
        assert.deepEqual(shell.heldNow(), [], 'every lock is let go');
        assert.equal(shell.registerCalls.length, press);
      }
      assert.deepEqual(shell.recovered(), []);
      assert.deepEqual(shell.opfs(), ['app.sqlite']);
      assert.equal(shell.local.getItem('theme'), 'dark');
      assert.equal(shell.location.reloads, 0);
    });
  }
}

test('a dead worker that still answers is asked about, whatever is on record', async () => {
  const { shell, loads } = await untilItStays(
    { stop: left('request', NOW, DEATH), recovered: [{ id: DEATH.id, at: NOW }] },
    { registeredUrl: `${ORIGIN}/sw.js`, now: NOW, probe: deadAnswer }
  );
  assert.equal(loads, 2);
  assert.equal(shell.stuck('impresspress-stopped-cause').textContent, STOPPED);
  assertChoices(shell);
  assert.deepEqual(shell.recovered(), [], 'the record was not true');

  await shell.stuck('impresspress-retry').click();
  assert.deepEqual(shell.registeredUrls, [REPLACEMENT]);
});

test('a host that brings no replacement in does not keep the page loading', async () => {
  const { shell, loads } = await untilItStays(
    {},
    { registeredUrl: `${ORIGIN}/sw.js?recovery=1`, now: NOW, probe: deadAnswer, installs: true, update: 'fails' }
  );
  assert.ok(loads <= 3, `${loads} loads`);
  assertChoices(shell);
});

test('continuing with data that could not be erased, when the app cannot be asked, ends on the buttons', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    eraseFails: ['app.sqlite'],
    now: NOW,
    probe: unreadable
  });
  await shell.booted;
  await shell.stuck('impresspress-reset').click();
  assert.deepEqual(shell.heldNow(), []);
  assert.equal(shell.local.getItem('theme'), 'dark', 'nothing else is emptied either');
  await shell.stuck('impresspress-continue').click();
  assertUnreadableSaid(shell);
});

// An answer nothing can be read from: the step after the question fails.
const unreadable = () => ({
  get status() {
    throw new Error('no answer to read');
  }
});

/// The page says that, with two buttons that work.
function assertUnreadableSaid(shell) {
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The app could not be loaded: no answer to read'
  );
  assertChoices(shell);
}

test('"Keep waiting", when the app cannot be asked, ends on the buttons', async () => {
  const shell = loadShell({ timesOut: 2, now: NOW, probe: unreadable });
  await shell.booted;
  await shell.stuck('impresspress-wait').click();
  assertUnreadableSaid(shell);
});

test('a page that waited for a reset, and cannot ask the app after it, ends on the buttons', async () => {
  let asked = 0;
  const shell = loadShell({
    registeredUrl: `${ORIGIN}/sw.js`,
    now: NOW,
    probe: () => {
      asked += 1;
      return asked > 1
        ? unreadable()
        : new Response(JSON.stringify({ code: 'app_resetting' }), { status: 503 });
    }
  });
  await shell.booted;
  assert.equal(asked, 2);
  assertUnreadableSaid(shell);
});

test('a new version in place, and still the answer of the one before it: asked about, not loaded for ever', async () => {
  const { shell, loads } = await untilItStays(
    { stop: left('request', NOW, { ...DEATH, runtime: OLD_RUNTIME }) },
    { registeredUrl: `${ORIGIN}/sw.js`, update: 'active', now: NOW, probe: deadAnswer }
  );
  assert.equal(loads, 2);
  assert.equal(shell.stuck('impresspress-stopped-cause').textContent, STOPPED);
  assertChoices(shell);
});

test('"Keep waiting" goes on with the worker another tab has brought in meanwhile', async () => {
  const shell = loadShell({ registeredUrl: `${ORIGIN}/sw.js`, timesOut: 2, now: NOW });
  await shell.booted;
  await shell.replaceElsewhere();
  const brought = shell.controller();
  await shell.stuck('impresspress-wait').click();
  assert.equal(shell.controller(), brought);
  assertEntered(shell);
  assert.equal(shell.registeredUrls.length, 1, 'nothing is replaced');
});

test('"Keep waiting" goes on with the version in place when one that comes in cannot be installed', async () => {
  const shell = loadShell({ registeredUrl: `${ORIGIN}/sw.js`, timesOut: 2, now: NOW });
  await shell.booted;
  await shell.failElsewhere();
  await shell.stuck('impresspress-wait').click();
  assertEntered(shell);
});

test('"Continue without erasing" does so too', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    registeredUrl: `${ORIGIN}/sw.js`,
    eraseFails: ['app.sqlite'],
    now: NOW
  });
  await shell.booted;
  await shell.stuck('impresspress-reset').click();
  await shell.replaceElsewhere();
  await shell.stuck('impresspress-continue').click();
  assertEntered(shell);
});

test('a page told the app is being reset, in a browser that gives it no lock, ends on the buttons', async () => {
  const shell = loadShell({
    registeredUrl: `${ORIGIN}/sw.js`,
    eraseLockTaken: 'refused',
    now: NOW,
    probe: () => new Response(JSON.stringify({ code: 'app_resetting' }), { status: 503 })
  });
  await shell.booted;
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    'The app could not be loaded: no locks here'
  );
  assertChoices(shell);
});

// ---------------------------------------------------------------------------
// What a reset holds, and in what order
// ---------------------------------------------------------------------------

test('the erase lock is asked for first, and never while the recovery lock is held', async () => {
  const shell = loadShell({
    stop: left('request', NOW, DEATH),
    session: { [RECOVERY_DONE]: 'restarted' },
    now: NOW
  });
  await shell.booted;
  shell.asking.length = 0;
  await shell.stuck('impresspress-reset').click();
  assert.deepEqual(shell.asking, [
    { name: ERASE_LOCK, holding: [] },
    { name: RECOVERY_LOCK, holding: [ERASE_LOCK] }
  ]);
});

const RESET_ELSEWHERE =
  'The app is being reset in another tab, and that has not finished. ' +
  'Finish it in that tab, or close that tab.';

/// Let everything that can go on without a timer go on.
const settled = () => new Promise((resolve) => setTimeout(resolve, 5));

test('a reset waits for the one in another tab, and says so when that one does not end', async () => {
  const waiting = async () => {
    const shell = loadShell({
      stop: left('request', NOW, DEATH),
      session: { [RECOVERY_DONE]: 'restarted' },
      eraseLockTaken: true,
      now: NOW
    });
    await shell.booted;
    const pressed = shell.stuck('impresspress-reset').click();
    await settled();
    assert.deepEqual(shell.events, [], 'nothing is brought in or erased meanwhile');
    return { shell, pressed };
  };

  const given = await waiting();
  given.shell.giveEraseLock();
  await given.pressed;
  assert.deepEqual(given.shell.events, [`register ${REPLACEMENT}`, ...ERASED, ...CLEARED]);
  assert.equal(given.shell.eraseWaitOver(), false, 'the wait is over');

  const never = await waiting();
  assert.equal(never.shell.eraseWaitOver(), true);
  await never.pressed;
  assertChoices(never.shell);
  assert.equal(never.shell.stuck('impresspress-stopped-cause').textContent, RESET_ELSEWHERE);
  assert.match(never.shell.stuck('impresspress-stopped-next').textContent, /^You can try again, /);
  assert.deepEqual(never.shell.opfs(), ['app.sqlite']);
});

test('a page told the app is being reset waits for that reset, and asks the person when it does not end', async () => {
  const waiting = async () => {
    let asked = 0;
    const shell = loadShell({
      registeredUrl: `${ORIGIN}/sw.js`,
      eraseLockTaken: true,
      now: NOW,
      probe: () => {
        asked += 1;
        if (asked > 1) return new Response('<html>', { status: 200 });
        return new Response(JSON.stringify({ code: 'app_resetting' }), { status: 503 });
      }
    });
    while (!shell.statusLines.includes('The app is being reset…')) await settled();
    await settled();
    assert.equal(shell.probes.length, 1, 'the app is not asked again meanwhile');
    return shell;
  };

  const given = await waiting();
  given.giveEraseLock();
  await given.booted;
  assert.equal(given.location.reloads, 1);

  const never = await waiting();
  assert.equal(never.eraseWaitOver(), true);
  await never.booted;
  assert.equal(never.location.reloads, 0);
  assert.equal(never.stuck('impresspress-stopped-cause').textContent, RESET_ELSEWHERE);
  assert.match(never.stuck('impresspress-stopped-next').textContent, /^You can keep waiting\. /);
  never.giveEraseLock();
  await never.stuck('impresspress-wait').click();
  assert.equal(never.location.reloads, 1);
});

for (const button of ['restart', 'reset']) {
  test(`a reset that waits for its replacement lets the erase lock go when the person starts over ("${button}")`, async () => {
    const shell = loadShell({
      stop: left('request', NOW, DEATH),
      session: { [RECOVERY_DONE]: 'restarted' },
      installs: 'stalls',
      now: NOW
    });
    await shell.booted;
    shell.stuck('impresspress-reset').click();
    await shown(shell, 'impresspress-restart');
    assert.deepEqual(shell.heldNow(), [ERASE_LOCK]);
    assert.equal(shell.registeredHolding.length, 1);

    shell.stuck(`impresspress-${button}`).click();
    for (let turn = 0; turn < 1_000 && shell.registeredHolding.length < 2; turn += 1) {
      await new Promise((resolve) => setImmediate(resolve));
    }
    assert.deepEqual(
      shell.registeredHolding[1],
      button === 'reset' ? [ERASE_LOCK, RECOVERY_LOCK] : [RECOVERY_LOCK]
    );
  });
}

// ---------------------------------------------------------------------------
// A host that does not answer for the worker's script
// ---------------------------------------------------------------------------

const SW = `${ORIGIN}/sw.js`;
const DEAD = { ...DEATH, runtime: OLD_RUNTIME };

/// Enough turns for everything that is not waiting for the host to have run.
async function settle() {
  for (let turn = 0; turn < 20; turn += 1) await new Promise((resolve) => setTimeout(resolve, 1));
}

/// The page says that the files have not all arrived, offers one button, holds
/// no lock and has erased nothing.
function assertNotArriving(shell, { spent = null, stopped = false } = {}) {
  assert.ok(shell.stuck('impresspress-stopped-title'), 'the page says something');
  assert.equal(
    shell.stuck('impresspress-stopped-title').textContent,
    "Kiln & Co's files have not all arrived"
  );
  // As long as a slow line may take: there is nothing to start meanwhile.
  assert.equal(
    shell.stuck('impresspress-stopped-cause').textContent,
    stopped
      ? `${STOPPED} — the files to restart it have not all arrived after 90 seconds.`
      : 'They have not all arrived after 90 seconds.'
  );
  assert.equal(shell.stuck('impresspress-reload').textContent, 'Try again');
  for (const id of ['retry', 'reset', 'restart', 'wait', 'continue']) {
    assert.equal(shell.stuck(`impresspress-${id}`), null, id);
  }
  assert.deepEqual(shell.heldNow(), [], 'every lock is let go');
  assert.equal(shell.registered(), 0);
  assert.deepEqual(shell.opfs(), ['app.sqlite']);
  assert.equal(shell.local.getItem('theme'), 'dark');
  assert.deepEqual(shell.recovered(), []);
  assert.equal(shell.session.getItem(RECOVERY_DONE), spent, 'no recovery is noted that was not made');
  assert.equal(shell.probes.length, 0);
  assert.equal(shell.location.reloads, 0);
}

const assertNoneSilent = (shell) => assert.doesNotMatch(shell.warnings.join(), /has not answered/);

test('a first visit on a slow line starts by itself once the worker has arrived', async () => {
  const shell = loadShell({ hostSilent: ['register'] });
  shell.holdWaits();
  await settle();
  assert.equal(shell.stuck('impresspress-reload'), null);
  shell.answerLate('resolve', { active: shell.controller(), installing: null, waiting: null });
  await settle();
  assertEntered(shell);
  assert.deepEqual(shell.waitsOver(), [90_000]);
  await settle();
  assert.equal(shell.probes.length, 1);
  assert.equal(shell.stuck('impresspress-reload'), null);
});

test('a first visit whose worker does not arrive says so, and "Try again" reloads', async () => {
  for (const [how, value] of [
    ['resolve', { active: null, installing: null, waiting: null }],
    ['reject', new TypeError('Failed to fetch the script')]
  ]) {
    const shell = loadShell({ hostSilent: ['register'] });
    await settle();
    assertNotArriving(shell);

    // The answer that comes after all starts nothing.
    assert.equal(shell.answerLate(how, value), 1);
    await settle();
    assertNotArriving(shell);

    await shell.stuck('impresspress-reload').click();
    assert.equal(shell.location.reloads, 1);
    assert.equal(shell.registerCalls.length, 1);
  }
});

for (const call of ['update', 'register']) {
  test(`a returning visit starts the version in place when the host does not answer (${call})`, async () => {
    for (const how of ['resolve', 'reject']) {
      const shell = loadShell({ registeredUrl: SW, hostSilent: [call] });
      await settle();
      assert.equal(shell.stuck('impresspress-stopped-title'), null);
      assertEntered(shell);
      assert.equal(shell.probes.length, 1);
      assert.match(shell.warnings.join(), /within 10 seconds/, 'there is a version to start meanwhile');

      assert.equal(shell.answerLate(how, how === 'resolve' ? shell.registration() : new Error('late')), 1);
      await settle();
      assert.equal(shell.probes.length, 1, 'a late answer starts nothing');
      assert.equal(shell.location.reloads, 1);
      assert.deepEqual(shell.heldNow(), []);
    }
  });
}

for (const call of ['update', 'replace']) {
  test(`a dead worker is not replaced while the host does not answer, and the lock is let go (${call})`, async () => {
    for (const how of ['resolve', 'reject']) {
      const shell = loadShell({
        registeredUrl: SW,
        stop: left('request', NOW, DEAD),
        now: NOW,
        hostSilent: [call]
      });
      await settle();
      assertNotArriving(shell, { stopped: true });

      assert.equal(shell.answerLate(how, how === 'resolve' ? shell.registration() : new Error('late')), 1);
      await settle();
      assertNotArriving(shell, { stopped: true });
      await shell.stuck('impresspress-reload').click();
      assert.equal(shell.location.reloads, 1);
    }
  });

  test(`"Try again" for a dead worker says that its files do not arrive (${call})`, async () => {
    const shell = loadShell({
      registeredUrl: SW,
      stop: left('request', NOW, DEAD),
      session: { [RECOVERY_DONE]: 'erase-failed' },
      now: NOW,
      hostSilent: [call]
    });
    await shell.booted;
    shell.stuck('impresspress-retry').click();
    await settle();
    assertNotArriving(shell, { spent: 'erase-failed', stopped: true });
  });

  test(`"Restart it" goes on with the version in place while the host does not answer (${call})`, async () => {
    const shell = loadShell({ path: '/b/admin', registeredUrl: SW, now: NOW, timesOut: 2, hostSilent: [call] });
    await settle();
    assert.ok(shell.stuck('impresspress-restart'), 'the page asks');
    shell.stuck('impresspress-restart').click();
    await settle();
    assert.ok(
      shell.statusLines.includes(
        "The new files have not all arrived. Going on with the version that is here…"
      ),
      shell.statusLines
    );
    assert.match(shell.warnings.join(), /within 10 seconds/);
    assertEntered(shell, `${ORIGIN}/`);
    assert.deepEqual(shell.heldNow(), []);
    shell.answerLate('reject', new Error('late'));
    await settle();
    assert.deepEqual(shell.location.replaced, [`${ORIGIN}/`]);
  });

  test(`a reset erases nothing and says why while the host does not answer (${call})`, async () => {
    const shell = loadShell({ path: '/b/admin', registeredUrl: SW, now: NOW, timesOut: 2, hostSilent: [call] });
    await settle();
    assert.ok(shell.stuck('impresspress-reset'), 'the page asks');
    shell.stuck('impresspress-reset').click();
    await settle();
    assert.equal(shell.stuck('impresspress-reload')?.textContent, 'Try again');
    assert.equal(
      shell.stuck('impresspress-stopped-cause').textContent,
      'They have not all arrived after 90 seconds.'
    );
    shell.answerLate('resolve', shell.registration());
    await settle();
    assert.deepEqual(shell.heldNow(), [], 'the erase lock is let go');
    assert.deepEqual(shell.opfs(), ['app.sqlite']);
    assert.equal(shell.local.getItem('theme'), 'dark');
    assert.deepEqual(shell.location.replaced, []);
  });
}

test('a newer version already in place is started when the host does not answer', async () => {
  const shell = loadShell({
    registeredUrl: SW,
    stop: left('request', NOW, { ...DEATH, runtime: '/app_bg-cccccccc.wasm' }),
    now: NOW,
    hostSilent: ['update']
  });
  await settle();
  assertEntered(shell);
  assert.deepEqual(shell.registeredUrls, []);
  assert.match(shell.warnings.join(), /within 10 seconds/);
});

test('files that can no longer be read are said, whether or not the host answers', async () => {
  const shell = loadShell({
    registeredUrl: SW,
    stop: left('content', NOW, DEAD),
    now: NOW,
    hostSilent: ['update']
  });
  shell.holdWaits();
  await settle();
  assert.deepEqual(shell.waitsOver(), [10_000], 'there is a screen to show meanwhile');
  await settle();
  assert.equal(shell.stuck('impresspress-stopped-title')?.textContent, "Kiln & Co couldn't start");
  assert.equal(shell.stuck('impresspress-stopped-cause').textContent, `${CAUSE}.`);
  assertChoices(shell);
  assertUntouched(shell);
  assert.deepEqual(shell.heldNow(), []);
});

// An install ends in one of three ways, and in two of them the version stays.
for (const [end, slot, state] of [
  ['completed', 'waiting', 'installed'],
  ['completed and activated', 'active', 'activated'],
  ['discarded', null, 'redundant']
]) {
  for (const answers of [true, false]) {
    test(`the host has its whole time again once another version’s install is ${end} (it ${answers ? 'answers' : 'stays silent'})`, async () => {
      const shell = loadShell({
        path: '/b/admin',
        registeredUrl: SW,
        installs: 'stalls-installing',
        now: NOW,
        hostSilent: ['replace']
      });
      await shown(shell, 'impresspress-restart');
      shell.holdWaits();
      shell.stuck('impresspress-restart').click();
      await settle();

      // The install ends late in the wait, which then runs out.
      const registration = shell.registration();
      const other = registration.installing;
      registration.installing = null;
      other.state = state;
      if (slot) registration[slot] = other;
      other.fire();
      assert.deepEqual(shell.waitsOver(), [10_000]);
      await settle();
      assertNoneSilent(shell);
      assert.equal(shell.probes.length, 0, 'the host is still waited for');

      if (!answers) {
        assert.deepEqual(shell.waitsOver(), [10_000]);
        await settle();
        assert.match(shell.warnings.join(), /has not answered/);
        assert.equal(shell.probes.length, 1);
        return;
      }
      // Its answer is the replacement, and the app starts on that.
      registration.waiting = null;
      registration.active = Object.assign(shell.controller(), { state: 'activated' });
      shell.answerLate('resolve', registration);
      await settle();
      assert.ok(shell.statusLines.includes('Waiting for the new version to start…'), shell.statusLines);
      assertNoneSilent(shell);
      assertEntered(shell, `${ORIGIN}/`);
    });
  }
}

// A first visit reloaded between the install and the activation.
for (const call of ['update', 'register']) {
  test(`a version that is installed and not yet active is one to go on with (${call})`, async () => {
    const shell = loadShell({ registeredUrl: { waiting: SW }, installs: 'stalls', hostSilent: [call] });
    shell.holdWaits();
    await settle();
    assert.deepEqual([...new Set(shell.waitsOver())], [10_000]);
    await settle();
    assert.equal(shell.stuck('impresspress-reload'), null, 'its files are here');
    if (call === 'register') return;

    const registration = shell.registration();
    const installed = registration.waiting;
    registration.waiting = null;
    registration.active = Object.assign(installed, { state: 'activated' });
    installed.fire();
    await settle();
    assertEntered(shell);
  });
}

// The registration is there from the visit before, and the version it brings in
// shows only once `register()` has answered.
test('a first visit reloaded during the download asks for no update, and the app starts', async () => {
  const shell = loadShell({ registeredUrl: {}, installs: 'stalls-installing', hostSilent: ['update'] });
  shell.holdWaits();
  await settle();
  const registration = shell.registration();
  const coming = registration.installing;
  assert.equal(coming.state, 'installing');
  assert.equal(shell.updates(), 0, 'the version coming in is the newest there is');

  registration.installing = null;
  registration.active = Object.assign(coming, { state: 'activated' });
  coming.fire();
  await settle();
  assertEntered(shell);
  assert.equal(shell.updates(), 0);
  assertNoneSilent(shell);
});

// The browser does one thing after the other for a registration: while a version
// installs, `register()` answers only after it.
test('a restart waits for as long as another version is still being downloaded', async () => {
  const shell = loadShell({
    path: '/b/admin',
    registeredUrl: SW,
    installs: 'stalls-installing',
    now: NOW,
    hostSilent: ['replace']
  });
  await shown(shell, 'impresspress-restart');
  shell.stuck('impresspress-restart').click();
  await settle();
  assert.equal(shell.registerCalls.length, 2);
  assert.equal(shell.status.textContent, 'Waiting for the browser to finish this download…');
  assert.equal(shell.probes.length, 0);

  // That download is over, and nothing answers for the replacement.
  shell.registration().installing = null;
  await settle();
  assertEntered(shell, `${ORIGIN}/`);
});

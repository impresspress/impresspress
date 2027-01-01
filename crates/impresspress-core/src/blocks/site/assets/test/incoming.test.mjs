// What another tab hands over (`incoming.js`): from whom it is taken, and how
// it is asked for.
import test from 'node:test';
import assert from 'node:assert/strict';
import { takeFiles } from './load.mjs';

const SANDBOX = 'https://sandbox.impresspress.org';
const FILES = {
  type: 'impresspress-site:files',
  protocol: 1,
  round: null,
  base: null,
  published_at: null,
  files: [{ path: 'index.html', bytes: new ArrayBuffer(3) }],
};

/** Let time pass. A timer that a timer sets counts from the end of a tick. */
function pass(t, seconds) {
  for (let n = 0; n < seconds; n += 1) t.mock.timers.tick(1000);
}

/** A tab that another one opened, and what it does. */
function open(t, addresses = [SANDBOX]) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const said = [];
  const taken = [];
  let silences = 0;
  let hear;
  const opener = {
    postMessage: (message, address) => said.push([address, message]),
  };
  const window = {
    opener,
    addEventListener: (_type, listener) => (hear = listener),
    setTimeout: (...args) => setTimeout(...args),
    clearTimeout: (timer) => clearTimeout(timer),
  };
  const ask = takeFiles({
    window,
    addresses,
    onFiles: (files) => taken.push(files),
    onSilence: () => (silences += 1),
  });
  return {
    window,
    opener,
    said,
    taken,
    ask,
    hear: (message) => hear({ source: opener, origin: SANDBOX, data: FILES, ...message }),
    silences: () => silences,
  };
}

test('files from another address are ignored', (t) => {
  const tab = open(t);
  for (const message of [
    { origin: 'https://sandbox.impresspress.org.evil.example' },
    { origin: 'https://sandbox.impresspress.org:8443' },
    { origin: 'http://sandbox.impresspress.org' },
    { origin: 'https://impresspress.org' },
    { origin: 'null' },
    { source: { postMessage() {} } },
    { source: null },
  ]) {
    tab.hear(message);
  }
  // Neither has a tab any more.
  tab.window.opener = null;
  tab.hear({ source: null });
  assert.deepEqual([tab.taken, tab.said], [[], []]);
});

test('what is not a set of files is ignored', (t) => {
  const tab = open(t);
  for (const data of [
    null,
    'files',
    { ...FILES, type: 'impresspress-site:ready' },
    { ...FILES, protocol: 2 },
    { ...FILES, round: undefined },
    { ...FILES, round: '7' },
    { ...FILES, base: undefined },
    { ...FILES, base: '3' },
    { ...FILES, base: -1 },
    { ...FILES, base: 3 },
    { ...FILES, published_at: '2026-12-30T14:05:00Z' },
    { ...FILES, base: 3, published_at: 5 },
    { ...FILES, files: { 0: FILES.files[0] } },
    { ...FILES, files: [null] },
    { ...FILES, files: [{ path: 'index.html', bytes: 'text' }] },
    { ...FILES, files: [{ bytes: new ArrayBuffer(3) }] },
  ]) {
    tab.hear({ data });
  }
  assert.deepEqual([tab.taken, tab.said], [[], []]);
});

test('it asks until it is answered and then stops', (t) => {
  const other = 'http://localhost:8788';
  const tab = open(t, [SANDBOX, other]);
  tab.ask();
  const { round } = tab.said[0][1];
  assert.ok(Number.isSafeInteger(round));
  const ready = { type: 'impresspress-site:ready', protocol: 1, round };
  const once = [
    [SANDBOX, ready],
    [other, ready],
  ];
  assert.deepEqual(tab.said, once);
  pass(t, 2);
  assert.deepEqual(tab.said, [...once, ...once, ...once]);

  tab.said.length = 0;
  tab.hear({ data: { ...FILES, round } });
  assert.deepEqual(tab.taken, [
    { from: SANDBOX, round, base: null, published_at: null, files: FILES.files },
  ]);
  const received = { type: 'impresspress-site:received', protocol: 1 };
  assert.deepEqual(tab.said, [[SANDBOX, received]]);
  pass(t, 100);
  assert.equal(tab.said.length, 1);
  assert.equal(tab.silences(), 0);

  // The sandbox may have more later.
  tab.hear({ data: { ...FILES, base: 4, published_at: '2026-12-30T14:05:00Z' } });
  assert.equal(tab.taken[1].base, 4);
});

test('silence is said after a minute', (t) => {
  const tab = open(t);
  tab.ask();
  pass(t, 59);
  assert.deepEqual([tab.said.length, tab.silences()], [60, 0]);
  pass(t, 1);
  assert.deepEqual([tab.said.length, tab.silences()], [60, 1]);
  pass(t, 100);
  assert.deepEqual([tab.said.length, tab.silences()], [60, 1]);

  // An answer that comes after all is taken, and it can ask again.
  tab.hear({ data: { ...FILES, round: tab.said[0][1].round } });
  assert.equal(tab.taken.length, 1);
  tab.ask();
  assert.equal(tab.said.length, 62);
});

test('without a tab to ask the silence is known at once', (t) => {
  const tab = open(t);
  tab.window.opener = null;
  tab.ask();
  assert.equal(tab.silences(), 1);
  pass(t, 100);
  assert.equal(tab.silences(), 1);
});

test('one answer is taken for a round, however many come', (t) => {
  const tab = open(t);
  tab.ask();
  pass(t, 59);
  const { round } = tab.said[0][1];
  assert.ok(tab.said.every(([, it]) => it.round === round));
  // The other tab slept, and answers each time that it was asked.
  tab.said.length = 0;
  for (let n = 0; n < 60; n += 1) tab.hear({ data: { ...FILES, round } });
  assert.deepEqual([tab.taken.length, tab.said.length], [1, 1]);

  // Another round is asked for, and a late answer to the first is none to it.
  tab.ask();
  const next = tab.said.at(-1)[1].round;
  assert.notEqual(next, round);
  tab.hear({ data: { ...FILES, round } });
  assert.equal(tab.taken.length, 1);
  tab.hear({ data: { ...FILES, round: next } });
  assert.equal(tab.taken.length, 2);

  // What the sandbox sends of its own accord is always taken.
  tab.hear({});
  tab.hear({});
  assert.equal(tab.taken.length, 4);
});

test('pages that come of their own accord end the asking', (t) => {
  const tab = open(t);
  tab.ask();
  tab.hear({});
  pass(t, 100);
  assert.deepEqual([tab.said.length, tab.silences()], [2, 0]);
});

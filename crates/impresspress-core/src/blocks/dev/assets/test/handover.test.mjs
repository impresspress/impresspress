// How a site is handed over (`handover.js`): what the other tab is told, and
// what whoever pressed is told. Run with
// `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { handOver, settle } from './load.mjs';

const SITE = 'https://bakery.example';
const WWW = 'https://www.bakery.example';

const ready = (round) => ({ type: 'impresspress-site:ready', protocol: 1, round });
const RECEIVED = { type: 'impresspress-site:received', protocol: 1 };
const PUBLISHED = { type: 'impresspress-site:published', protocol: 1, version: 1 };

/** A set of pages, new each time, as they are read. */
const pages = (text = 'hi') => [{ path: 'index.html', bytes: new TextEncoder().encode(text).buffer }];

/** A page that hands over. `files` gives its pages, and `opens` whether a tab opens. */
function page(t, { files = async () => pages(), opens = true } = {}) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const log = [];
  const states = [];
  let hear;
  const site = () => {
    const sent = [];
    return {
      sent,
      focus: () => log.push('focus'),
      postMessage: (message, address) => sent.push([address, message]),
    };
  };
  const tab = site();
  const opener = site();
  const window = {
    opener,
    location: { origin: 'https://build.example' },
    open(address, name) {
      log.push(`open ${address} ${name}`);
      return opens ? tab : null;
    },
    addEventListener: (_type, listener) => (hear = listener),
    removeEventListener: (_type, listener) => {
      if (hear === listener) hear = () => {};
    },
    setTimeout: (...args) => setTimeout(...args),
    clearTimeout: (timer) => clearTimeout(timer),
  };
  const handing = handOver({
    window,
    address: SITE,
    files: () => {
      log.push('read');
      return files();
    },
    onState: (name, detail) => states.push(detail ? [name, detail] : name),
  });
  /** What the page hears, from the site in its tab unless it says otherwise. */
  const says = async (data, { source = tab, origin = SITE } = {}) => {
    hear({ source, origin, data });
    await settle();
  };
  return { handing, tab, opener, site, log, states, says };
}

const rounds = ({ sent }) => sent.map(([, message]) => message.round);
const text = ([, { files }]) => new TextDecoder().decode(files[0].bytes);

test('the tab opens and comes to the front before anything is awaited', (t) => {
  const { handing, log, states } = page(t);
  handing.open();
  assert.deepEqual(log, [`open ${SITE}/b/site impresspress-site`, 'focus', 'read']);
  assert.deepEqual(states, ['waiting']);
});

test('the site gets the pages when it asks, at its address', async (t) => {
  const { handing, tab, states, says } = page(t);
  handing.open();
  await settle();
  assert.deepEqual(tab.sent, [], 'not before');
  await says(ready(7));
  const type = 'impresspress-site:files';
  assert.deepEqual(tab.sent, [[SITE, { type, protocol: 1, round: 7, base: null, files: pages() }]]);
  await says(RECEIVED);
  await says(PUBLISHED);
  assert.deepEqual([...new Set(states)], ['waiting', 'arrived', 'published']);
});

test('a round is answered once', async (t) => {
  const { handing, tab, says } = page(t);
  handing.open();
  await Promise.all([says(ready(7)), says(ready(7)), says(ready(7))]);
  await says(ready(7));
  assert.deepEqual(rounds(tab), [7]);
});

test('another round gets the pages as they are then', async (t) => {
  let now = 'one';
  const { handing, tab, says } = page(t, { files: async () => pages(now) });
  handing.open();
  now = 'two';
  await says(ready(7));
  await says(ready(8));
  assert.deepEqual(tab.sent.map(text), ['one', 'two']);
});

test('another origin gets nothing', async (t) => {
  const { handing, tab, states, says } = page(t);
  handing.open();
  for (const origin of [
    'https://bakery.example.evil.example',
    'https://bakery.example:8443',
    'http://bakery.example',
    'null',
  ]) {
    await says(ready(7), { origin });
    await says(ready(8), { origin, source: { postMessage: assert.fail } });
  }
  assert.deepEqual(tab.sent, []);
  assert.ok(!states.includes('arrived'));
});

test('what is no message of a site is ignored', async (t) => {
  const { handing, tab, states, says } = page(t);
  handing.open();
  for (const data of [null, 'ready', {}, { ...ready(7), protocol: 2 }, { protocol: 1, type: 'ready' }]) {
    await says(data);
  }
  await says(ready(7), { source: null });
  assert.deepEqual([tab.sent, states], [[], ['waiting']]);
});

test('a site that answers from another address is named', async (t) => {
  const { handing, tab, site, states, says } = page(t);
  handing.open();
  await says(ready(7), { origin: WWW, source: site() });
  assert.deepEqual(states, ['waiting'], 'only the tab that was opened here');
  await says(ready(7), { origin: WWW });
  await says(ready(7), { origin: WWW });
  assert.deepEqual(states, ['waiting', ['elsewhere', { address: WWW, isOurs: true }]]);
  assert.deepEqual(tab.sent, [], 'and it gets nothing without a press');
  // One that no press could take is not offered.
  t.mock.timers.reset();
  const other = page(t);
  other.handing.open();
  await other.says(ready(7), { origin: 'http://bakery.example' });
  assert.deepEqual(other.states, ['waiting']);
});

test('a page that was loaded again offers another address, and does not say whose it is', async (t) => {
  const { handing, tab, opener, site, states, says } = page(t);
  handing.wait();
  await says(ready(7), { origin: WWW, source: opener });
  await says(ready(7), { origin: 'http://bakery.example' });
  assert.deepEqual(states, ['waiting'], 'not the page that opened this one, nor one without https');
  await says(ready(7), { origin: WWW });
  await says(ready(8), { origin: 'https://another.example', source: site() });
  assert.deepEqual(states, ['waiting', ['elsewhere', { address: WWW, isOurs: false }]]);
  assert.deepEqual(tab.sent, [], 'and it gets nothing without a press');
});

test('a reloaded page still answers and answers a round once', async (t) => {
  const { tab, log, states, says } = page(t);
  await says(ready(7));
  await says(ready(7));
  await says(RECEIVED);
  assert.deepEqual(rounds(tab), [7]);
  assert.deepEqual(log, ['read'], 'and it opens nothing');
  assert.equal(states.at(-1), 'arrived');
});

test('a blocked tab is said', async (t) => {
  const { handing, tab, log, states, says } = page(t, { opens: false });
  handing.open();
  assert.deepEqual(states, ['blocked']);
  assert.equal(log.length, 1, 'nothing is read');
  // The person can let it open afterwards.
  await says(ready(7));
  assert.deepEqual(rounds(tab), [7]);
  assert.equal(states.at(-1), 'waiting');
});

test('a site that does not ask is said after a while', async (t) => {
  const { handing, tab, states, says } = page(t);
  handing.open();
  t.mock.timers.tick(19_999);
  assert.deepEqual(states, ['waiting']);
  t.mock.timers.tick(1);
  assert.deepEqual(states, ['waiting', 'silent']);
  // It can still come.
  await says(ready(7));
  assert.deepEqual(rounds(tab), [7]);
  t.mock.timers.tick(60_000);
  assert.deepEqual(states, ['waiting', 'silent', 'waiting']);
});

test('published from another origin does not count', async (t) => {
  const { handing, states, says } = page(t);
  handing.open();
  for (const data of [RECEIVED, PUBLISHED]) await says(data, { origin: WWW });
  assert.deepEqual(states, ['waiting']);
});

test('a failed read is said and can be tried again', async (t) => {
  let fails = true;
  const files = async () => {
    if (fails) throw new Error('no zip');
    return pages();
  };
  const { handing, tab, states, says } = page(t, { files });
  handing.open();
  await settle();
  await says(ready(7));
  await says(ready(7));
  assert.deepEqual([states.at(-1), tab.sent], ['unread', []]);
  fails = false;
  handing.open();
  await says(ready(8));
  assert.deepEqual(rounds(tab), [8]);
});

test('an old browser is told before a tab opens', (t) => {
  const { DecompressionStream } = globalThis;
  t.after(() => Object.assign(globalThis, { DecompressionStream }));
  globalThis.DecompressionStream = undefined;
  const { handing, log, states } = page(t);
  handing.open();
  assert.deepEqual([log, states], [[], ['old']]);
});

test('nothing more is handed over after it was stopped', async (t) => {
  let come;
  const { handing, tab, log, states, says } = page(t, {
    files: () => new Promise((it) => (come = it)),
  });
  handing.open();
  await says(ready(7));
  handing.stop();
  come(pages());
  await settle();
  await says(ready(8));
  t.mock.timers.tick(20_000);
  assert.deepEqual([tab.sent, [...new Set(states)]], [[], ['waiting']]);
  assert.equal(log.filter((it) => it === 'read').length, 1, 'and nothing is read for it');
});

// The page on which a site that is online comes here to be changed (`change.js`,
// served at /b/dev/static/change.js). Run with
// `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
//
// The document is `change.rs`'s, and what the workspace does with the files is in
// `tests/dev_replace.rs`. How the pages are asked for is in
// `blocks/site/assets/test/incoming.test.mjs`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { settle, startChange } from './load.mjs';

const REPLACE = '/b/dev/api/site/replace';
const FILES = '/b/dev/api/site/files/';
const BAKERY = 'https://bakery.example';
const MONDAY = '2026-12-28T10:00:00+00:00';
const TUESDAY = '2026-12-29T10:00:00+00:00';

const HIDDEN = ['refused', 'question', 'elsewhere', 'begun', 'first', 'lost', 'keep', 'done'];

class StubElement {
  children = [];
  listeners = new Map();
  disabled = false;
  constructor(hidden) {
    this.hidden = hidden;
  }
  get textContent() {
    return this.children.map((it) => (typeof it === 'string' ? it : it.textContent)).join('');
  }
  set textContent(text) {
    this.children = text === '' ? [] : [text];
  }
  replaceChildren(...children) {
    this.children = children;
  }
  addEventListener(type, listener) {
    this.listeners.set(type, listener);
  }
  focus() {
    this.isFocused = true;
  }
  scrollIntoView() {}
}

const shaOf = (content) => createHash('sha256').update(content).digest('hex');
const json = (status, body) => ({ status, ok: status < 300, json: async () => structuredClone(body) });
const buffer = (text) => new TextEncoder().encode(text).buffer;

/**
 * The page, in a tab that a site opened, and a workspace. `here` is what is in that:
 * `files` by their path, whether some of it `isUnpublished`, and where it is
 * `online`. `answers` are what it says first to being asked to replace that.
 */
function page(t, { files = {}, isUnpublished = false, online = null, answers = [], hasOpener = true } = {}) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const elements = new Map();
  const find = (id) => {
    const name = `change-${id}`;
    if (!elements.has(name)) elements.set(name, new StubElement(HIDDEN.includes(id)));
    return elements.get(name);
  };
  const shas = Object.entries(files).map(([path, content]) => [path, shaOf(content)]);
  const root = new StubElement(false);
  root.dataset = {
    here: 'first',
    files: JSON.stringify(Object.fromEntries(shas)),
    published: JSON.stringify(online),
    unpublished: String(isUnpublished),
  };
  const requests = [];
  const said = [];
  const workspace = { kept: new Map(), replaced: null };
  const opener = { postMessage: (message, address) => said.push([address, message]) };
  const listeners = new Map();
  const listen = (type, listener) => listeners.set(type, listener);
  const window = {
    opener: hasOpener ? opener : null,
    location: { origin: 'https://build.example' },
    document: {
      hidden: false,
      getElementById: (id) => (id === 'change' ? root : find(id.slice('change-'.length))),
      createElement: (tag) => Object.assign(new StubElement(false), { tag }),
      addEventListener: listen,
    },
    addEventListener: listen,
    setTimeout: (...args) => setTimeout(...args),
    clearTimeout: (timer) => clearTimeout(timer),
    async fetch(path, { method, body }) {
      requests.push(`${method} ${path}`);
      if (path.startsWith(FILES)) {
        workspace.kept.set(path.slice(FILES.length), new TextDecoder().decode(body));
        return { status: 204, ok: true };
      }
      assert.equal(path, REPLACE);
      const answer = await answers.shift();
      if (answer instanceof Error) throw answer;
      if (answer) return json(...answer);
      const asked = JSON.parse(body);
      const missing = asked.files.map((it) => it.sha256).filter((it) => !workspace.kept.has(it));
      if (missing.length > 0) return json(409, { error: 'missing', files: missing });
      workspace.replaced = asked;
      return json(200, { started_at: TUESDAY, online: asked.from });
    },
  };
  startChange(window);
  /** The round the page asks in now. */
  const round = () => said.filter(([, it]) => it.type.endsWith(':ready')).at(-1)?.[1].round;
  /** What the tab that opened the page hands over. */
  const hand = async (contents = { 'index.html': 'Bread' }, { origin = BAKERY, source = opener, ...more } = {}) => {
    const message = {
      type: 'impresspress-site:files',
      protocol: 1,
      round: round(),
      base: 4,
      published_at: MONDAY,
      files: Object.entries(contents).map(([path, text]) => ({ path, bytes: buffer(text) })),
      ...more,
    };
    await listeners.get('message')({ source, origin, data: message });
  };
  const press = async (id) => {
    const button = find(id);
    if (!button.disabled) await button.listeners.get('click')({});
  };
  const comeBack = () => listeners.get('visibilitychange')();
  const pass = (seconds) => {
    for (let n = 0; n < seconds; n += 1) t.mock.timers.tick(1000);
  };
  const isAsked = () => !find('question').hidden;
  return {
    ...{ window, find, requests, said, workspace, hand, press, comeBack, pass, isAsked, round },
    says: () => find('says').textContent,
  };
}

test('only the opener counts', async (t) => {
  const it = page(t);
  for (const more of [
    { source: { postMessage() {} } },
    { source: null },
    // No answer, or one to another question.
    { round: null },
    { round: it.round() + 1 },
    // Nothing is online there.
    { base: null, published_at: null },
    { protocol: 2 },
    // No browser gets to such a site from here with a key.
    { origin: 'http://bakery.example' },
    { origin: 'http://192.168.1.20:8090' },
    { origin: 'null' },
    // This page itself.
    { origin: 'https://build.example' },
  ]) {
    await it.hand(undefined, more);
    assert.equal(it.isAsked(), false, JSON.stringify(more));
  }
  await it.hand();
  assert.equal(it.isAsked(), true);
  assert.deepEqual(it.said.at(-1), [BAKERY, { type: 'impresspress-site:received', protocol: 1 }]);
  // What was asked about is what comes here: no other takes its place.
  await it.hand({ 'index.html': 'Other' }, { origin: 'https://evil.example' });
  assert.equal(it.find('host').textContent, 'bakery.example');
});

test('nothing is replaced before the yes', async (t) => {
  const it = page(t);
  assert.match(it.says(), /^Your site is on its way\./);
  await it.hand();
  assert.equal(it.says(), '');
  assert.deepEqual(it.requests, []);
  assert.equal(it.find('ask').isFocused, true);
  await it.press('replace');
  assert.ok(it.workspace.replaced);
  assert.equal(it.find('question').hidden, true);
  assert.equal(it.find('done').hidden, false);
});

test('the yes names the site and sets the address', async (t) => {
  const it = page(t);
  const evil = 'https://xn--bkery-hra.example:8443';
  // What the message says of itself is not looked at.
  await it.hand({ 'index.html': 'Bread', 'a/b.css': 'b{}' }, { origin: evil, address: BAKERY });
  const host = 'xn--bkery-hra.example:8443';
  assert.equal(it.find('ask').textContent, `Change ${host} here?`);
  assert.equal(it.find('host').textContent, host);
  assert.equal(it.find('size').textContent, 'version 4, 2 files, 1 KB');
  assert.equal(it.find('replace').textContent, `Change ${host} here`);
  await it.press('replace');
  assert.deepEqual(it.workspace.replaced, {
    expected_site_sha256: 'first',
    files: [
      { path: 'index.html', sha256: shaOf('Bread'), size: 5 },
      { path: 'a/b.css', sha256: shaOf('b{}'), size: 3 },
    ],
    from: { address: evil, version: 4, published_at: MONDAY },
  });
  assert.deepEqual([...it.workspace.kept.values()], ['Bread', 'b{}']);
});

test('another address than the one of the site that is here is said', async (t) => {
  const online = { address: BAKERY, version: 4, published_at: MONDAY };
  for (const [origin, isOther] of [
    [BAKERY, false],
    ['https://bakery-example.com', true],
  ]) {
    const it = page(t, { online });
    await it.hand(undefined, { origin });
    assert.equal(it.find('elsewhere').hidden, !isOther);
    assert.equal(it.find('known').textContent, 'bakery.example');
    t.mock.timers.reset();
  }
  const first = page(t);
  await first.hand();
  assert.equal(first.find('elsewhere').hidden, true);
});

test('whether an address is their own is asked until the site here is online at it', async (t) => {
  const online = { address: BAKERY, version: 4, published_at: MONDAY };
  for (const [here, origin, isAsked] of [
    [null, BAKERY, true],
    [online, BAKERY, false],
    // Something newer is online there.
    [{ ...online, version: 3 }, BAKERY, false],
    [online, 'https://bakery-example.com', true],
    [online, 'https://www.bakery.example', true],
    [online, 'https://bakery.example:8443', true],
    [{ ...online, address: 'http://localhost:8090' }, 'https://localhost:8090', true],
  ]) {
    const it = page(t, { online: here });
    await it.hand(undefined, { origin });
    assert.equal(it.find('own').hidden, !isAsked, JSON.stringify([here, origin]));
    assert.equal(it.find('ask').textContent, `Change ${new URL(origin).host} here?`);
    t.mock.timers.reset();
  }
});

test('work that is not online is spoken of, and only when it is lost', async (t) => {
  const files = { 'index.html': 'Mine' };
  for (const [here, contents, isLost] of [
    [{}, { 'index.html': 'Bread' }, false],
    [{ files }, { 'index.html': 'Bread' }, false],
    [{ files, isUnpublished: true }, { 'index.html': 'Bread' }, true],
    // The very same comes back.
    [{ files, isUnpublished: true }, { 'index.html': 'Mine' }, false],
    [{ files, isUnpublished: true }, { 'index.html': 'Mine', 'a.html': 'a' }, true],
  ]) {
    const it = page(t, here);
    await it.hand(contents);
    assert.equal(it.find('first').hidden, false);
    assert.equal(it.find('begun').hidden, true);
    assert.equal(it.find('lost').hidden, !isLost, JSON.stringify([here, contents]));
    assert.equal(it.find('keep').hidden, !isLost);
    t.mock.timers.reset();
  }
});

test('whoever has begun to change this site can go on with that', async (t) => {
  const files = { 'index.html': 'Mine' };
  const online = { address: BAKERY, version: 4, published_at: MONDAY };
  const it = page(t, { files, online, isUnpublished: true });
  await it.hand();
  assert.deepEqual([it.find('begun').hidden, it.find('first').hidden], [false, true]);
  await it.press('again');
  assert.equal(it.workspace.replaced.from.version, 4);
  t.mock.timers.reset();

  // Something newer is online, or the same is not lost.
  for (const [here, more] of [
    [{ files, online, isUnpublished: true }, { base: 5 }],
    [{ files, online, isUnpublished: true }, { published_at: TUESDAY }],
    [{ files, online, isUnpublished: false }, {}],
  ]) {
    const other = page(t, here);
    await other.hand(undefined, more);
    assert.equal(other.find('begun').hidden, true, JSON.stringify(more));
    t.mock.timers.reset();
  }
});

test('what is changed here meanwhile is spoken of before the next press', async (t) => {
  const it = page(t, { answers: [[409, { error: 'changed', here: 'second' }]] });
  await it.hand();
  assert.equal(it.find('lost').hidden, true);
  await it.press('replace');
  assert.match(it.says(), /changed meanwhile/);
  assert.equal(it.find('lost').hidden, false);
  assert.equal(it.workspace.replaced, null);
  await it.press('replace');
  assert.equal(it.workspace.replaced.expected_site_sha256, 'second');
});

test('a change of the very site that came is spoken of before the next press', async (t) => {
  const files = { 'index.html': 'Bread' };
  const online = { address: BAKERY, version: 4, published_at: MONDAY };
  const changed = (now) => [409, { error: 'changed', here: 'second', online: now }];
  const it = page(t, { files, online, answers: [changed(online), changed(null)] });
  await it.hand();
  assert.deepEqual([it.find('begun').hidden, it.find('lost').hidden], [true, true]);
  await it.press('replace');
  assert.match(it.says(), /changed meanwhile/);
  assert.deepEqual([it.find('begun').hidden, it.find('first').hidden], [false, true]);

  // By now it is a site that never was online.
  await it.press('again');
  assert.deepEqual([it.find('begun').hidden, it.find('first').hidden], [true, false]);
  assert.deepEqual([it.find('lost').hidden, it.find('keep').hidden], [false, false]);
  assert.equal(it.find('own').hidden, false);
  assert.equal(it.workspace.replaced, null);
});

test('no second yes is taken while the site is replaced', async (t) => {
  let answer;
  const it = page(t, { answers: [new Promise((answers) => (answer = answers))] });
  await it.hand();
  const replaces = it.press('replace');
  assert.deepEqual([it.find('replace').disabled, it.find('again').disabled], [true, true]);
  answer([500, null]);
  await replaces;
  assert.deepEqual([it.find('replace').disabled, it.find('again').disabled], [false, false]);
});

test('a site that is not taken is explained, and nothing is replaced', async (t) => {
  for (const [answer, says] of [
    [[401, { error: 'x' }], /^You have to sign in again first\./],
    [[507, { error: 'no_room' }], /^There is no room for this site in this browser\./],
    [[500, null], /^That did not work\./],
    [new TypeError('no connection'), /^That did not work\./],
  ]) {
    const it = page(t, { answers: [answer] });
    await it.hand();
    await it.press('replace');
    assert.match(it.says(), says);
    assert.equal(it.isAsked(), true);
    assert.equal(it.find('replace').disabled, false);
    await it.press('replace');
    assert.equal(it.find('done').hidden, false);
    t.mock.timers.reset();
  }
  const refused = page(t, {
    answers: [[400, { error: 'refused', refused: ['A site holds at most 100 files.'] }]],
  });
  await refused.hand();
  await refused.press('replace');
  assert.equal(refused.isAsked(), false);
  assert.equal(refused.find('refused').textContent, 'A site holds at most 100 files.');
});

test('it asks for a minute, and again when somebody comes back', async (t) => {
  const it = page(t);
  const asked = () => it.said.filter(([address, { type }]) => address === '*' && type.endsWith(':ready')).length;
  const first = it.round();
  it.pass(59);
  assert.equal(asked(), 60);
  assert.match(it.says(), /^Your site is on its way\./);
  it.pass(2);
  assert.equal(asked(), 60);
  assert.match(it.says(), /^Nothing has arrived from your site yet\./);
  it.comeBack();
  assert.notEqual(it.round(), first);
  assert.match(it.says(), /^Your site is on its way\./);
  await it.hand();
  const count = asked();
  it.comeBack();
  it.pass(5);
  assert.equal(asked(), count, 'it came');
  await settle();
});

test('a page that no site opened says where to start', (t) => {
  const it = page(t, { hasOpener: false });
  assert.match(it.says(), /^This page opens from your own site\./);
  it.comeBack();
  assert.match(it.says(), /^This page opens from your own site\./);
  assert.equal(it.isAsked(), false);
});

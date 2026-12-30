// The page of the site's owner (`site.js`): which state it shows, what it
// sends, and that a one-time code is out of the address first. Run with
// `node --test crates/impresspress-core/src/blocks/site/assets/test/*.test.mjs`.
//
// `page.rs` has the states. A stub of one here is any element that the script
// asks it for; that they are there is what the browser test shows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { dateOf, describe, listOf, scripts, start } from './load.mjs';

const SANDBOX = 'https://sandbox.impresspress.org';
const CODE = `code_${'7'.repeat(32)}`;

class StubElement {
  constructor(name) {
    this.name = name;
    this.attributes = new Map();
    this.listeners = new Map();
    this.dataset = {};
    this.value = '';
    this.textContent = '';
    this.disabled = false;
    this.checked = false;
    this.elements = new Map();
  }
  /** An element in this one, as `page.rs` has it in a list of files. */
  querySelector(selector) {
    if (!this.elements.has(selector)) this.elements.set(selector, new StubElement(selector));
    return this.elements.get(selector);
  }
  replaceChildren(...children) {
    this.children = children;
  }
  setAttribute(name, value) {
    this.attributes.set(name, value);
  }
  removeAttribute(name) {
    this.attributes.delete(name);
  }
  addEventListener(type, listener) {
    this.listeners.set(type, listener);
  }
  /** Fire an event, and wait for what it leads to. */
  fire(type) {
    return this.listeners.get(type)({ preventDefault() {} });
  }
  append(...children) {
    this.children = [...(this.children ?? []), ...children];
  }
  focus() {}
  select() {}
  cloneNode() {
    return new StubElement(this.name);
  }
  replaceWith(other) {
    if (other !== this) this.replacedBy = other;
  }
  remove() {
    this.isGone = true;
  }
}

/** What the buttons of a state do, as `page.rs` has them. */
const BUTTONS = {
  waiting: ['lostLink'],
  refused: ['open', 'lost'],
  enter: ['lost'],
  lost: ['enter'],
  lostLink: ['open'],
  open: ['undo', 'messages', 'replace', 'leave'],
  messages: ['open', 'messages'],
  changes: ['open', 'drop'],
  cannot: ['drop'],
  undo: ['open'],
  replace: ['open'],
  failed: ['open'],
};

/** One state of the page: each element it is asked for. */
class StubState {
  constructor(name) {
    this.name = name;
    this.elements = new Map();
    this.buttons = (BUTTONS[name] ?? []).map((what) => {
      const button = new StubElement(what);
      button.dataset.do = what;
      button.hidden = name === 'changes' && what === 'open';
      return button;
    });
  }
  querySelectorAll(selector) {
    return selector.includes('[data-do]') ? this.buttons : [];
  }
  querySelector(selector) {
    if (selector === '#address' && !['make', 'enter', 'replace'].includes(this.name)) return null;
    if (selector === '[data-pages]' && !['enter', 'open', 'messages'].includes(this.name))
      return null;
    if (selector === '[data-do=undo]') return this.buttons.find((it) => it.name === 'undo');
    if (selector === '[data-newer]') return this.buttons.find((it) => it.name === 'open');
    if (!this.elements.has(selector)) {
      const element = new StubElement(selector);
      // As `page.rs` has them.
      element.disabled =
        selector === 'form button[type=submit]' && ['make', 'replace'].includes(this.name);
      this.elements.set(selector, element);
    }
    return this.elements.get(selector);
  }
}

/**
 * A window at `/b/site` with `hash`. `answers` are what the site says to
 * `METHOD name`, as `[status, body]`, or a function gives it; an error is no
 * answer. `opener` is the tab that opened it, and `kept` what this one keeps.
 */
function open({
  hash = '',
  isSecureContext = true,
  answers = {},
  opener = null,
  kept = new Map(),
  addresses = SANDBOX,
} = {}) {
  const log = [];
  const shown = [];
  const sent = [];
  const listeners = new Map();
  const page = {
    replaceChildren(state) {
      shown.push(state);
      log.push(`show ${state.name}`);
    },
    querySelector: (selector) => shown.at(-1)?.querySelector(selector) ?? null,
    querySelectorAll: (selector) => shown.at(-1).querySelectorAll(selector),
  };
  const location = {
    hash,
    pathname: '/b/site',
    search: '',
    host: 'bakery.example',
    origin: 'https://bakery.example',
  };
  const window = {
    isSecureContext,
    location,
    opener,
    sessionStorage: {
      getItem: (name) => kept.get(name) ?? null,
      setItem: (name, value) => kept.set(name, value),
      removeItem: (name) => kept.delete(name),
    },
    // The tests do not wait for the page to stop asking.
    setTimeout(...args) {
      const timer = setTimeout(...args);
      timer.unref?.();
      return timer;
    },
    clearTimeout: (timer) => clearTimeout(timer),
    navigator: {},
    history: {
      replaceState(_state, _title, address) {
        log.push(`address ${address}`);
        location.hash = '';
      },
    },
    document: {
      visibilityState: 'visible',
      addEventListener: (type, listener) => listeners.set(type, listener),
      createElement: (name) => new StubElement(name),
      getElementById: (id) => {
        if (id === 'page') return page;
        if (id === 'sandboxes') return { dataset: { addresses } };
        return { content: { cloneNode: () => new StubState(id.replace('state-', '')) } };
      },
    },
    addEventListener: (type, listener) => listeners.set(type, listener),
    async fetch(address, { method, body }) {
      const name = `${method} ${address.replace('/b/site/api/', '')}`;
      log.push(name);
      sent.push({ name, body: body instanceof ArrayBuffer ? body : body && JSON.parse(body) });
      const given = answers[name] ?? answers[/^(PUT|GET files)/.exec(name)?.[0]];
      const answer = await (typeof given === 'function' ? given(sent.at(-1).body, name) : given);
      if (!answer) throw new TypeError('no connection');
      const [status, says] = answer;
      return {
        status,
        headers: new Headers(
          says && !(says instanceof ArrayBuffer) ? { 'Content-Type': 'application/json' } : {},
        ),
        json: async () => says,
        arrayBuffer: async () => says,
      };
    },
  };
  const state = () => shown.at(-1).name;
  const find = (selector) => page.querySelector(selector);
  const bring = (newHash) => {
    location.hash = newHash;
    return listeners.get('hashchange')();
  };
  /** Press the button that does `what`, as a browser does: not a disabled one. */
  const press = (what) => {
    const button = shown.at(-1).buttons.find((it) => it.dataset.do === what);
    assert.ok(button && !button.isGone && !button.hidden, `${state()} has a button for ${what}`);
    return button.disabled ? undefined : button.fire('click');
  };
  /** What the sandbox hands over, and what the page does with it. */
  const hand = (data, origin = SANDBOX) =>
    listeners.get('message')({ source: window.opener, origin, data });
  const fire = (type) => listeners.get(type)();
  return { window, log, sent, answers, kept, state, find, bring, press, hand, fire };
}

/** An answer that comes when the test says so. */
function later() {
  let come;
  const answer = new Promise((resolve) => (come = resolve));
  return { answer, come };
}

/** Let everything run that waits for nothing from outside. */
const settle = () => new Promise((resolve) => setImmediate(resolve));

const NO_KEY = [200, { key_set: false, signed_in: false }];
const SIGNED_OUT = [200, { key_set: true, signed_in: false }];
const SIGNED_IN = [200, { key_set: true, signed_in: true }];
const NOTHING_ONLINE = [200, { live: null }];
const GOOD_CODE = { 'POST code': [204] };
const OTHER_CODE = `code_${'8'.repeat(32)}`;
const names = (tab) => tab.sent.map((it) => it.name);
const DATE = '2026-12-30T14:05:00Z';
const OLD = '2026-11-02T10:00:00Z';
/** A pattern in which each time stands as the page shows it. */
const sentence = ({ raw }, ...times) =>
  new RegExp(raw.reduce((some, more, n) => some + dateOf(times[n - 1]) + more));
const says = (tab) => tab.find('#says').textContent;

test('the code leaves the address first', async () => {
  const tab = open({ hash: `#${CODE}`, answers: GOOD_CODE });
  await start(tab.window);
  assert.deepEqual(tab.log, ['address /b/site', 'POST code', 'show make']);

  const insecure = open({ hash: `#${CODE}`, isSecureContext: false });
  await start(insecure.window);
  assert.deepEqual(insecure.log, ['address /b/site', 'show insecure']);
});

test('a link opened in a tab that shows the page is taken too', async () => {
  const tab = open({ answers: { ...GOOD_CODE, 'GET state': SIGNED_OUT } });
  await start(tab.window);
  assert.equal(tab.state(), 'enter');
  await tab.bring(`#${CODE}`);
  assert.equal(tab.state(), 'make');
  assert.deepEqual(tab.log.slice(-3), ['address /b/site', 'POST code', 'show make']);
  await tab.bring('#elsewhere');
  assert.equal(tab.window.location.hash, '#elsewhere', 'any other is left alone');
});

test('no field without a secure context', async () => {
  for (const hash of ['', `#${CODE}`]) {
    const tab = open({ hash, isSecureContext: false, answers: { 'GET state': SIGNED_OUT } });
    await start(tab.window);
    assert.equal(tab.state(), 'insecure');
    assert.deepEqual(tab.sent, []);
  }
});

test('the button waits for the tick', async () => {
  const tab = open({ hash: `#${CODE}`, answers: { ...GOOD_CODE } });
  await start(tab.window);
  const button = tab.find('form button[type=submit]');
  const tick = tab.find('#saved');
  assert.equal(button.disabled, true);
  // Enter in a field sends a form too.
  await tab.find('form').fire('submit');
  assert.deepEqual(names(tab), ['POST code']);
  tick.checked = true;
  tick.fire('change');
  assert.equal(button.disabled, false);
  tick.checked = false;
  tick.fire('change');
  assert.equal(button.disabled, true);
});

async function sendNewKey(tab) {
  const tick = tab.find('#saved');
  tick.checked = true;
  tick.fire('change');
  await tab.find('form').fire('submit');
}

test('the key that is shown is the one that is sent, with the code', async () => {
  const tab = open({
    hash: `#${CODE}`,
    answers: {
      ...GOOD_CODE,
      'POST key': [204],
      'GET state': SIGNED_IN,
      'GET versions': NOTHING_ONLINE,
    },
  });
  await start(tab.window);
  const shown = tab.find('#new');
  assert.equal(shown.type, 'text');
  await sendNewKey(tab);
  assert.equal(shown.type, 'password', 'a password manager looks when it is sent');
  assert.deepEqual(tab.sent[1], { name: 'POST key', body: { code: CODE, key: shown.value } });
  assert.equal(tab.state(), 'open');
});

test('a key stays the same until the site has answered', async () => {
  const tab = open({ hash: `#${CODE}`, answers: { ...GOOD_CODE } });
  await start(tab.window);
  const { value } = tab.find('#new');
  await sendNewKey(tab);
  assert.equal(tab.state(), 'make');
  assert.equal(tab.find('#new').type, 'text');
  assert.match(tab.find('#says').textContent, /did not answer/);
  await tab.find('form').fire('submit');
  assert.deepEqual(
    tab.sent.slice(1).map((it) => it.body.key),
    [value, value],
  );
});

const REFUSALS = [
  ['code_used', 409, /link was already used/],
  ['wrong', 401, /newest link/],
];

test('a link that makes no key shows none', async () => {
  for (const [error, status, why] of REFUSALS) {
    const tab = open({ hash: `#${CODE}`, answers: { 'POST code': [status, { error }] } });
    await start(tab.window);
    assert.deepEqual(tab.log, ['address /b/site', 'POST code', 'show refused']);
    assert.deepEqual(tab.sent[0].body, { code: CODE });
    assert.match(tab.find('[data-why]').textContent, why);
    assert.equal(says(tab), '', 'no key was shown');
  }
  const cut = open({ hash: `#${CODE.slice(0, 30)}` });
  await start(cut.window);
  assert.deepEqual(cut.log, ['address /b/site', 'show refused']);
  assert.match(cut.find('[data-why]').textContent, /whole link/);
  assert.equal(says(cut), '');
});

test('a link that was used after the key was shown says that the key is not set', async () => {
  for (const [error, status, why] of REFUSALS) {
    const answers = { ...GOOD_CODE, 'POST key': [status, { error }] };
    const tab = open({ hash: `#${CODE}`, answers });
    await start(tab.window);
    await sendNewKey(tab);
    assert.equal(tab.state(), 'refused');
    assert.match(tab.find('[data-why]').textContent, why);
    assert.match(says(tab), /was not set/);
  }
});

test('without an answer about the link no key is shown, and it is asked again', async () => {
  for (const nothing of [undefined, [500, { error: 'internal' }]]) {
    const tab = open({ hash: `#${CODE}`, answers: { 'POST code': nothing } });
    await start(tab.window);
    assert.equal(tab.state(), 'failed');
    Object.assign(tab.answers, GOOD_CODE);
    await tab.press('open');
    assert.equal(tab.state(), 'make');
    assert.deepEqual(tab.sent[1], { name: 'POST code', body: { code: CODE } });
  }
});

/** The page with the form to replace the key, filled in. */
async function replacing(answers = {}) {
  const tab = open({
    answers: { 'GET state': SIGNED_IN, 'GET versions': NOTHING_ONLINE, ...GOOD_CODE, ...answers },
  });
  await start(tab.window);
  await tab.press('replace');
  tab.find('#current').value = 'the old one';
  return tab;
}

test('while a key is being set nothing else moves the page on', async () => {
  const { answer, come } = later();
  const tab = await replacing({ 'POST key': answer });
  const sending = sendNewKey(tab);
  await settle();
  await tab.press('open');
  assert.equal(tab.state(), 'replace');
  come([204]);
  await sending;
  assert.equal(tab.state(), 'open');
  assert.equal(says(tab), 'The key was replaced. You can delete the old one now.');
  await tab.press('replace');
  assert.equal(tab.state(), 'replace', 'and then the buttons work');
});

test('after an answer that changes nothing the buttons work again', async () => {
  for (const nothing of [undefined, [401, { error: 'wrong' }], [500, {}]]) {
    const tab = await replacing({ 'POST key': nothing });
    await sendNewKey(tab);
    assert.equal(tab.state(), 'replace');
    await tab.press('open');
    assert.equal(tab.state(), 'open');
  }
});

test('an older question does not take the page from a key that is being set', async () => {
  const [state, key] = [later(), later()];
  const tab = await replacing({ 'POST key': key.answer });
  tab.answers['GET state'] = state.answer;
  const goingBack = tab.press('open');
  const sending = sendNewKey(tab);
  state.come(SIGNED_IN);
  await goingBack;
  assert.equal(tab.state(), 'replace');
  key.come([204]);
  await sending;
  assert.match(says(tab), /was replaced/);
});

test('a link that is opened while a key is being set waits, and nothing is lost', async () => {
  for (const [answer, outcome] of [
    [[204], /was replaced/],
    [[401, { error: 'wrong' }], /was not replaced/],
  ]) {
    const key = later();
    const tab = await replacing({ 'POST key': key.answer });
    const sending = sendNewKey(tab);
    await settle();
    await tab.bring(`#${CODE}`);
    assert.equal(tab.window.location.hash, '', 'its code leaves the address at once');
    assert.equal(tab.state(), 'replace');
    key.come(answer);
    await sending;
    assert.equal(tab.state(), 'make');
    assert.match(says(tab), outcome);
  }
});

test('a link that is opened while the answer is being shown does not wipe it', async () => {
  const state = later();
  const tab = await replacing({ 'POST key': [204] });
  tab.answers['GET state'] = state.answer;
  const sending = sendNewKey(tab);
  await settle();
  await tab.bring(`#${CODE}`);
  state.come(SIGNED_IN);
  await sending;
  assert.equal(tab.state(), 'make');
  assert.match(says(tab), /was replaced/);
});

test('another link does not take the place of a key that may be set', async () => {
  const first = later();
  const tab = open({ hash: `#${CODE}`, answers: { ...GOOD_CODE, 'POST key': first.answer } });
  await start(tab.window);
  const { value } = tab.find('#new');
  const sending = sendNewKey(tab);
  await settle();
  await tab.bring(`#${OTHER_CODE}`);
  first.come([500, {}]);
  await sending;
  assert.equal(tab.find('#new').value, value);
  assert.match(says(tab), /did not answer/);

  tab.answers['POST key'] = [204];
  await tab.find('form').fire('submit');
  assert.deepEqual(tab.sent.at(-2), { name: 'POST key', body: { code: CODE, key: value } });
  assert.deepEqual(tab.sent.at(-1), { name: 'POST code', body: { code: OTHER_CODE } });
  assert.equal(tab.state(), 'make');
  assert.match(says(tab), /is set/);
});

test('the same link again while its key is being set opens the site', async () => {
  const key = later();
  const tab = open({
    hash: `#${CODE}`,
    answers: {
      ...GOOD_CODE,
      'POST key': key.answer,
      'GET state': SIGNED_IN,
      'GET versions': NOTHING_ONLINE,
    },
  });
  await start(tab.window);
  const sending = sendNewKey(tab);
  await settle();
  await tab.bring(`#${CODE}`);
  key.come([204]);
  await sending;
  assert.equal(tab.state(), 'open');
});

test('what became of the key is kept until the site answers', async () => {
  for (const name of ['GET state', 'GET versions']) {
    const tab = await replacing({ 'POST key': [204] });
    const good = tab.answers[name];
    tab.answers[name] = undefined;
    await sendNewKey(tab);
    for (let tries = 0; tries < 2; tries += 1) {
      assert.equal(tab.state(), 'failed');
      assert.match(says(tab), /was replaced/);
      if (tries === 1) tab.answers[name] = good;
      await tab.press('open');
    }
    assert.equal(tab.state(), 'open');
    assert.match(says(tab), /was replaced/);
    await tab.press('replace');
    await tab.press('open');
    assert.equal(says(tab), '', 'once');
  }
});

const MAY_BE_REPLACED =
  'The site did not answer, so the key may already be replaced. Keep both keys.';

test('without an answer the owner hears that the key may be replaced', async () => {
  for (const nothing of [undefined, [500, {}]]) {
    const tab = await replacing({ 'POST key': nothing });
    const good = tab.answers['GET state'];
    await sendNewKey(tab);
    assert.equal(
      says(tab),
      'The site did not answer, so the key may already be replaced. ' +
        'Keep both keys, and press "Replace the key" again.',
    );
    tab.answers['GET state'] = undefined;
    await tab.press('open');
    assert.equal(tab.state(), 'failed');
    assert.equal(says(tab), MAY_BE_REPLACED);
    tab.answers['GET state'] = good;
    await tab.press('open');
    assert.equal(tab.state(), 'open');
    assert.equal(says(tab), MAY_BE_REPLACED);
  }
});

test('an answer that settles it takes the warning back', async () => {
  for (const [answer, outcome] of [
    [[401, { error: 'wrong' }], ''],
    [[400, { error: 'not_understood' }], ''],
    [[204], 'The key was replaced. You can delete the old one now.'],
  ]) {
    const tab = await replacing({ 'POST key': undefined });
    await sendNewKey(tab);
    tab.answers['POST key'] = answer;
    await tab.find('form').fire('submit');
    if (tab.state() === 'replace') await tab.press('open');
    assert.equal(tab.state(), 'open');
    assert.equal(says(tab), outcome);
  }
});

test('while a change is on its way the page says so', async () => {
  const key = later();
  const tab = await replacing({ 'POST key': key.answer });
  const sending = sendNewKey(tab);
  await settle();
  assert.equal(says(tab), 'One moment…');
  key.come([401, { error: 'wrong' }]);
  await sending;
  assert.equal(says(tab), 'That is not the key of this site.');
});

test('somebody without the first link gets a fresh one', async () => {
  const tab = open({ answers: { 'GET state': NO_KEY } });
  await start(tab.window);
  await tab.press('lostLink');
  assert.equal(tab.state(), 'lostLink');
  assert.match(tab.find('#link').value, /^https:\/\/bakery\.example\/b\/site#code_/);
  assert.match(tab.find('#value').value, /^[0-9a-f]{64}$/);
  await tab.press('open');
  assert.equal(tab.state(), 'waiting');
});

test('what is shown is what the site says', async () => {
  for (const [answer, state] of [
    [NO_KEY, 'waiting'],
    [SIGNED_OUT, 'enter'],
    [SIGNED_IN, 'open'],
    [[500, { error: 'internal' }], 'failed'],
    [undefined, 'failed'],
  ]) {
    const tab = open({ answers: { 'GET state': answer, 'GET versions': NOTHING_ONLINE } });
    await start(tab.window);
    assert.equal(tab.state(), state);
  }
});

test('a wrong key is said at the field, and the right one opens the site', async () => {
  const tab = open({
    answers: { 'GET state': SIGNED_OUT, 'POST session': [401, { error: 'wrong' }] },
  });
  await start(tab.window);
  const field = tab.find('#current');
  await tab.find('form').fire('submit');
  assert.equal(field.attributes.get('aria-invalid'), 'true');
  assert.equal(tab.find('#says').textContent, 'That is not the key of this site.');

  Object.assign(tab.answers, {
    'POST session': [204],
    'GET state': SIGNED_IN,
    'GET versions': NOTHING_ONLINE,
  });
  await tab.find('form').fire('submit');
  assert.equal(tab.state(), 'open');
});

const MESSAGES = 'GET messages?limit=50&offset=0';

test('the messages are read when they are asked for, and only then', async () => {
  const one = { id: '1', name: 'Ann', email: 'ann@example.test', message: 'Hello' };
  const tab = open({
    answers: {
      'GET state': SIGNED_IN,
      'GET versions': NOTHING_ONLINE,
      [MESSAGES]: [200, { messages: [one], total: 1 }],
    },
  });
  await start(tab.window);
  assert.deepEqual(names(tab), ['GET state', 'GET versions']);
  await tab.press('messages');
  assert.equal(tab.state(), 'messages');
  assert.equal(tab.find('[data-count]').textContent, '1 message.');
  assert.equal(tab.find('[data-messages]').children.length, 1);
  await tab.press('messages');
  assert.equal(names(tab).filter((it) => it === MESSAGES).length, 2);
  await tab.press('open');
  assert.equal(tab.state(), 'open');
});

test('messages that do not come leave the page as it is, and say why', async () => {
  for (const [nothing, why] of [
    [undefined, /did not answer/],
    [[500, {}], /did not answer/],
    [[404, {}], /open it again/],
  ]) {
    const tab = open({
      answers: { 'GET state': SIGNED_IN, 'GET versions': NOTHING_ONLINE, [MESSAGES]: nothing },
    });
    await start(tab.window);
    await tab.press('messages');
    assert.equal(tab.state(), 'open');
    assert.match(says(tab), why);
  }
});

test('somebody who was signed out hears it, and is asked for the key', async () => {
  const tab = open({
    answers: {
      'GET state': SIGNED_IN,
      'GET versions': NOTHING_ONLINE,
      [MESSAGES]: [401, { error: 'signed_out' }],
    },
  });
  await start(tab.window);
  await tab.press('messages');
  assert.equal(tab.state(), 'enter');
  assert.match(says(tab), /signed out/);
});

test('an answer that comes after the page went on says nothing', async () => {
  const [state, code] = [later(), later()];
  const tab = open({ answers: { 'GET state': state.answer, 'POST code': code.answer } });
  const started = start(tab.window);
  const brought = tab.bring(`#${CODE}`);
  state.come(SIGNED_OUT);
  await started;
  assert.deepEqual(
    tab.log.filter((it) => it.startsWith('show')),
    [],
  );
  code.come([204]);
  await brought;
  assert.equal(tab.state(), 'make');
});

test('what is online is one sentence', () => {
  assert.equal(describe(null), 'Nothing is online yet.');
  const live = { published_at: DATE, files: [{ size: 10 }] };
  assert.match(describe(live), sentence`^Online since ${DATE}: 1 file, 1 KB\.$`);
  live.files = [{ size: 3 * 1024 * 1024 }, { size: 512 * 1024 }];
  assert.match(describe(live), /: 2 files, 3\.5 MB\.$/);
});

// ---------------------------------------------------------------------------
// New pages, and undo
// ---------------------------------------------------------------------------

const bytes = (text) => new TextEncoder().encode(text).buffer;
const handOver = (base, ...contents) => ({
  type: 'impresspress-site:files',
  protocol: 1,
  round: null,
  base,
  files: contents.map((text, n) => ({ path: `${n}.html`, bytes: bytes(text) })),
});

/** What the site is asked for a set of files, without their content. */
const named = async (...contents) =>
  (await listOf(handOver(0, ...contents).files)).map(({ path, sha256, size }) => ({
    path,
    sha256,
    size,
  }));

/**
 * A site that works, as `publish.rs` has it, and the sandbox that opened a tab
 * at it. `live` is the content of the pages that are online.
 */
async function site({ live = null, number = 3, signedIn = true, undo_to = null, ...more } = {}) {
  const stored = new Set();
  // What the site holds, by its fingerprint.
  const contents = new Map();
  const keepContents = async (texts) => {
    for (const { sha256, bytes } of await listOf(handOver(0, ...texts).files)) {
      contents.set(sha256, bytes);
    }
  };
  await keepContents(live ?? []);
  const at = {
    said: [],
    signedIn,
    undo_to,
    live: live && { number, published_at: DATE, back_to: number - 1, files: await named(...live) },
  };
  for (const file of at.live?.files ?? []) stored.add(file.sha256);
  // What an undo can bring back, by number.
  at.gone = new Map();
  const keep = () => {
    if (at.live) at.gone.set(at.live.number, { back_to: at.live.back_to, files: at.live.files });
  };
  keep();
  const missing = (files) => files.map((it) => it.sha256).filter((it) => !stored.has(it));
  const signedInOnly = (answer) => (body, name) =>
    at.signedIn ? answer(body, name) : [401, { error: 'signed_out' }];
  const same = (files) => JSON.stringify(files) === JSON.stringify(at.live?.files);
  const outdated = () => [409, { error: 'outdated', live: at.live }];
  const answers = {
    'GET state': () => [200, { key_set: true, signed_in: at.signedIn }],
    'POST session': () => {
      at.signedIn = true;
      return [204];
    },
    'GET versions': signedInOnly(() => [200, { live: at.live, undo_to: at.undo_to }]),
    'POST check': signedInOnly(({ files }) => {
      const old = new Map(at.live?.files.map((it) => [it.path, it.sha256]));
      const paths = files.map((it) => it.path);
      const isNew = (it) => !old.has(it.path);
      return [
        200,
        {
          live: at.live?.number ?? 0,
          added: files.filter(isNew).map((it) => it.path),
          changed: files
            .filter((it) => !isNew(it) && old.get(it.path) !== it.sha256)
            .map((it) => it.path),
          removed: [...old.keys()].filter((path) => !paths.includes(path)),
          missing: missing(files),
          refused: [],
        },
      ];
    }),
    'GET files': signedInOnly((_body, name) => [200, contents.get(name.replace('GET files/', ''))]),
    PUT: signedInOnly((body, name) => {
      contents.set(name.replace('PUT files/', ''), body);
      stored.add(name.replace('PUT files/', ''));
      return [204];
    }),
    'POST versions': signedInOnly(({ base, files }) => {
      const lacks = missing(files);
      if (same(files) && lacks.length === 0) return [200, at.live];
      if (base !== (at.live?.number ?? 0)) return outdated();
      if (lacks.length > 0) return [409, { error: 'missing', files: lacks }];
      // The site has them in the order of their paths.
      const inOrder = files.toSorted((a, b) => (a.path < b.path ? -1 : 1));
      at.live = { number: base + 1, published_at: DATE, back_to: base, files: inOrder };
      keep();
      return [201, at.live];
    }),
  };
  const opener = { postMessage: (message, address) => at.said.push([address, message]) };
  const tab = open({ opener, answers, ...more });
  /** Somebody else publishes. */
  at.publish = async (...contents) => {
    const files = await named(...contents);
    for (const file of files) stored.add(file.sha256);
    at.live = { number: at.live.number + 1, published_at: DATE, back_to: at.live.number, files };
    keep();
  };
  /** The last step is undone, by whoever. */
  at.undo = async () => {
    const { number, back_to: to } = at.live;
    // As `versions.rs` has it: what comes back keeps what it goes back to.
    const before = at.gone.get(to) ?? { back_to: to - 1, files: await named(`version ${to}`) };
    at.live = { number: number + 1, published_at: DATE, ...before };
    keep();
  };
  /** The site does what it is asked, and its answer does not arrive. */
  at.loseAnswer = (name) => {
    const does = tab.answers[name];
    tab.answers[name] = (...asked) => {
      does(...asked);
      tab.answers[name] = does;
      return undefined;
    };
  };
  at.forget = (sha256) => stored.delete(sha256);
  await start(tab.window);
  return { tab, at };
}

const submit = (tab) => tab.find('form').fire('submit');
const texts = (tab, list) =>
  tab
    .find(list)
    .querySelector('ul')
    .children.map((it) => it.textContent);
const count = (tab, kind) =>
  tab.find(`[data-list=${kind}]`).querySelector('[data-count]').textContent;
const publishButton = (tab) => tab.find('form button[type=submit]');
const published = (at) =>
  at.said.filter(([, it]) => it.type.endsWith(':published')).map(([, it]) => it.version);
const isWaiting = (tab) => tab.find('[data-pages]').textContent;

test('nothing is sent before the key', async () => {
  const { tab, at } = await site({ signedIn: false });
  assert.equal(tab.state(), 'enter');
  assert.equal(isWaiting(tab), 'Waiting for the pages from the tab where you built your site.');
  await tab.hand(handOver(null, 'one'));
  assert.deepEqual(names(tab), ['GET state']);
  assert.match(isWaiting(tab), /^New pages from https:\/\/sandbox\.impresspress\.org are here/);

  await submit(tab);
  assert.equal(tab.state(), 'changes');
  assert.ok(!names(tab).some((name) => name.startsWith('PUT')), 'nor before Publish');
  await submit(tab);
  assert.equal(at.live.number, 1);
});

test('new pages are shown, published, and gone from the tab', async () => {
  const { tab, at } = await site({ live: ['one', 'two', 'three'] });
  assert.equal(tab.state(), 'open');
  await tab.hand(handOver(3, 'one', 'new'));
  assert.equal(tab.state(), 'changes');
  assert.match(tab.find('[data-from]').textContent, /^New pages from https:\/\/sandbox/);
  assert.deepEqual(texts(tab, '[data-list=changed]'), ['1.html']);
  assert.equal(count(tab, 'removed'), 1);
  assert.equal(tab.find('[data-list=added]').isGone, true);
  assert.equal(tab.find('[data-replaces]').isGone, true);
  assert.equal(tab.kept.size, 1);

  await submit(tab);
  assert.equal(tab.state(), 'open');
  assert.equal(says(tab), 'Published. This is version 4.');
  assert.deepEqual(at.live.files, await named('one', 'new'));
  assert.deepEqual(published(at), [4]);
  assert.equal(tab.kept.size, 0);
  const puts = tab.sent.filter((it) => it.name.startsWith('PUT'));
  assert.equal(puts.length, 1, 'the site has the other');
  assert.equal(new TextDecoder().decode(puts[0].body), 'new');
});

test('no starting version needs the tick', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(null, 'two'));
  const button = tab.find('form button[type=submit]');
  assert.equal(button.disabled, true);
  await submit(tab);
  assert.equal(at.live.number, 3);
  const tick = tab.find('#replaces');
  tick.checked = true;
  tick.fire('change');
  await submit(tab);
  assert.equal(at.live.number, 4);
});

test('the tick is for what was shown and not for what came after', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(null, 'two'));
  const tick = tab.find('#replaces');
  tick.checked = true;
  tick.fire('change');
  await at.publish('somebody');
  await submit(tab);
  assert.equal(at.live.number, 4);
  assert.equal(tab.state(), 'changes');
  assert.equal(tab.find('form button[type=submit]').disabled, true);
  assert.match(says(tab), /was changed in the meantime/);
});

test('an outdated start offers no way past', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(2, 'two'));
  assert.equal(tab.state(), 'cannot');
  assert.match(
    tab.find('[data-why]').textContent,
    sentence`^Version 3 has been online since ${DATE}, after these pages were started\. Publishing them now would undo it\.$`,
  );
  await tab.press('drop');
  assert.equal(tab.state(), 'open');

  // The same when it happens while they are shown.
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'changes');
  await at.publish('somebody');
  await submit(tab);
  assert.equal(tab.state(), 'cannot');
  assert.equal(at.live.number, 4);
});

test('with nothing online any start will do', async () => {
  const { tab, at } = await site();
  await tab.hand(handOver(7, 'one'));
  assert.equal(tab.state(), 'changes');
  await submit(tab);
  assert.equal(at.live.number, 1);
});

test('pages that are online already are not published again', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(1, 'one'));
  assert.equal(tab.state(), 'open');
  assert.equal(says(tab), 'Nothing changed: these pages are already online.');
  assert.deepEqual(published(at), [3], 'the sandbox learns where it stands');
  assert.equal(
    tab.sent.some((it) => it.name === 'POST versions'),
    false,
  );
});

test('pages that are online and that the site lost can be sent again', async () => {
  const { tab, at } = await site({ live: ['one'] });
  at.forget(at.live.files[0].sha256);
  await tab.hand(handOver(1, 'one'));
  assert.equal(tab.state(), 'changes');
  assert.notEqual(tab.find('[data-lost]').isGone, true);
  await submit(tab);
  assert.equal(says(tab), 'Published. This is version 3.');
});

test('the rules are said as the site says them', async () => {
  const { tab } = await site();
  const refused = ['a.js is a script.', 'b.html is too large.'];
  tab.answers['POST check'] = [
    200,
    { live: 0, added: ['a.js'], changed: [], removed: [], missing: [], refused },
  ];
  await tab.hand(handOver(null, 'one'));
  assert.equal(tab.state(), 'cannot');
  assert.deepEqual(texts(tab, '[data-list=refused]'), refused);
  assert.equal(count(tab, 'refused'), 2);
  assert.equal(tab.find('[data-list=refused]').open, true);
  assert.doesNotMatch(tab.find('[data-next]').textContent, /sandbox/);

  // Many of them do not push the button out of sight.
  const many = Array.from({ length: 100 }, (_, n) => `${n}.js is a script.`);
  tab.answers['POST check'][1].refused = many;
  await tab.hand(handOver(null, 'two'));
  assert.equal(tab.find('[data-list=refused]').open, false);
  assert.equal(count(tab, 'refused'), 100);
});

test('the same pages sent twice leave the page as it is', async () => {
  const { tab } = await site({ live: ['one'] });
  await tab.hand(handOver(null, 'two'));
  const shown = tab.find('#replaces');
  await tab.hand(handOver(null, 'two'));
  assert.equal(tab.find('#replaces'), shown);
  tab.find('#says').textContent = 'What was said last.';
  await tab.hand(handOver(null, 'two'));
  assert.equal(says(tab), 'What was said last.');
});

test('newer pages stay when the older ones are not published', async () => {
  const { tab } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  await tab.hand(handOver(3, 'one', 'three'));
  await tab.press('drop');
  assert.equal(tab.state(), 'changes');
  assert.deepEqual(texts(tab, '[data-list=added]'), ['1.html']);
});

test('what goes online is what was shown, also when newer pages come', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.find('[data-newer]').hidden, true);
  const shown = tab.find('form');
  await tab.hand(handOver(3, 'three'));
  assert.equal(tab.find('form'), shown, 'nothing is swapped under the hand');
  assert.match(says(tab), /^Newer pages came.*Look at them before you publish\.$/);
  assert.equal(publishButton(tab).disabled, true);
  await submit(tab);
  assert.equal(at.live.number, 3);

  await tab.press('open');
  assert.equal(tab.state(), 'changes');
  assert.equal(publishButton(tab).disabled, false);
  await submit(tab);
  assert.deepEqual(at.live.files, await named('three'));
});

test('newer pages wait beside the tick too, and can be taken back', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(null, 'two'));
  await tab.hand(handOver(null, 'three'));
  const tick = tab.find('#replaces');
  tick.checked = true;
  tick.fire('change');
  assert.equal(publishButton(tab).disabled, true, 'the tick is not a look at them');
  // The sandbox hands over what is shown again.
  await tab.hand(handOver(null, 'two'));
  assert.equal(tab.find('[data-newer]').hidden, true);
  assert.equal(says(tab), '');
  assert.equal(publishButton(tab).disabled, false);
  await submit(tab);
  assert.deepEqual(at.live.files, await named('two'));
});

test('newer pages take the place of those that cannot be published', async () => {
  const { tab } = await site({ live: ['one'] });
  await tab.hand(handOver(2, 'two'));
  assert.equal(tab.state(), 'cannot');
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'changes');
});

test('newer pages that come while others fail to go online are offered', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  const { answer, come } = later();
  tab.answers['POST versions'] = answer;
  const publishing = submit(tab);
  await settle();
  await tab.hand(handOver(3, 'three'));
  assert.equal(says(tab), 'Publishing…', 'not while something is sent');
  come([503, {}]);
  await publishing;
  assert.equal(tab.state(), 'changes');
  assert.match(says(tab), /may already be online\. Newer pages came/);
  assert.doesNotMatch(says(tab), /Press "Publish"/);
  assert.equal(publishButton(tab).disabled, true);
  await tab.press('open');
  assert.deepEqual(texts(tab, '[data-list=changed]'), ['0.html']);
  assert.equal(publishButton(tab).disabled, false);
  assert.equal(at.live.number, 3);
});

test('newer pages that come while the older ones are looked at are what is shown', async () => {
  const { tab, at } = await site({ live: ['one'] });
  const does = tab.answers['POST check'];
  const { answer, come } = later();
  tab.answers['POST check'] = async (...asked) => {
    tab.answers['POST check'] = does;
    await answer;
    return does(...asked);
  };
  await tab.press('replace');
  await tab.hand(handOver(3, 'two'));
  const opening = tab.press('open');
  await settle();
  // The page is still at the state before, which nothing takes away.
  await tab.hand(handOver(3, 'three'));
  come();
  await opening;
  assert.equal(tab.state(), 'changes');
  assert.equal(tab.find('[data-newer]').hidden, true);
  await submit(tab);
  assert.deepEqual(at.live.files, await named('three'));
});

test('pages that come while others are published are shown afterwards', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  const does = tab.answers['POST versions'];
  const { answer, come } = later();
  tab.answers['POST versions'] = async (body) => {
    await answer;
    return does(body);
  };
  const publishing = submit(tab);
  await settle();
  await tab.hand(handOver(4, 'three'));
  come();
  await publishing;
  assert.deepEqual(at.live.files, await named('two'));
  assert.equal(tab.state(), 'changes');
  assert.equal(says(tab), 'Published. This is version 4.');
  await submit(tab);
  assert.deepEqual(at.live.files, await named('three'));
});

test('pages do not take the page from somebody who is busy', async () => {
  const { tab } = await site({ live: ['one'] });
  await tab.press('replace');
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'replace');
  await tab.press('open');
  assert.equal(tab.state(), 'changes');
});

test('pages that come while the messages are read are announced there', async () => {
  const { tab } = await site({ live: ['one'] });
  tab.answers[MESSAGES] = [200, { messages: [], total: 0 }];
  await tab.press('messages');
  assert.equal(tab.state(), 'messages');
  assert.match(isWaiting(tab), /^Waiting for the pages/);
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'messages', 'nobody is taken from what they read');
  assert.match(isWaiting(tab), /^New pages from .* are here/);
  await tab.press('open');
  assert.equal(tab.state(), 'changes');
});

test('of two sets that come at once the later one is shown', async () => {
  const { tab, at } = await site();
  await Promise.all([
    tab.hand(handOver(null, 'x'.repeat(5_000_000))),
    tab.hand(handOver(null, 'later')),
  ]);
  await submit(tab);
  assert.deepEqual(at.live.files, await named('later'));
});

test('pages that come during a change that fails are shown after it', async () => {
  const { tab } = await site({ live: ['one'] });
  const { answer, come } = later();
  tab.answers['DELETE session'] = answer;
  const leaving = tab.press('leave');
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'open');
  come([500, {}]);
  await leaving;
  assert.equal(tab.state(), 'changes');
});

test('a version that comes while the changes are asked for is not published over', async () => {
  const { tab, at } = await site({ live: ['one'] });
  const does = tab.answers['POST check'];
  tab.answers['POST check'] = async (...asked) => {
    tab.answers['POST check'] = does;
    await at.publish('somebody');
    return does(...asked);
  };
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'cannot');
  assert.match(tab.find('[data-why]').textContent, /^Version 4 has been online since/);
});

test('a connection that breaks while sending costs nothing', async () => {
  const { tab, at } = await site();
  await tab.hand(handOver(null, 'one', 'two', 'three', 'four', 'five'));
  const does = tab.answers.PUT;
  let puts = 0;
  tab.answers.PUT = (...asked) => ((puts += 1) > 3 ? undefined : does(...asked));
  await submit(tab);
  assert.equal(tab.state(), 'changes');
  assert.match(says(tab), /still here.*goes on with the files that are missing/);
  assert.equal(at.live, null);

  const { answer, come } = later();
  tab.answers.PUT = async (...asked) => {
    await answer;
    return does(...asked);
  };
  const sending = submit(tab);
  await settle();
  assert.equal(says(tab), 'Sending the new pages: 0 of 2 files.');
  await tab.press('drop');
  assert.equal(tab.state(), 'changes', 'nothing leads away meanwhile');
  come();
  await sending;
  assert.equal(says(tab), 'Published. This is version 1.');
});

test('files that the site says are missing are sent, but not for ever', async () => {
  const { tab, at } = await site();
  await tab.hand(handOver(null, 'one'));
  // What was there when it was asked is gone.
  const [file] = await named('one');
  const does = tab.answers['POST versions'];
  let forgets = 1;
  tab.answers['POST versions'] = (body) => {
    if ((forgets -= 1) >= 0) at.forget(file.sha256);
    return does(body);
  };
  await submit(tab);
  assert.equal(at.live.number, 1);

  await tab.hand(handOver(1, 'two'));
  const [other] = await named('two');
  tab.answers['POST versions'] = (body) => {
    at.forget(other.sha256);
    return does(body);
  };
  const before = tab.sent.length;
  await submit(tab);
  assert.equal(tab.sent.length - before, 6);
  assert.match(says(tab), /did not keep all of the files/);
  assert.equal(tab.state(), 'changes');
});

test('a file that is not taken says why', async () => {
  for (const [answer, why] of [
    [[413, { error: 'too_large' }], /^\u20680\.html\u2069 is larger than your site takes/],
    [[507, { error: 'no_room' }], /no room/],
    [[400, { error: 'other_content' }], /did not take this/],
    [[503, { error: 'unavailable' }], /did not answer/],
  ]) {
    const { tab, at } = await site();
    await tab.hand(handOver(null, 'one'));
    tab.answers.PUT = answer;
    await submit(tab);
    assert.equal(tab.state(), 'changes');
    assert.match(says(tab), why);
    assert.equal(at.live, null);
  }
});

test('a publication whose answer is lost is said to be open, and then done', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  at.loseAnswer('POST versions');
  await submit(tab);
  assert.equal(tab.state(), 'changes');
  assert.match(says(tab), /may already be online/);
  await submit(tab);
  assert.equal(says(tab), 'Published. This is version 4.');
  assert.deepEqual([at.live.number, published(at)], [4, [4]]);
});

test('pages that start from what this tab replaced itself can follow', async () => {
  // The answer is lost, and the next pages still start from version 3.
  const lost = await site({ live: ['one'] });
  await lost.tab.hand(handOver(3, 'two'));
  lost.at.loseAnswer('POST versions');
  await submit(lost.tab);
  await lost.tab.hand(handOver(3, 'three'));
  await lost.tab.press('open');
  assert.equal(lost.tab.state(), 'changes');
  assert.equal(says(lost.tab), 'Published. This is version 4.');
  assert.deepEqual(published(lost.at), [4]);
  assert.equal(lost.tab.find('[data-replaces]').isGone, true);
  await submit(lost.tab);
  assert.deepEqual(lost.at.live.files, await named('three'));
  assert.deepEqual([lost.at.live.number, published(lost.at)], [5, [4, 5]]);

  // In whatever order they were handed over.
  const other = await site({ live: ['one'] });
  const set = handOver(3, 'two', 'three');
  await other.tab.hand({ ...set, files: set.files.toReversed() });
  other.at.loseAnswer('POST versions');
  await submit(other.tab);
  await other.tab.hand(handOver(3, 'four'));
  await other.tab.press('open');
  assert.equal(other.tab.state(), 'changes');

  // And again and again.
  for (const base of [3, 4, 5]) {
    await lost.tab.hand(handOver(base, `from ${base}`));
    assert.equal(lost.tab.state(), 'changes', `from ${base}`);
    assert.equal(lost.tab.find('[data-replaces]').isGone, true);
    await submit(lost.tab);
  }
  assert.equal(lost.at.live.number, 8);

  // But not over somebody else's.
  await lost.at.publish('somebody');
  await lost.tab.hand(handOver(3, 'four'));
  assert.equal(lost.tab.state(), 'cannot');
});

test('the first pages that are followed at once need no tick, a new start does', async () => {
  const { tab, at } = await site();
  await tab.hand(handOver(null, 'one'));
  const does = tab.answers['POST versions'];
  const { answer, come } = later();
  tab.answers['POST versions'] = async (body) => {
    await answer;
    return does(body);
  };
  const publishing = submit(tab);
  await settle();
  // The sandbox cannot know of version 1 yet.
  await tab.hand(handOver(null, 'two'));
  come();
  await publishing;
  assert.equal(tab.state(), 'changes');
  assert.equal(tab.find('[data-replaces]').isGone, true);
  await submit(tab);
  assert.deepEqual(published(at), [1, 2]);

  // Now it knows.
  await tab.hand(handOver(null, 'another site'));
  assert.equal(tab.state(), 'changes');
  assert.equal(publishButton(tab).disabled, true);
});

test('pages that replaced the whole site are no start for older ones', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(null, 'another site'));
  tab.find('#replaces').checked = true;
  tab.find('#replaces').fire('change');
  await submit(tab);
  assert.equal(at.live.number, 4);
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'cannot');
});

test('pages of another sandbox do not follow what this one published', async () => {
  const other = 'http://localhost:8788';
  const { tab } = await site({ live: ['one'], addresses: `${SANDBOX} ${other}` });
  await tab.hand(handOver(3, 'two'));
  await submit(tab);
  await tab.hand(handOver(3, 'three'), other);
  assert.equal(tab.state(), 'cannot');
});

test('a publication that nobody saw arrive is said when it is found', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  at.loseAnswer('POST versions');
  await submit(tab);
  await tab.press('drop');
  assert.equal(tab.state(), 'open');
  assert.equal(says(tab), 'Published. This is version 4.');
  assert.deepEqual(published(at), [4]);
  // Once.
  await tab.press('replace');
  await tab.press('open');
  assert.equal(says(tab), '');
  assert.deepEqual(published(at), [4]);
});

test('pages that a reloaded tab finds online are a start too', async () => {
  const { tab } = await site({ live: ['one'], number: 4 });
  await tab.hand(handOver(3, 'one'));
  assert.equal(says(tab), 'Nothing changed: these pages are already online.');
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'changes');
  assert.equal(tab.find('[data-replaces]').isGone, true);
});

/** The pages that are shown need the tick, because something was undone. */
function needsTickAfterUndo(tab) {
  assert.equal(tab.state(), 'changes');
  assert.match(
    tab.find('[data-start]').textContent,
    sentence`^Something was undone on ${DATE}, after these pages were started\. Publishing them replaces the whole site\.$`,
  );
  assert.equal(publishButton(tab).disabled, true);
}

test('the pages that were undone can come back corrected', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'mistake'));
  await submit(tab);
  await at.undo();
  await tab.hand(handOver(4, 'corrected'));
  needsTickAfterUndo(tab);
  tab.find('#replaces').checked = true;
  tab.find('#replaces').fire('change');
  await submit(tab);
  assert.deepEqual(at.live.files, await named('corrected'));

  // Also those that start from what this tab replaced.
  await at.undo();
  await tab.hand(handOver(4, 'corrected again'));
  needsTickAfterUndo(tab);
  await tab.press('drop');

  // Somebody publishes after the undo.
  await at.publish('somebody');
  await tab.hand(handOver(4, 'late'));
  assert.equal(tab.state(), 'cannot');
});

test('several undos in a row leave the pages a way back', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await at.publish('two');
  await at.publish('three');
  for (let n = 0; n < 3; n += 1) await at.undo();
  assert.deepEqual([at.live.number, at.live.back_to], [8, 1]);
  await tab.hand(handOver(5, 'corrected'));
  needsTickAfterUndo(tab);
});

test('pages whose own start is online again need the tick too', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await at.publish('somebody');
  await at.undo();
  assert.deepEqual(at.live.files, await named('one'));
  await tab.hand(handOver(3, 'two'));
  needsTickAfterUndo(tab);
});

test('an undo in this tab makes no way over what somebody else published', async () => {
  const { tab, at } = await site({ live: ['one'], undo_to: { ...EARLIER, number: 4 } });
  await at.publish('two of somebody');
  await at.publish('three of somebody');
  await tab.hand(handOver(3, 'mine'));
  assert.equal(tab.state(), 'cannot');
  await tab.press('drop');
  await tab.press('undo');
  tab.answers['POST undo'] = async () => {
    await at.undo();
    return [201, at.live];
  };
  await submit(tab);
  assert.deepEqual(at.live.files, await named('two of somebody'));
  assert.deepEqual(published(at), [], 'the sandbox has nothing online');
  await tab.hand(handOver(3, 'mine again'));
  assert.equal(tab.state(), 'cannot');
});

test('after a lost answer nothing is said to have failed', async () => {
  // Somebody published after it.
  const after = await site({ live: ['one'] });
  await after.tab.hand(handOver(3, 'two'));
  after.at.loseAnswer('POST versions');
  await submit(after.tab);
  await after.at.publish('somebody');
  await submit(after.tab);
  assert.equal(after.tab.state(), 'cannot');
  assert.match(after.tab.find('[data-why]').textContent, /^Version 5 has been online since/);

  // The owner does not ask again.
  const left = await site({ live: ['one'] });
  await left.tab.hand(handOver(3, 'two'));
  left.tab.answers['POST versions'] = undefined;
  await submit(left.tab);
  await left.tab.press('drop');
  assert.equal(left.tab.state(), 'open');
  assert.match(says(left.tab), /did not answer before\. This page shows what is online now/);

  // The session ended meanwhile.
  const out = await site({ live: ['one'] });
  await out.tab.hand(handOver(3, 'two'));
  out.at.loseAnswer('POST versions');
  await submit(out.tab);
  out.at.signedIn = false;
  await submit(out.tab);
  assert.equal(out.tab.state(), 'enter');
  await submit(out.tab);
  assert.equal(says(out.tab), 'Published. This is version 4.');
});

test('signed out in the middle, the pages wait for the key', async () => {
  for (const when of ['PUT', 'POST versions']) {
    const { tab, at } = await site();
    await tab.hand(handOver(null, 'one', 'two'));
    const does = tab.answers[when];
    tab.answers[when] = (...asked) => {
      at.signedIn = false;
      return does(...asked);
    };
    await submit(tab);
    tab.answers[when] = does;
    assert.equal(tab.state(), 'enter');
    assert.equal(says(tab), 'You were signed out. Open your site again with your key.');
    assert.match(isWaiting(tab), /are here/);
    await submit(tab);
    assert.equal(tab.state(), 'changes');
    await submit(tab);
    assert.equal(at.live.number, 1);
  }
});

test('a tab that is loaded again says when nobody hands the pages over', async () => {
  const { tab } = await site();
  await tab.hand(handOver(null, 'one'));
  // The sandbox's tab is closed.
  const again = await site({ kept: tab.kept, opener: null });
  assert.equal(again.tab.state(), 'open');
  assert.match(
    isWaiting(again.tab),
    /^The tab where you built your site did not answer\..*Go back to it once.*start from there\.$/,
  );
  const plain = await site({ opener: null });
  assert.equal(plain.tab.find('[data-pages]').hidden, true);
});

test('coming back from the sandbox asks it again', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { tab, at } = await site();
  for (let n = 0; n < 60; n += 1) t.mock.timers.tick(1000);
  assert.match(isWaiting(tab), /did not answer/);
  const asked = at.said.length;
  tab.window.document.visibilityState = 'hidden';
  tab.fire('visibilitychange');
  assert.equal(at.said.length, asked);
  tab.window.document.visibilityState = 'visible';
  tab.fire('visibilitychange');
  assert.equal(at.said.length, asked + 1);
  const [first, again] = [at.said[0], at.said.at(-1)].map(([, it]) => it.round);
  assert.notEqual(first, again, 'it is another round');
  assert.equal(isWaiting(tab), 'Waiting for the pages from the tab where you built your site.');
  await tab.hand(handOver(null, 'one'));
  assert.equal(tab.state(), 'changes');
});

test('a window that is looked at again asks too', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { tab, at } = await site();
  for (let n = 0; n < 60; n += 1) t.mock.timers.tick(1000);
  const asked = at.said.length;
  tab.fire('focus');
  assert.equal(at.said.length, asked + 1);
});

test('a link that is opened during a publication that fails keeps the reason', async () => {
  const { tab } = await site({ live: ['one'] });
  tab.answers['POST code'] = [204];
  await tab.hand(handOver(3, 'two'));
  const { answer, come } = later();
  tab.answers.PUT = answer;
  const publishing = submit(tab);
  await settle();
  await tab.bring(`#${CODE}`);
  come([507, { error: 'no_room' }]);
  await publishing;
  assert.equal(tab.state(), 'make');
  assert.match(says(tab), /no room for these pages/);
});

/** A tab that publishes these files, whose answer comes when the test says so. */
async function publishing(t, ...contents) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, ...contents));
  const waiting = [];
  const does = tab.answers.PUT;
  tab.answers.PUT = async (...asked) => {
    const { answer, come } = later();
    waiting.push(come);
    await answer;
    return does(...asked);
  };
  const done = submit(tab);
  await settle();
  const pass = async (seconds) => {
    for (let n = 0; n < seconds; n += 1) t.mock.timers.tick(1000);
    await settle();
  };
  const arrive = async () => {
    waiting.shift()();
    await settle();
  };
  return { tab, at, done, pass, arrive };
}

test('a request that hangs is said to, and that loading the page again is safe', async (t) => {
  const { tab, done, pass, arrive } = await publishing(t, 'two');
  await pass(29);
  assert.equal(says(tab), 'Sending the new pages: 0 of 1 files.');
  await pass(1);
  assert.match(says(tab), /unusually long.*load this page again.*nothing is published twice/i);
  assert.ok(tab.find('[data-newer]').disabled, 'nothing is given up');
  await arrive();
  await done;
  assert.equal(says(tab), 'Published. This is version 4.');
  await pass(60);
  assert.equal(says(tab), 'Published. This is version 4.', 'and nothing comes after it');
});

test('what goes on is not said to hang', async (t) => {
  const { tab, done, pass, arrive } = await publishing(t, 'two', 'three');
  await pass(20);
  await arrive();
  await pass(20);
  assert.doesNotMatch(says(tab), /unusually long/);
  await pass(10);
  assert.match(says(tab), /unusually long/);
  await arrive();
  await done;
});

test('an undo that hangs is said to, and a new key is not', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { tab } = await undoing(new Promise(() => {}));
  submit(tab);
  await settle();
  for (let n = 0; n < 30; n += 1) t.mock.timers.tick(1000);
  assert.match(says(tab), /unusually long.*which version is online/);

  const other = await site({ live: ['one'] });
  other.tab.answers['POST key'] = new Promise(() => {});
  await other.tab.press('replace');
  sendNewKey(other.tab);
  await settle();
  for (let n = 0; n < 30; n += 1) t.mock.timers.tick(1000);
  assert.equal(says(other.tab), 'One moment…');
});

test('how far it is, is seen at once and said now and then', async (t) => {
  const { tab, done, pass, arrive } = await publishing(t, '2', '3', '4', '5', '6');
  const bar = tab.find('[data-progress]');
  assert.deepEqual([bar.hidden, bar.value, bar.max], [false, 0, 5]);
  await arrive();
  await pass(2);
  await arrive();
  assert.equal(bar.value, 2);
  assert.equal(says(tab), 'Sending the new pages: 0 of 5 files.');
  await pass(3);
  await arrive();
  assert.equal(says(tab), 'Sending the new pages: 3 of 5 files.');
  await arrive();
  await arrive();
  await done;
  assert.equal(tab.state(), 'open');
});

const EARLIER = { number: 2, published_at: DATE, back_to: 1 };

/** The question whether version 2 shall come back in the place of version 3. */
async function undoing(answer) {
  const { tab, at } = await site({ live: ['three'], undo_to: EARLIER });
  tab.answers['POST undo'] = answer;
  await tab.press('undo');
  assert.match(tab.find('[data-question]').textContent, sentence`^Put version 2 of ${DATE} back`);
  return { tab, at };
}

test('undo asks first, and says what is back', async () => {
  const { tab, at } = await undoing([201, { number: 4 }]);
  assert.ok(!names(tab).includes('POST undo'));
  await submit(tab);
  const undo = tab.sent.find((it) => it.name === 'POST undo');
  assert.deepEqual(undo.body, { base: 3, to: 2 });
  assert.deepEqual(published(at), [], 'its pages did not go online');
  assert.equal(tab.state(), 'open');
  assert.match(says(tab), /^Version 2 of .* is back online\.$/);
});

test('without an earlier version there is nothing to undo', async () => {
  const { tab } = await site({ live: ['one'] });
  assert.equal(tab.find('[data-do=undo]').isGone, true);
});

test('an undo whose answer is lost is said to be open, and then done', async () => {
  const { tab } = await undoing(undefined);
  await submit(tab);
  assert.equal(tab.state(), 'undo');
  assert.match(says(tab), /may already be back online/);
  const live = { number: 4, published_at: DATE, back_to: 1, files: [] };
  tab.answers['POST undo'] = [409, { error: 'outdated', live }];
  await submit(tab);
  assert.equal(tab.state(), 'open');
  assert.match(says(tab), /^Version 2 of .* is back online\.$/);

  const left = await undoing([500, {}]);
  await submit(left.tab);
  await left.tab.press('open');
  assert.match(says(left.tab), /did not answer before/);
});

test('what somebody else did is not taken for the undo', async () => {
  for (const live of [
    { number: 4, back_to: 3 }, // published
    { number: 4, back_to: 0 }, // undone to an older one
    { number: 5, back_to: 1 },
    null,
  ]) {
    const { tab } = await undoing([409, { error: 'outdated', live }]);
    await submit(tab);
    assert.equal(tab.state(), 'open');
    assert.match(says(tab), /was changed in the meantime/);
  }
});

test('when another version would come back the owner is asked again', async () => {
  const undo_to = { number: 1, published_at: OLD, back_to: 0 };
  const { tab } = await undoing([409, { error: 'another_version', undo_to }]);
  await submit(tab);
  assert.equal(tab.state(), 'undo');
  assert.match(tab.find('[data-question]').textContent, sentence`^Put version 1 of ${OLD} back`);
  assert.match(says(tab), /^Version 2 of .* is damaged/);
  tab.answers['POST undo'] = [201, { number: 4 }];
  await submit(tab);
  assert.deepEqual(tab.sent.findLast((it) => it.name === 'POST undo').body, { base: 3, to: 1 });
  assert.match(says(tab), sentence`^Version 1 of ${OLD} is back online`);
});

test('a version that became whole again is not said to be damaged', async () => {
  const undo_to = { number: 2, published_at: DATE, back_to: 1 };
  const { tab } = await site({
    live: ['three'],
    undo_to: { number: 1, published_at: OLD, back_to: 0 },
  });
  tab.answers['POST undo'] = [409, { error: 'another_version', undo_to }];
  await tab.press('undo');
  await submit(tab);
  assert.match(tab.find('[data-question]').textContent, /^Put version 2 of/);
  assert.match(says(tab), sentence`^Version 2 of ${DATE} can come back again\.$`);
  assert.doesNotMatch(says(tab), /damaged/);
});

test('pages that come while the site is looked at again take no harm', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  at.loseAnswer('POST versions');
  await submit(tab);
  await tab.hand(handOver(3, 'three'));
  const does = tab.answers['POST check'];
  const { answer, come } = later();
  tab.answers['POST check'] = async (...asked) => {
    await answer;
    return does(...asked);
  };
  const opening = tab.press('open');
  await settle();
  await tab.hand(handOver(3, 'four'));
  come();
  await opening;
  await submit(tab);
  assert.deepEqual(at.live.files, await named('four'));
});

test('undo asks about what the page showed, whatever came since', async () => {
  const { tab, at } = await site({ live: ['three'], undo_to: EARLIER });
  // Somebody else undoes the last step, and then new pages come.
  await at.undo();
  at.undo_to = undefined;
  const { answer, come } = later();
  tab.answers['POST check'] = answer;
  tab.hand(handOver(4, 'four'));
  await settle();
  await settle();
  assert.equal(tab.state(), 'open');
  await tab.press('undo');
  assert.equal(tab.state(), 'undo');
  assert.match(tab.find('[data-question]').textContent, /^Put version 2 of/);
  come([200, {}]);
});

test('an undo that is refused says why', async () => {
  for (const [error, why] of [
    ['damaged', /are damaged/],
    ['nothing_to_undo', /no earlier version/],
  ]) {
    const { tab } = await undoing([409, { error }]);
    await submit(tab);
    assert.equal(tab.state(), 'open');
    assert.match(says(tab), why);
  }
  const { tab, at } = await undoing([401, { error: 'signed_out' }]);
  at.signedIn = false;
  await submit(tab);
  assert.equal(tab.state(), 'enter');
  assert.equal(says(tab), 'You were signed out. Open your site again with your key.');
});

test('the page calls the sandbox by what the owner knows of it', () => {
  for (const [name, script] of Object.entries(scripts)) {
    const said = script.replace(/^\s*(\/\/|\/?\*).*$/gm, '').match(/'[^'\n]*'/g) ?? [];
    const named = said.filter((text) => /sandbox/i.test(text));
    assert.deepEqual(named, name === 'pages.js' ? ["'sandboxes'"] : [], name);
  }
});

// ---------------------------------------------------------------------------
// Seeing the new pages, and where they lead
// ---------------------------------------------------------------------------

/** What is in the frame now. */
const inFrame = (tab) => {
  let frame = tab.find('[data-frame]');
  while (frame.replacedBy) frame = frame.replacedBy;
  return frame;
};
const link = (address, more = '') => `<a href="${address}">write to us</a>${more}`;
const saysOfLeads = (tab) => tab.find('[data-leads-say]').textContent;
const leads = (tab) =>
  (tab.find('[data-list=leads]').querySelector('ul').children ?? []).map((item) =>
    item.children[0].children.map((it) => it.textContent ?? it).join(''),
  );
/** Let the page look at what it was given. */
const looked = async (tab) => {
  for (let n = 0; n < 50 && /^Looking/.test(saysOfLeads(tab)); n += 1) await settle();
};
const NEW_ADDRESSES = /^These pages lead to addresses that are not on your site today/;
const NO_NEW_ADDRESS = 'Nothing in these pages leads to a new address.';

test('what is seen and what is listed is what goes online', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, link('mailto:first@a.example')));
  await looked(tab);
  assert.match(inFrame(tab).srcdoc, /write to us/);
  const seen = inFrame(tab);
  assert.deepEqual(leads(tab), ['E-mail to first@a.example']);

  // Newer pages change nothing of it before somebody asks for them.
  await tab.hand(handOver(3, link('mailto:second@a.example', 'second')));
  await looked(tab);
  assert.equal(inFrame(tab), seen);
  assert.deepEqual(leads(tab), ['E-mail to first@a.example']);
  assert.equal(publishButton(tab).disabled, true);
  await tab.press('open');
  await looked(tab);
  assert.match(inFrame(tab).srcdoc, /second/);
  assert.deepEqual(leads(tab), ['E-mail to second@a.example']);

  // Nor does an answer that gets lost.
  at.loseAnswer('POST versions');
  const last = inFrame(tab);
  await submit(tab);
  assert.match(says(tab), /may already be online/);
  assert.equal(inFrame(tab), last);
  await submit(tab);
  assert.deepEqual(at.live.files, await named(link('mailto:second@a.example', 'second')));
});

test('a page that is chosen takes the place of the other at once', async () => {
  const { tab } = await site();
  await tab.hand(handOver(null, 'zero', 'one', 'two'));
  const first = inFrame(tab);
  assert.match(first.srcdoc, /zero/);
  const choice = tab.find('#seen');
  for (const n of [1, 2]) {
    choice.value = `${n}.html`;
    choice.fire('change');
  }
  assert.match(inFrame(tab).srcdoc, /two/);
  assert.match(inFrame(tab).title, /2\.html/);
  assert.notEqual(inFrame(tab), first, 'and leaves no step in the history of the tab');
});

test('what is online is asked for only to know an address', async () => {
  const known = link('mailto:known@a.example');
  const { tab } = await site({ live: [known, 'two', 'three'] });
  const asked = () => names(tab).filter((it) => it.startsWith('GET files')).length;
  await tab.hand(handOver(3, known, 'changed'));
  await looked(tab);
  assert.equal(saysOfLeads(tab), NO_NEW_ADDRESS);
  assert.equal(asked(), 0);

  // Known from a page that did not change, then from one that did.
  await tab.hand(handOver(3, known, known + 'changed'));
  await tab.press('open');
  await looked(tab);
  assert.equal(saysOfLeads(tab), NO_NEW_ADDRESS);
  assert.equal(asked(), 0);
  await tab.hand(handOver(3, 'changed', known));
  await tab.press('open');
  await looked(tab);
  assert.equal(saysOfLeads(tab), NO_NEW_ADDRESS);
  assert.ok(asked() > 0);
});

test('a page that is online and cannot be read is said to, and is asked for again', async () => {
  for (const answer of [[503, { error: 'unreadable' }], [404, { error: 'no_file' }], undefined]) {
    const { tab, at } = await site({ live: [link('mailto:known@a.example')] });
    const works = tab.answers['GET files'];
    tab.answers['GET files'] = () => answer;
    await tab.hand(handOver(3, link('mailto:known@a.example', 'changed')));
    await looked(tab);
    assert.match(saysOfLeads(tab), NEW_ADDRESSES);
    assert.equal(tab.find('[data-leads-doubt]').hidden, false);
    assert.match(tab.find('[data-leads-doubt]').textContent, /could not be read in .*0\.html/);
    assert.equal(publishButton(tab).disabled, false);

    tab.answers['GET files'] = works;
    await tab.find('[data-leads-again]').fire('click');
    assert.equal(saysOfLeads(tab), NO_NEW_ADDRESS);
    assert.equal(tab.find('[data-leads-doubt]').hidden, true);
    assert.equal(at.live.number, 3);
  }
});

test('somebody who was signed out meanwhile hears it, and keeps the pages', async () => {
  const { tab, at } = await site({ live: ['one'] });
  tab.answers['GET files'] = () => {
    at.signedIn = false;
    return [401, { error: 'signed_out' }];
  };
  await tab.hand(handOver(3, link('mailto:new@a.example')));
  await looked(tab);
  assert.equal(tab.state(), 'enter');
  assert.match(says(tab), /^You were signed out/);
  assert.match(isWaiting(tab), /^New pages from/);
});

test('a look that the owner is ahead of changes nothing', async () => {
  const { tab, at } = await site({ live: ['one'] });
  const wait = later();
  tab.answers['GET files'] = () => wait.answer;
  await tab.hand(handOver(3, link('mailto:new@a.example')));
  // Published before the site has said what was online.
  await submit(tab);
  assert.equal(at.live.number, 4);
  assert.equal(tab.state(), 'open');
  wait.come([401, { error: 'signed_out' }]);
  await settle();
  assert.equal(tab.state(), 'open');

  // While a publication is on its way, the publication says what became of it.
  const other = later();
  const publication = later();
  tab.answers['GET files'] = () => other.answer;
  await tab.hand(handOver(4, link('mailto:other@a.example')));
  tab.answers['POST versions'] = () => publication.answer;
  const sending = submit(tab);
  other.come([401, { error: 'signed_out' }]);
  await looked(tab);
  assert.equal(tab.state(), 'changes');
  assert.match(tab.find('[data-leads-doubt]').textContent, /could not be read/);
  publication.come([401, { error: 'signed_out' }]);
  await sending;
  assert.equal(tab.state(), 'enter');
});

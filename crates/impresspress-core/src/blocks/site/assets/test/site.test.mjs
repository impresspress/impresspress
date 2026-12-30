// The page of the site's owner (`site.js`): which state it shows, what it
// sends, and that a one-time code is out of the address first. Run with
// `node --test crates/impresspress-core/src/blocks/site/assets/test/*.test.mjs`.
//
// `page.rs` has the states. A stub of one here is any element that the script
// asks it for; that they are there is what the browser test shows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { describe, listOf, start } from './load.mjs';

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
  focus() {}
  select() {}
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
  open: ['undo', 'replace', 'leave'],
  changes: ['drop'],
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
      return button;
    });
  }
  querySelectorAll(selector) {
    return selector.includes('[data-do]') ? this.buttons : [];
  }
  querySelector(selector) {
    if (selector === '#address' && !['make', 'enter', 'replace'].includes(this.name)) return null;
    if (selector === '[data-pages]' && !['enter', 'open'].includes(this.name)) return null;
    if (selector === '[data-do=undo]') return this.buttons.find((it) => it.name === 'undo');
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
        if (id === 'sandboxes') return { dataset: { addresses: SANDBOX } };
        return { content: { cloneNode: () => new StubState(id.replace('state-', '')) } };
      },
    },
    addEventListener: (type, listener) => listeners.set(type, listener),
    async fetch(address, { method, body }) {
      const name = `${method} ${address.replace('/b/site/api/', '')}`;
      log.push(name);
      sent.push({ name, body: body instanceof ArrayBuffer ? body : body && JSON.parse(body) });
      const given = answers[name] ?? (name.startsWith('PUT') ? answers.PUT : undefined);
      const answer = await (typeof given === 'function' ? given(sent.at(-1).body, name) : given);
      if (!answer) throw new TypeError('no connection');
      const [status, says] = answer;
      return {
        status,
        headers: new Headers(says ? { 'Content-Type': 'application/json' } : {}),
        json: async () => says,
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
    assert.ok(button && !button.isGone, `${state()} has a button for ${what}`);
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
  const live = { published_at: '2026-12-30T14:05:00Z', files: [{ size: 10 }] };
  assert.match(describe(live), /^Online since 3[01] December 2026.*: 1 file, 1 KB\.$/);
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
  base,
  files: contents.map((text, n) => ({ path: `${n}.html`, bytes: bytes(text) })),
});
const DATE = '2026-12-30T14:05:00Z';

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
  const at = {
    said: [],
    signedIn,
    undo_to,
    live: live && { number, published_at: DATE, back_to: number - 1, files: await named(...live) },
  };
  for (const file of at.live?.files ?? []) stored.add(file.sha256);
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
    PUT: signedInOnly((_body, name) => {
      stored.add(name.replace('PUT files/', ''));
      return [204];
    }),
    'POST versions': signedInOnly(({ base, files }) => {
      const lacks = missing(files);
      if (same(files) && lacks.length === 0) return [200, at.live];
      if (base !== (at.live?.number ?? 0)) return outdated();
      if (lacks.length > 0) return [409, { error: 'missing', files: lacks }];
      at.live = { number: base + 1, published_at: DATE, back_to: base, files };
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
const texts = (tab, selector) => tab.find(selector).children.map((it) => it.textContent);
const published = (at) =>
  at.said.filter(([, it]) => it.type.endsWith(':published')).map(([, it]) => it.version);
const isWaiting = (tab) => tab.find('[data-pages]').textContent;

test('nothing is sent before the key', async () => {
  const { tab, at } = await site({ signedIn: false });
  assert.equal(tab.state(), 'enter');
  assert.equal(isWaiting(tab), 'Waiting for the pages from the sandbox.');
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
  assert.deepEqual(
    tab
      .find('[data-list=changed]')
      .querySelector('ul')
      .children.map((it) => it.textContent),
    ['1.html'],
  );
  assert.equal(tab.find('[data-list=removed]').querySelector('[data-count]').textContent, 1);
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
    /^Somebody published version 3 on 3[01] December 2026.* They were not published, because that would undo it\.$/,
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
  assert.deepEqual(texts(tab, '[data-refused]'), refused);
});

test('the same pages sent twice leave the page as it is', async () => {
  const { tab } = await site({ live: ['one'] });
  await tab.hand(handOver(null, 'two'));
  const shown = tab.find('#replaces');
  await tab.hand(handOver(null, 'two'));
  assert.equal(tab.find('#replaces'), shown);
  await tab.hand(handOver(3, 'three'));
  assert.notEqual(tab.find('#replaces'), shown, 'others take their place');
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
  assert.match(tab.find('[data-why]').textContent, /^Somebody published version 4/);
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
    [[413, { error: 'too_large' }], /^0\.html is larger than your site takes/],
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

test('after a lost answer nothing is said to have failed', async () => {
  // Somebody published after it.
  const after = await site({ live: ['one'] });
  await after.tab.hand(handOver(3, 'two'));
  after.at.loseAnswer('POST versions');
  await submit(after.tab);
  await after.at.publish('somebody');
  await submit(after.tab);
  assert.equal(after.tab.state(), 'cannot');
  assert.doesNotMatch(after.tab.find('[data-why]').textContent, /not published/);

  // The owner does not ask again.
  const left = await site({ live: ['one'] });
  await left.tab.hand(handOver(3, 'two'));
  left.at.loseAnswer('POST versions');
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
    assert.equal(says(tab), 'You were signed out in the meantime.');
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
  assert.match(isWaiting(again.tab), /did not answer.*open the sandbox again/);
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
  assert.equal(isWaiting(tab), 'Waiting for the pages from the sandbox.');
  await tab.hand(handOver(null, 'one'));
  assert.equal(tab.state(), 'changes');
});

const EARLIER = { number: 2, published_at: DATE, back_to: 1 };

/** The question whether version 2 shall come back in the place of version 3. */
async function undoing(answer) {
  const { tab, at } = await site({ live: ['three'], undo_to: EARLIER });
  tab.answers['POST undo'] = answer;
  await tab.press('undo');
  assert.match(tab.find('[data-question]').textContent, /^Put version 2 of 3[01] December 2026/);
  return { tab, at };
}

test('undo asks first, and says what is back', async () => {
  const { tab } = await undoing([201, {}]);
  assert.ok(!names(tab).includes('POST undo'));
  await submit(tab);
  const undo = tab.sent.find((it) => it.name === 'POST undo');
  assert.deepEqual(undo.body, { base: 3, to: 2 });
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
  const undo_to = { number: 1, published_at: '2026-11-02T10:00:00Z', back_to: 0 };
  const { tab } = await undoing([409, { error: 'another_version', undo_to }]);
  await submit(tab);
  assert.equal(tab.state(), 'undo');
  assert.match(tab.find('[data-question]').textContent, /^Put version 1 of 2 November 2026/);
  assert.match(says(tab), /^Version 2 of .* is damaged/);
  tab.answers['POST undo'] = [201, {}];
  await submit(tab);
  assert.deepEqual(tab.sent.findLast((it) => it.name === 'POST undo').body, { base: 3, to: 1 });
  assert.match(says(tab), /^Version 1 of 2 November 2026.* is back online/);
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
  assert.equal(says(tab), 'You were signed out in the meantime.');
});

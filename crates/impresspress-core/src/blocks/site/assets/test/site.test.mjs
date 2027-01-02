// The page of the site's owner (`site.js`): which state it shows, what it
// sends, and that a one-time code is out of the address first. Run with
// `node --test crates/impresspress-core/src/blocks/site/assets/test/*.test.mjs`.
//
// `page.rs` has the states. A stub of one here is any element that the script
// asks it for; that they are there is what the browser test shows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { pack } from '../../../../ui/assets/test/pack.mjs';
import { dateOf, describe, listOf, scripts, start } from './load.mjs';

const SANDBOX = 'https://sandbox.impresspress.org';
const BUILD = 'https://build.impresspress.org';
/** What a site takes pages from until its owner sets something else. */
const BUILT_IN = `${BUILD} ${SANDBOX}`;
const CODE = `code_${'7'.repeat(32)}`;
const ROOM = { max_files: 100, max_site_bytes: 10 * 1024 * 1024, max_file_bytes: 512 * 1024 };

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
  prepend(child) {
    this.children = [child, ...(this.children ?? [])];
  }
  focus() {
    this.isFocused = true;
  }
  click() {
    this.isPressed = true;
  }
  select() {}
  cloneNode() {
    return new StubElement(this.name);
  }
  replaceWith(other) {
    if (other !== this) this.replacedBy = other;
  }
  /** The buttons in this one, as they are now. */
  get inside() {
    const here = (this.children ?? []).filter((it) => it instanceof StubElement);
    const now = here.map((it) => it.replacedBy ?? it);
    return now.flatMap((it) => (it.name === 'button' ? [it] : it.inside));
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
  lost: ['open'],
  lostLink: ['open'],
  open: ['change', 'undo', 'messages', 'download', 'zip', 'replace', 'leave'],
  download: ['open'],
  zip: ['open'],
  bring: ['leaveOut'],
  messages: ['open', 'messages'],
  changes: ['open', 'drop'],
  cannot: ['change', 'drop'],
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
    const inMessages = selector.includes('[data-messages] button')
      ? this.querySelector('[data-messages]').inside
      : [];
    const older = selector.includes('[data-older]') ? [this.querySelector('[data-older]')] : [];
    return selector.includes('[data-do]') ? [...this.buttons, ...older, ...inMessages] : [];
  }
  querySelector(selector) {
    if (selector === '#address' && !['make', 'enter', 'replace'].includes(this.name)) return null;
    const forPages = ['waiting', 'enter', 'open', 'messages', 'zip'];
    if (selector === '[data-pages]' && !forPages.includes(this.name)) return null;
    const [, what] = /^\[data-do=(\w+)\]$/.exec(selector) ?? [];
    if (what) return this.buttons.find((it) => it.name === what);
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
  hasPopUps = true,
} = {}) {
  const log = [];
  const opened = [];
  const shown = [];
  const sent = [];
  const listeners = new Map();
  const listen = (type, listener) => {
    listeners.set(type, [...(listeners.get(type) ?? []), listener]);
  };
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
    hostname: 'bakery.example',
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
    setInterval: (...args) => void setInterval(...args).unref?.(),
    navigator: {},
    history: {
      replaceState(_state, _title, address) {
        log.push(`address ${address}`);
        location.hash = '';
      },
    },
    document: {
      visibilityState: 'visible',
      addEventListener: listen,
      createElement: (name) => new StubElement(name),
      getElementById: (id) => {
        if (id === 'page') return page;
        if (id === 'sandboxes') {
          return { dataset: { addresses, builtIn: BUILT_IN, room: JSON.stringify(ROOM) } };
        }
        return { content: { cloneNode: () => new StubState(id.replace('state-', '')) } };
      },
    },
    addEventListener: listen,
    open(address, name) {
      opened.push([address, name]);
      return hasPopUps ? { focus() {} } : null;
    },
    async fetch(address, { method, body }) {
      const name = `${method} ${address.replace(/^\/b\/site\/(api\/)?/, '')}`;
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
        blob: async () => says,
      };
    },
  };
  const state = () => shown.at(-1).name;
  const find = (selector) => page.querySelector(selector);
  /** Fire an event of the window or the document, and wait for what it leads to. */
  const fire = (type, event) => Promise.all(listeners.get(type).map((it) => it(event)));
  const bring = (newHash) => {
    location.hash = newHash;
    return fire('hashchange');
  };
  /** Press the button that does `what`, as a browser does: not a disabled one. */
  const press = (what) => {
    const button = shown.at(-1).buttons.find((it) => it.dataset.do === what);
    assert.ok(button && !button.isGone && !button.hidden, `${state()} has a button for ${what}`);
    return button.disabled ? undefined : button.fire('click');
  };
  /** What the sandbox hands over, and what the page does with it. */
  const hand = (data, origin = SANDBOX) =>
    fire('message', { source: window.opener, origin, data });
  return {
    window,
    log,
    sent,
    opened,
    answers,
    kept,
    state,
    find,
    bring,
    press,
    hand,
    fire,
  };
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

const MESSAGES = 'GET messages?limit=51';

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

test('how many messages are new is at the button that shows them', async () => {
  for (const [count, label] of [
    [0, 'Read your messages'],
    [1, 'Read your messages (1\u00a0new)'],
    [99, 'Read your messages (99\u00a0new)'],
    [100, 'Read your messages (99+\u00a0new)'],
  ]) {
    const versions = [200, { live: null, new_messages: count }];
    const tab = open({
      answers: { 'GET state': SIGNED_IN, 'GET versions': versions },
    });
    await start(tab.window);
    assert.equal(tab.find('[data-do=messages]').textContent, label);
  }
});

test('new messages stay marked until the owner leaves the list', async () => {
  const [before, during, after] = ['10', '20', '30'].map((s) => `2026-05-01T09:30:${s}+00:00`);
  const one = {
    id: '1',
    name: 'Ann',
    email: 'ann@example.test',
    message: 'Hello',
  };
  const list = (seen_at, listed_at) => [
    200,
    {
      messages: [{ ...one, created_at: before, seen_at }],
      total: 1,
      listed_at,
    },
  ];
  const tab = open({
    answers: {
      'GET state': SIGNED_IN,
      'GET versions': NOTHING_ONLINE,
      'POST seen': [204],
      [MESSAGES]: list(null, before),
    },
  });
  const isNew = () => tab.find('[data-messages]').children[0].children[0].children?.[0] === 'New';
  await start(tab.window);
  await tab.press('messages');
  assert.equal(isNew(), true);
  assert.deepEqual(tab.sent.at(-1), {
    name: 'POST seen',
    body: { ids: ['1'] },
  });
  tab.answers[MESSAGES] = list(during, after);
  await tab.press('messages');
  assert.equal(isNew(), true, 'looked for new ones');
  await tab.press('open');
  await tab.press('messages');
  assert.equal(isNew(), false);
});

/** A site with two messages, one of them new, whose list is open. */
async function reading(seen) {
  const one = { name: 'Ann', email: 'ann@example.test', message: 'Hello', created_at: DATE };
  const messages = [
    { ...one, id: '2', seen_at: null },
    { ...one, id: '1', seen_at: '' },
  ];
  const tab = open({
    answers: {
      'GET state': SIGNED_IN,
      'GET versions': NOTHING_ONLINE,
      'POST seen': seen,
      [MESSAGES]: [200, { messages, total: 2, listed_at: DATE }],
    },
  });
  await start(tab.window);
  await tab.press('messages');
  return tab;
}

test('nothing else can be pressed while a message is being deleted', async () => {
  const tab = await reading([204]);
  const { answer, come } = later();
  tab.answers['DELETE messages/2'] = answer;
  const buttons = () => tab.find('[data-messages]').inside;
  buttons()[0].fire('click');
  assert.equal(buttons().length, 3, 'yes, no, and the one of the other message');
  const older = tab.find('[data-older]');
  const deleting = buttons()[0].fire('click');
  assert.deepEqual(
    [...buttons(), older].map((it) => it.disabled),
    [true, true, true, true],
  );
  come([500]);
  await deleting;
  assert.deepEqual(
    [...buttons(), older].map((it) => it.disabled),
    [false, false, false, false],
  );
});

test('the site is asked how many are new once it knows what was shown', async () => {
  const { answer, come } = later();
  const tab = await reading(answer);
  const back = tab.press('open');
  await settle();
  assert.equal(names(tab).at(-1), 'GET state');
  assert.equal(says(tab), 'One moment…');
  come([204]);
  await back;
  assert.equal(names(tab).at(-1), 'GET versions');
  assert.equal(tab.state(), 'open');
});

test('what was shown and is not heard of holds nothing up for long', async (t) => {
  const failed = await reading(undefined);
  await failed.press('open');
  assert.equal(failed.state(), 'open');

  t.mock.timers.enable({ apis: ['setTimeout'] });
  const never = new Promise(() => {});
  const slow = await reading(never);
  const back = slow.press('open');
  await settle();
  t.mock.timers.tick(2900);
  await settle();
  assert.equal(slow.state(), 'messages');
  t.mock.timers.tick(200);
  await back;
  assert.equal(slow.state(), 'open');

  // Whoever goes elsewhere meanwhile stays there.
  const moved = await reading(never);
  const left = moved.press('open');
  await settle();
  await moved.press('messages');
  const asked = names(moved).length;
  t.mock.timers.tick(3100);
  await left;
  assert.equal(moved.state(), 'messages');
  assert.equal(names(moved).length, asked);

  // Neither does it hold up whoever signs in after the session has ended.
  const ended = await reading(never);
  ended.answers[MESSAGES] = [401, {}];
  await ended.press('messages');
  assert.equal(ended.state(), 'enter');
  ended.answers['POST session'] = [204];
  await ended.find('form').fire('submit');
  assert.equal(ended.state(), 'open');
});

test('every request that says what was shown is waited for', async () => {
  const first = later();
  const tab = await reading(first.answer);
  tab.answers['POST seen'] = [204];
  await tab.press('messages');
  assert.equal(names(tab).filter((it) => it === 'POST seen').length, 2);
  const back = tab.press('open');
  await settle();
  assert.equal(tab.state(), 'messages', 'the first is still on its way');
  first.come([204]);
  await back;
  assert.equal(tab.state(), 'open');
});

test('a request that never ends is waited for once', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const tab = await reading(new Promise(() => {}));
  const back = tab.press('open');
  await settle();
  t.mock.timers.tick(3100);
  await back;
  assert.equal(tab.state(), 'open');
  await tab.press('replace');
  await tab.press('open');
  assert.equal(tab.state(), 'open', 'without a clock that goes on');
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

const LIMITS = {
  max_files: 100,
  max_site_bytes: 10 * 1024 * 1024,
  max_file_bytes: 512 * 1024,
};
const bytes = (text) => new TextEncoder().encode(text).buffer;
const handOver = (base, ...contents) => ({
  type: 'impresspress-site:files',
  protocol: 1,
  round: null,
  base,
  published_at: base === null ? null : DATE,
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
async function site({
  live = null,
  number = 3,
  hasKey = true,
  signedIn = hasKey,
  undo_to = null,
  ...more
} = {}) {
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
    hasKey,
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
    'GET state': () => [200, { key_set: at.hasKey, signed_in: at.signedIn }],
    'POST session': () => {
      at.signedIn = true;
      return [204];
    },
    'GET versions': signedInOnly(() => [
      200,
      { live: at.live, undo_to: at.undo_to, limits: LIMITS },
    ]),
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
    .children.map((it) => it.textContent.replace(/[\u2068\u2069]/g, ''));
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
  assert.match(isWaiting(tab), /^New pages from the page where you build your site are here/);

  await submit(tab);
  assert.equal(tab.state(), 'changes');
  assert.ok(!names(tab).some((name) => name.startsWith('PUT')), 'nor before Publish');
  await submit(tab);
  assert.equal(at.live.number, 1);
});

test('pages that wait for a key are said', async () => {
  const { tab } = await site({ hasKey: false });
  assert.equal(tab.state(), 'waiting');
  assert.equal(isWaiting(tab), 'Waiting for the pages from the tab where you built your site.');
  await tab.hand(handOver(null, 'one'));
  assert.equal(tab.state(), 'waiting');
  assert.equal(
    isWaiting(tab),
    'New pages from the page where you build your site are here. Leave this tab open while you ' +
      'open that link in another one. Once you have the key, come back: you see here what changes.',
  );
  assert.deepEqual(names(tab), ['GET state']);
});

test('an address that the owner set is named, and those that are built in are not', async () => {
  const own = 'https://build.example';
  for (const [from, named] of [
    [BUILD, 'the page where you build your site'],
    [SANDBOX, 'the page where you build your site'],
    [own, own],
  ]) {
    const tab = open({
      answers: { 'GET state': SIGNED_OUT },
      opener: { postMessage() {} },
      addresses: `${BUILT_IN} ${own}`,
    });
    await start(tab.window);
    await tab.hand(handOver(null, 'one'), from);
    assert.ok(isWaiting(tab).startsWith(`New pages from ${named} are here.`), isWaiting(tab));
  }
});

test('a key made in another tab lets the first go on', async () => {
  for (const event of ['focus', 'visibilitychange']) {
    const { tab, at } = await site({ hasKey: false });
    await tab.hand(handOver(null, 'one'));
    await tab.fire(event);
    assert.equal(tab.log.filter((it) => it === 'show waiting').length, 1, 'nothing moved');
    tab.window.document.visibilityState = 'hidden';
    at.hasKey = true;
    at.signedIn = true;
    await tab.fire(event);
    assert.equal(tab.state(), 'waiting', 'nobody looks');
    tab.window.document.visibilityState = 'visible';
    await tab.fire(event);
    assert.equal(tab.state(), 'changes');
    await submit(tab);
    assert.equal(at.live.number, 1);
  }
});

test('a key made in another browser is asked for, and the pages are still there', async () => {
  const { tab, at } = await site({ hasKey: false });
  await tab.hand(handOver(null, 'one'));
  at.hasKey = true;
  await tab.fire('focus');
  assert.equal(tab.state(), 'enter');
  assert.match(isWaiting(tab), /are here\. Open your site to see what changes\.$/);
  const { log } = tab;
  const before = log.length;
  await tab.fire('focus');
  assert.deepEqual(log.slice(before), ['GET state'], 'what is typed stays');
  await submit(tab);
  assert.equal(tab.state(), 'changes');
});

test('whoever looks for a way in goes on once another tab has it', async () => {
  for (const [first, press, state] of [
    [NO_KEY, 'lostLink', 'lostLink'],
    [SIGNED_OUT, 'lost', 'lost'],
    [SIGNED_OUT, null, 'enter'],
  ]) {
    const tab = open({ answers: { 'GET state': first, 'GET versions': NOTHING_ONLINE } });
    await start(tab.window);
    if (press) await tab.press(press);
    for (const nothingNew of [first, undefined, [500, {}]]) {
      tab.answers['GET state'] = nothingNew;
      const link = tab.find('#link');
      await tab.fire('focus');
      assert.equal(tab.state(), state);
      assert.equal(tab.find('#link'), link, 'the link that is copied stays');
    }
    tab.answers['GET state'] = SIGNED_IN;
    await tab.fire('focus');
    assert.equal(tab.state(), 'open');
    const asked = names(tab).length;
    await tab.fire('focus');
    assert.equal(names(tab).length, asked, 'there is nothing to wait for');
  }
});

test('whoever is signed in and wants a new key can copy what it takes', async () => {
  const wrong = { 'POST code': [401, { error: 'wrong' }] };
  for (const first of [SIGNED_IN, undefined]) {
    const tab = open({
      hash: `#${OTHER_CODE}`,
      answers: { ...wrong, 'GET state': first, 'GET versions': NOTHING_ONLINE },
    });
    await start(tab.window);
    assert.equal(tab.state(), 'refused');
    await tab.press('lost');
    const link = tab.find('#link');
    tab.answers['GET state'] = SIGNED_IN;
    for (const event of ['focus', 'visibilitychange']) {
      await tab.fire(event);
      assert.equal(tab.state(), 'lost');
      assert.equal(tab.find('#link'), link, 'what is copied stays');
    }

    // That session ends, and there is a new one.
    tab.answers['GET state'] = SIGNED_OUT;
    await tab.fire('focus');
    assert.equal(tab.state(), 'lost');
    tab.answers['GET state'] = SIGNED_IN;
    await tab.fire('focus');
    assert.equal(tab.state(), 'open');
  }
});

test('whoever found the key is asked for it only when signed out', async () => {
  for (const [now, state] of [
    [SIGNED_IN, 'open'],
    [SIGNED_OUT, 'enter'],
  ]) {
    const tab = open({
      hash: `#${OTHER_CODE}`,
      answers: {
        'POST code': [401, { error: 'wrong' }],
        'GET state': now,
        'GET versions': NOTHING_ONLINE,
      },
    });
    await start(tab.window);
    await tab.press('lost');
    await tab.press('open');
    assert.equal(tab.state(), state);
  }
});

test('the first look at the page finds a sign-in in another tab', async () => {
  for (const [hash, state] of [
    [`#${OTHER_CODE}`, 'lost'],
    ['', 'enter'],
  ]) {
    const tab = open({
      hash,
      answers: {
        'POST code': [401, { error: 'wrong' }],
        'GET state': SIGNED_OUT,
        'GET versions': NOTHING_ONLINE,
      },
    });
    await start(tab.window);
    if (hash) await tab.press('lost');
    assert.equal(tab.state(), state);
    tab.answers['GET state'] = SIGNED_IN;
    await tab.fire('focus');
    assert.equal(tab.state(), 'open');
  }
});

test('what the site said long ago does not make a session new', async () => {
  const tab = open({
    answers: { 'POST code': [401, { error: 'wrong' }], 'GET state': SIGNED_OUT },
  });
  await start(tab.window);
  await tab.bring(`#${OTHER_CODE}`);
  tab.answers['GET state'] = undefined;
  await tab.press('lost');
  tab.answers['GET state'] = SIGNED_IN;
  await tab.fire('focus');
  assert.equal(tab.state(), 'lost');
});

test('whoever was signed out goes on after a sign-in elsewhere', async () => {
  for (const [method, status] of [
    ['DELETE session', 204],
    ['POST undo', 401],
    ['GET versions', 401],
  ]) {
    const undo = { live: { number: 2, files: [], published_at: DATE } };
    undo.undo_to = { number: 1, published_at: OLD };
    const tab = open({ answers: { 'GET state': SIGNED_IN, 'GET versions': [200, undo] } });
    if (method === 'GET versions') tab.answers[method] = [status];
    await start(tab.window);
    tab.answers[method] = [status];
    if (method === 'DELETE session') await tab.press('leave');
    if (method === 'POST undo') {
      await tab.press('undo');
      await submit(tab);
    }
    assert.equal(tab.state(), 'enter', method);
    tab.answers['GET versions'] = [200, undo];
    await tab.fire('focus');
    assert.equal(tab.state(), 'open', method);
  }
});

test('looking for a key does not take the page from a sign-in', async () => {
  const session = later();
  const tab = open({
    answers: { 'GET state': SIGNED_OUT, 'POST session': session.answer },
  });
  await start(tab.window);
  const state = later();
  tab.answers['GET state'] = state.answer;
  const looks = tab.fire('focus');
  const sent = submit(tab);
  state.come(SIGNED_IN);
  await looks;
  assert.equal(tab.state(), 'enter');
  const asked = names(tab).length;
  await tab.fire('focus');
  assert.equal(names(tab).length, asked, 'nor while it is on its way');
  session.come([401, { error: 'wrong' }]);
  await sent;
  assert.equal(says(tab), 'That is not the key of this site.');
});

test('new pages are shown, published, and gone from the tab', async () => {
  const { tab, at } = await site({ live: ['one', 'two', 'three'] });
  assert.equal(tab.state(), 'open');
  await tab.hand(handOver(3, 'one', 'new'));
  assert.equal(tab.state(), 'changes');
  assert.match(tab.find('[data-from]').textContent, /^New pages from the page where you build your site$/);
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
  assert.ok(!tab.kept.has('impresspress-site:has-pages'));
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
  // The button is at this site, which is named: another page has the same title.
  const next = tab.find('[data-next]').textContent;
  assert.ok(next.includes(`"Change this site" below, here at ${tab.window.location.host}.`), next);
  // Another address of the workspace can open, where the owner's pages are not.
  assert.match(next, /shows the newer pages, and asks before it replaces anything\. Say yes/);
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

test('the sandbox hears which pages went online, as what and when', async () => {
  const { tab, at } = await site({ live: ['one'] });
  const { round } = at.said[0][1];
  await tab.hand({ ...handOver(3, 'two'), round });
  await submit(tab);
  const message = {
    type: 'impresspress-site:published',
    protocol: 1,
    round,
    version: 4,
    published_at: DATE,
  };
  assert.deepEqual(at.said.at(-1), [SANDBOX, message]);
  // Nobody may have heard it, so it is said again before new pages are asked for.
  const again = await site({ live: ['two'], number: 4, kept: tab.kept });
  const [first, second] = again.at.said;
  assert.deepEqual(first, [SANDBOX, message]);
  assert.equal(second[1].type, 'impresspress-site:ready');
  // Not to one that the site does not know any more.
  const gone = await site({ live: ['two'], kept: tab.kept, addresses: 'https://build.example' });
  assert.ok(gone.at.said.every(([address]) => address === 'https://build.example'));
  assert.deepEqual(published(gone.at), []);
});

test('the sandbox hears it again while this tab is open', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand(handOver(3, 'two'));
  t.mock.timers.tick(60_000);
  tab.fire('visibilitychange');
  assert.deepEqual(published(at), [], 'not before');
  await submit(tab);
  assert.deepEqual(published(at), [4]);
  t.mock.timers.tick(5000);
  assert.deepEqual(published(at), [4, 4]);
  tab.fire('visibilitychange');
  assert.deepEqual(published(at), [4, 4, 4]);
});

test('the same number with another date is another version', async () => {
  const { tab, at } = await site({ live: ['one'] });
  await tab.hand({ ...handOver(3, 'two'), published_at: '2026-12-29T14:05:00Z' });
  assert.equal(tab.state(), 'changes');
  assert.equal(publishButton(tab).disabled, true, 'not without the tick');
  await submit(tab);
  assert.equal(at.live.number, 3);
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

test('a site built at the second address goes on at the first, and each hears its own', async () => {
  const { tab, at } = await site({ live: ['one'], addresses: BUILT_IN });
  const asked = new Set(at.said.map(([address]) => address));
  assert.deepEqual([...asked], [BUILD, SANDBOX]);
  await tab.hand(handOver(3, 'two'), SANDBOX);
  await submit(tab);
  assert.equal(at.live.number, 4);
  const news = () => at.said.filter(([, { type }]) => type.endsWith(':published'));
  assert.deepEqual(news().map(([address, { version }]) => [address, version]), [[SANDBOX, 4]]);
  // Also once this tab was loaded again.
  const again = await site({ live: ['two'], number: 4, kept: tab.kept, addresses: BUILT_IN });
  const told = again.at.said.filter(([, { type }]) => type.endsWith(':published'));
  assert.deepEqual(told.map(([address, { version }]) => [address, version]), [[SANDBOX, 4]]);

  const workspace = workspaceOf(tab);
  await tab.press('change');
  assert.equal(tab.opened[0][0], `${BUILD}/b/dev/enter?to=change`);
  await workspace.asks(7, { origin: SANDBOX });
  assert.deepEqual(workspace.got, []);
  await workspace.asks(8, { origin: BUILD });
  const [[address, { base }]] = workspace.got;
  assert.deepEqual([address, base], [BUILD, 4]);

  // The change comes back without a tick, and only who handed it over hears of it.
  await tab.hand({ ...handOver(4, 'three'), published_at: DATE }, BUILD);
  assert.equal(tab.find('[data-replaces]').isGone, true);
  await submit(tab);
  assert.equal(at.live.number, 5);
  assert.deepEqual(news().slice(1).map(([to, { version }]) => [to, version]), [[BUILD, 5]]);

  // What is still at the second address started from an earlier version.
  await tab.hand({ ...handOver(4, 'four'), published_at: DATE }, SANDBOX);
  assert.equal(tab.state(), 'cannot');
  assert.equal(at.live.number, 5);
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
    assert.deepEqual(named, ['pages.js', 'outgoing.js'].includes(name) ? ["'sandboxes'"] : [], name);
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

// ---------------------------------------------------------------------------
// Change this site
// ---------------------------------------------------------------------------

/** The browser workspace, which asks the site for its pages. */
function workspaceOf(tab) {
  const got = [];
  const source = { postMessage: (message, address) => got.push([address, message]) };
  const say = (what, more, { origin = SANDBOX, ...others } = {}) =>
    tab.fire('message', {
      source,
      origin,
      data: { type: `impresspress-site:${what}`, protocol: 1, ...more },
      ...others,
    });
  return { got, say, asks: (round, more) => say('ready', { round }, more) };
}
const inText = (message) =>
  message.files.map((it) => [it.path, new TextDecoder().decode(it.bytes)]);

test('the site is opened where it can be changed', async () => {
  const { tab } = await site({ live: ['one', 'two'] });
  const workspace = workspaceOf(tab);
  tab.press('change');
  // In the press itself: a browser opens no tab after it.
  assert.deepEqual(tab.opened, [[`${SANDBOX}/b/dev/enter?to=change`, 'impresspress-build']]);
  // By this name the workspace finds it again, to publish the change.
  assert.equal(tab.window.name, 'impresspress-site');
  assert.match(says(tab), /^Your site opens in another tab\./);

  await workspace.asks(7);
  const [[address, message]] = workspace.got;
  assert.equal(address, SANDBOX);
  const { type, protocol, round, base, published_at } = message;
  assert.deepEqual(
    { type, protocol, round, base, published_at },
    { type: 'impresspress-site:files', protocol: 1, round: 7, base: 3, published_at: DATE },
  );
  assert.deepEqual(inText(message), [
    ['0.html', 'one'],
    ['1.html', 'two'],
  ]);
  await workspace.say('received');
  assert.match(says(tab), /What is online stays as it is until you publish the change\.$/);
});

test('it answers only the listed address', async () => {
  const { tab } = await site({ live: ['one'], addresses: `${SANDBOX} https://second.example` });
  const workspace = workspaceOf(tab);
  await tab.press('change');
  for (const [n, origin] of [
    'https://evil.example',
    'https://sandbox.impresspress.org.evil.example',
    'http://sandbox.impresspress.org',
    'https://sandbox.impresspress.org:8443',
    'https://second.example',
    'https://bakery.example',
    'null',
  ].entries()) {
    await workspace.asks(n, { origin });
  }
  await workspace.asks(20, { source: null });
  await workspace.asks(21, { data: { type: 'impresspress-site:ready', protocol: 2, round: 21 } });
  assert.deepEqual(workspace.got, []);
  await workspace.asks(22);
  assert.equal(workspace.got.length, 1);
});

test('a round is answered once', async () => {
  const { tab } = await site({ live: ['one'] });
  const workspace = workspaceOf(tab);
  await tab.press('change');
  await Promise.all([workspace.asks(7), workspace.asks(7)]);
  await workspace.asks(7);
  assert.deepEqual(workspace.got.map(([, it]) => it.round), [7]);
  // The workspace was loaded again, and asks anew.
  await workspace.asks(8);
  assert.deepEqual(workspace.got.map(([, it]) => it.round), [7, 8]);
});

test('the files are the live ones', async () => {
  const { tab, at } = await site({ live: ['one'] });
  const workspace = workspaceOf(tab);
  // New pages wait here, which nobody published.
  await tab.hand(handOver(3, 'not online'));
  assert.equal(tab.state(), 'changes');
  await workspace.asks(7);
  assert.deepEqual(inText(workspace.got[0][1]), [['0.html', 'one']]);
  await submit(tab);
  assert.equal(at.live.number, 4);
  await workspace.asks(8);
  const [, latest] = workspace.got[1];
  assert.equal(latest.base, 4);
  assert.deepEqual(inText(latest), [['0.html', 'not online']]);
  // No message of a visitor is asked for on the way.
  assert.ok(!names(tab).some((name) => name.includes('messages') || name.includes('download')));
});

test('what this page put online since the press is what goes over', async () => {
  const publishes = async (tab) => {
    await tab.hand(handOver(3, 'two'));
    await submit(tab);
  };
  const undoes = async (tab) => {
    await tab.press('undo');
    await submit(tab);
  };
  for (const changes of [publishes, undoes]) {
    for (const isShown of [true, false]) {
      const { tab, at } = await site({ live: ['one'], undo_to: { number: 2, published_at: DATE } });
      at.gone.set(2, { back_to: 1, files: at.live.files });
      const workspace = workspaceOf(tab);
      const { 'GET versions': versions, 'POST versions': publish } = tab.answers;
      // The page may fail to hear what is online by now.
      const isDone = () => {
        if (!isShown) tab.answers['GET versions'] = [500];
      };
      tab.answers['POST versions'] = (...asked) => {
        isDone();
        return publish(...asked);
      };
      tab.answers['POST undo'] = async () => {
        isDone();
        await at.undo();
        return [201, at.live];
      };
      await tab.press('change');
      await changes(tab);
      assert.equal(at.live.number, 4);
      tab.answers['GET versions'] = versions;
      await workspace.asks(7);
      assert.equal(workspace.got[0][1].base, 4, `${changes.name} ${isShown}`);
    }
  }
});

test('what another device put online since the press is what goes over', async () => {
  const { tab, at } = await site({ live: ['one'], undo_to: { number: 2, published_at: DATE } });
  const workspace = workspaceOf(tab);
  await tab.press('change');
  await at.publish('one');
  await tab.press('undo');
  await tab.press('open');
  await workspace.asks(7);
  assert.equal(workspace.got[0][1].base, 4);
});

test('the files of the press go over while nothing else is online', async () => {
  const { tab } = await site({ live: ['one'], undo_to: { number: 2, published_at: DATE } });
  const workspace = workspaceOf(tab);
  await tab.press('change');
  await tab.press('undo');
  await tab.press('open');
  const before = names(tab).length;
  await workspace.asks(7);
  assert.equal(workspace.got.length, 1);
  assert.equal(names(tab).length, before, 'they were read at the press');
});

test('a tab that was loaded again still answers', async () => {
  const { tab } = await site({ live: ['one'] });
  const workspace = workspaceOf(tab);
  await workspace.asks(7);
  assert.equal(workspace.got.length, 1);
  assert.equal(says(tab), '', 'nobody pressed anything here');
});

test('with nothing online there is nothing to change', async () => {
  const { tab } = await site();
  assert.equal(tab.find('[data-do=change]').isGone, true);
});

test('pages that are older than what is online lead to a change of that', async () => {
  const { tab } = await site({ live: ['one'] });
  await tab.hand(handOver(2, 'two'));
  assert.equal(tab.state(), 'cannot');
  assert.equal(tab.find('[data-do=drop]').className, 'quiet');
  const pressed = tab.press('change');
  assert.equal(tab.opened.length, 1);
  await pressed;
  assert.equal(tab.state(), 'open');
  assert.match(says(tab), /^Your site opens in another tab\./);
});

test('pages that break a rule have no such way', async () => {
  const { tab } = await site({ live: ['one'] });
  const check = tab.answers['POST check'];
  tab.answers['POST check'] = async (...asked) => {
    const [status, body] = await check(...asked);
    return [status, { ...body, refused: ['a.js is not one of those.'] }];
  };
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'cannot');
  assert.equal(tab.find('[data-do=change]').isGone, true);
});

test('a tab that the browser does not open is said, and the pages stay', async () => {
  const { tab } = await site({ live: ['one'], hasPopUps: false });
  await tab.press('change');
  assert.match(says(tab), /Allow pop-up windows for this page and press again\.$/);
  await tab.hand(handOver(2, 'two'));
  await tab.press('change');
  assert.equal(tab.state(), 'cannot');
  assert.match(says(tab), /Allow pop-up windows/);
});

test('a site that is too large for a browser opens none', async () => {
  const { tab } = await site({ live: Array.from({ length: 101 }, (_, n) => `${n}`) });
  await tab.press('change');
  assert.deepEqual(tab.opened, []);
  assert.match(
    says(tab),
    /^Your site is too large to change in a browser: it has 101 files, and there is room for at most 100 files with 10 MB together, and for 512 KB in one of them\. Press "Download the site"/,
  );
  const large = await site({ live: ['x'.repeat(512 * 1024 + 1)] });
  await large.tab.press('change');
  assert.deepEqual(large.tab.opened, []);
});

test('whoever is signed out meanwhile signs in, and the next question is answered', async () => {
  const { tab, at } = await site({ live: ['one'] });
  const workspace = workspaceOf(tab);
  at.signedIn = false;
  await tab.press('change');
  await workspace.asks(7);
  assert.equal(tab.state(), 'enter');
  assert.match(says(tab), /^You were signed out\./);
  const before = names(tab).length;
  await workspace.asks(7);
  assert.deepEqual(workspace.got, []);
  assert.equal(names(tab).length, before, 'nothing is asked of the site until then');
  await submit(tab);
  await workspace.asks(7);
  assert.equal(workspace.got.length, 1);
});

test('a site that cannot be read is said, and the next press reads it', async () => {
  const { tab } = await site({ live: ['one'] });
  const workspace = workspaceOf(tab);
  const files = tab.answers['GET files'];
  for (const nothing of [undefined, () => [404, { error: 'not_found' }]]) {
    tab.answers['GET files'] = nothing;
    await tab.press('change');
    await workspace.asks(nothing ? 7 : 6);
    assert.deepEqual(workspace.got, []);
    assert.match(says(tab), /^Your site could not be read/);
  }
  tab.answers['GET files'] = files;
  await tab.press('change');
  await workspace.asks(8);
  assert.equal(workspace.got.length, 1);
});

// ---------------------------------------------------------------------------
// The site as a zip
// ---------------------------------------------------------------------------

const HERE = 'https://bakery.example';
const YEAR = 365 * 24 * 60 * 60 * 1000;

/** A site as [`site`], which also takes messages in. */
async function siteForZips(more = {}) {
  const { tab, at } = await site(more);
  // As the contact block does it.
  at.messages = new Map();
  tab.answers['POST messages'] = ({ messages }) => {
    if (!at.signedIn) return [401, { error: 'signed_out' }];
    assert.ok(messages.length >= 1 && messages.length <= 100, `${messages.length}`);
    const wrong = messages.flatMap((it, index) => {
      const fields = [];
      if (!it.email.includes('@')) fields.push('email');
      const time = Date.parse(it.created_at);
      if (!(time <= Date.now())) fields.push('created_at');
      return fields.length > 0 ? [{ index, fields }] : [];
    });
    if (wrong.length > 0) return [400, { error: 'wrong_messages', wrong }];
    const before = at.messages.size;
    for (const it of messages) at.messages.set(`${it.message} ${it.created_at}`, it);
    const stored = at.messages.size - before;
    return [200, { stored, known: messages.length - stored }];
  };
  return { tab, at };
}

/** `count` messages, the newest first. */
const written = (count, more = {}) =>
  Array.from({ length: count }, (_, n) => ({
    name: 'Ann',
    email: 'ann@example.test',
    message: `text ${n}`,
    created_at: new Date(Date.parse(DATE) - n * 1000).toISOString(),
    ...more,
  }));

/** The zip of a site with pages that have these `contents`. */
function zipOf(
  contents,
  { address = 'https://old.example', version = 9, published_at = DATE, messages } = {},
) {
  const pages = messages ? 'site/' : '';
  const about = { format: 1, pages, readme: true, address, version, published_at };
  const entries = contents.map((content, n) => ({
    name: `${pages}${n}.html`,
    content,
  }));
  if (messages)
    entries.push({
      name: 'messages.json',
      content: JSON.stringify({ messages }),
    });
  entries.push({
    name: 'impresspress-site.json',
    content: JSON.stringify(about),
  });
  return new File([pack(entries)], 'my <b>site.zip');
}

/** Choose the zip `file`, from the page "Your site". */
async function choose(tab, file) {
  await tab.press('zip');
  assert.equal(tab.state(), 'zip');
  const field = tab.find('#zip');
  field.files = [file];
  field.value = file.name;
  await field.fire('change');
  return field;
}

const NAME = '\u2068my <b>site.zip\u2069';
const REPLACES = 'These pages did not start from what is online now.';

test('the zip is made when it is asked for, and without messages at first', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  await tab.press('download');
  assert.equal(tab.state(), 'download');
  assert.ok(!names(tab).some((name) => name.includes('download')));
  assert.equal(tab.find('#with-messages').checked, false);
  const zip = new Blob([new Uint8Array(3000)]);
  tab.answers['POST download'] = [200, zip];

  await submit(tab);
  const link = tab.find('[data-zip]');
  const first = link.href;
  assert.match(first, /^blob:/);
  assert.match(link.download, /^bakery\.example-\d{4}-\d\d-\d\d\.zip$/);
  assert.deepEqual([link.hidden, link.isPressed], [false, true]);
  assert.match(says(tab), /^The zip is ready \(3 KB\)\. If your browser did not save it, press/);

  tab.find('#with-messages').checked = true;
  await submit(tab);
  const asked = tab.sent.filter((it) => it.name.includes('download'));
  assert.deepEqual(
    asked.map((it) => [it.name, it.body]),
    [
      ['POST download', { messages: false }],
      ['POST download', { messages: true }],
    ],
  );
  assert.match(link.download, /-with-messages\.zip$/);
  await assert.rejects(fetch(first), 'the one before is forgotten');
  await fetch(link.href);

  // It can hold messages, and is gone with the session.
  await tab.press('open');
  tab.answers['DELETE session'] = [204];
  await tab.press('leave');
  await assert.rejects(fetch(link.href));
});

test('the zip is named after the day it is here', async (t) => {
  const { TZ } = process.env;
  t.after(() => (TZ === undefined ? delete process.env.TZ : (process.env.TZ = TZ)));
  t.mock.timers.enable({
    apis: ['Date'],
    now: Date.parse('2026-12-30T23:30:00Z'),
  });
  process.env.TZ = 'Europe/Amsterdam';
  const { tab } = await siteForZips({ live: ['one'] });
  tab.answers['POST download'] = [200, new Blob(['zip'])];
  await tab.press('download');
  await submit(tab);
  assert.equal(tab.find('[data-zip]').download, 'bakery.example-2026-12-31.zip');
});

test('a zip that is not made says why', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  await tab.press('download');
  for (const [answer, why] of [
    [undefined, /did not answer/],
    [[500, { error: 'internal' }], /did not answer/],
    [
      [503, { error: 'unreadable', path: 'a.png' }],
      /\u2068a\.png\u2069 could not be read .* publish your pages again/,
    ],
  ]) {
    tab.answers['POST download'] = answer;
    await submit(tab);
    assert.equal(tab.state(), 'download');
    assert.match(says(tab), why);
    assert.equal(tab.find('[data-zip]').href, undefined);
  }
  // Nothing is online any more: the page shows what is.
  tab.answers['POST download'] = [404, { error: 'nothing_online' }];
  await submit(tab);
  assert.equal(tab.state(), 'open');
  await tab.press('download');
  tab.answers['POST download'] = [401, { error: 'signed_out' }];
  at.signedIn = false;
  await submit(tab);
  assert.equal(tab.state(), 'enter');
  assert.match(says(tab), /You were signed out/);
});

test('a site without pages has nothing to download', async () => {
  const { tab } = await siteForZips();
  assert.equal(tab.find('[data-do=download]').isGone, true);
});

test('the pages of a zip go the way of all new pages', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  const field = await choose(tab, zipOf(['two', 'three']));
  assert.equal(field.value, '', 'the same zip can be chosen again');
  assert.equal(tab.state(), 'changes');
  assert.equal(tab.find('[data-from]').textContent, `Pages from the zip ${NAME}`);
  assert.equal(count(tab, 'changed'), 1);
  assert.equal(publishButton(tab).disabled, true, 'it is of another site');
  assert.ok(!names(tab).some((name) => name.startsWith('PUT')));
  tab.find('#replaces').checked = true;
  tab.find('#replaces').fire('change');
  await submit(tab);
  assert.equal(tab.state(), 'open');
  assert.equal(says(tab), 'Published. This is version 4.');
  assert.deepEqual(at.live.files, await named('two', 'three'));
  assert.deepEqual(published(at), [], 'no sandbox made these');

  await choose(tab, zipOf(['two', 'three']));
  assert.equal(tab.state(), 'open');
  assert.match(says(tab), /these pages are already online/);
});

test('its version counts only when the zip is of this site', async () => {
  for (const [from, state, isReplacing] of [
    [{ address: HERE, version: 3 }, 'changes', false],
    [{ address: HERE, version: 2 }, 'changes', true],
    // The site was put back from an older copy, and went on from there.
    [{ address: HERE, version: 7 }, 'changes', true],
    [{ address: HERE, version: 3, published_at: OLD }, 'changes', true],
    [{ address: HERE, version: 3, published_at: null }, 'changes', true],
    [{ address: 'https://old.example', version: 3 }, 'changes', true],
    [{ address: 'https://old.example', version: 2 }, 'changes', true],
    [{ address: `${HERE}.example`, version: 3 }, 'changes', true],
    [{ address: null, version: 3 }, 'changes', true],
    [{ address: HERE, version: '3' }, 'changes', true],
  ]) {
    const { tab } = await siteForZips({ live: ['one'] });
    await choose(tab, zipOf(['two'], from));
    assert.equal(tab.state(), state, JSON.stringify(from));
    assert.equal(publishButton(tab).disabled, isReplacing, JSON.stringify(from));
  }
});

test('an older zip of this site says what it replaces', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  const old = { address: HERE, version: 1, published_at: OLD };
  const file = () => zipOf(['two'], old);
  await choose(tab, file());
  assert.match(
    tab.find('[data-start]').textContent,
    sentence`^This zip holds version 1 of ${OLD}\. Version 3 of ${DATE} is online\. Publishing the zip replaces everything that was published since version 1\. "Undo" brings it back\.$`,
  );
  const agree = () => {
    tab.find('#replaces').checked = true;
    tab.find('#replaces').fire('change');
  };
  agree();
  // Somebody publishes meanwhile, and the tick was not for that.
  await at.publish('somebody');
  await submit(tab);
  assert.equal(at.live.number, 4);
  assert.equal(tab.state(), 'changes');
  assert.match(says(tab), /was changed in the meantime/);
  assert.match(tab.find('[data-start]').textContent, /Version 4 of/);
  assert.equal(publishButton(tab).disabled, true);
  agree();
  await submit(tab);
  assert.equal(says(tab), 'Published. This is version 5.');
  assert.deepEqual(at.live.files, await named('two'));
});

test('a change meanwhile is said of a zip of what was online too', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['two'], { address: HERE, version: 3 }));
  await at.publish('somebody');
  await submit(tab);
  assert.match(says(tab), /was changed in the meantime/);
  assert.match(tab.find('[data-start]').textContent, /^This zip holds version 3 of/);
  assert.equal(publishButton(tab).disabled, true);
});

test('pages from the sandbox wait while a zip is looked at', async () => {
  for (const isBefore of [true, false]) {
    for (const isPublished of [true, false]) {
      const { tab, at } = await siteForZips({ live: ['one'] });
      const zip = zipOf(['two'], { address: HERE, version: 3, messages: written(1) });
      if (isBefore) {
        await tab.press('zip');
        await tab.hand(handOver(null, 'three'));
        tab.find('#zip').files = [zip];
        await tab.find('#zip').fire('change');
      } else {
        await choose(tab, zip);
        await tab.hand(handOver(null, 'three'));
        assert.match(says(tab), /^New pages came .* You see them after these\.$/);
        assert.equal(publishButton(tab).disabled, false);
      }
      assert.match(tab.find('[data-from]').textContent, /^Pages from the zip/);
      assert.equal(tab.kept.size, 1, 'loading the page again asks for them');
      await (isPublished ? submit(tab) : tab.press('drop'));
      assert.equal(tab.state(), 'bring', 'the messages belong to the zip');
      await tab.press('leaveOut');
      assert.equal(tab.state(), 'changes');
      assert.match(tab.find('[data-from]').textContent, /^New pages from the page where you build your site/);
      assert.equal(tab.kept.size, 1);
      assert.deepEqual(at.live.files, await named(isPublished ? 'two' : 'one'));
      await tab.press('drop');
      assert.equal(tab.state(), 'open');
      assert.equal(tab.kept.size, 0);
    }
  }
});

test('names in the lists hide nothing', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  const entries = [{ name: '\u202elmth.a.html', content: 'x' }];
  await choose(tab, new File([pack(entries)], 'a.zip'));
  const [item] = tab.find('[data-list=added]').querySelector('ul').children;
  assert.equal(item.textContent, '\u2068\ufffdlmth.a.html\u2069');
});

test('a zip does not go on from what this tab published', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['two'], { address: HERE, version: 3 }));
  await submit(tab);
  assert.equal(says(tab), 'Published. This is version 4.');
  await choose(tab, zipOf(['three'], { address: HERE, version: 3 }));
  assert.equal(publishButton(tab).disabled, true);
  assert.match(tab.find('[data-start]').textContent, /^This zip holds version 3 of/);
});

test('pages do not go on from what an older zip replaced', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['two'], { address: HERE, version: 1, published_at: OLD }));
  tab.find('#replaces').checked = true;
  tab.find('#replaces').fire('change');
  await submit(tab);
  assert.equal(at.live.number, 4);
  await tab.hand(handOver(4, 'three'));
  await submit(tab);
  assert.equal(at.live.number, 5);
  // Version 3 was replaced without being looked at by whoever made these.
  await tab.hand(handOver(3, 'four'));
  assert.equal(tab.state(), 'cannot');
  assert.deepEqual(at.live.files, await named('three'));
});

test('a zip that is not opened says why, and another can be chosen', async (t) => {
  const { tab } = await siteForZips({ live: ['one'] });
  for (const [file, why] of [
    [new File(['<h1>'], 'index.html'), 'This is not a zip file that can be opened here.'],
    [
      new File([pack([{ name: '../\u202ea.html' }])], 'a.zip'),
      'A file in this zip has a name that cannot be used. Rename it, and pack the files ' +
        'again: \u2068../\ufffda.html\u2069',
    ],
  ]) {
    const field = await choose(tab, file);
    assert.equal(tab.state(), 'zip');
    assert.equal(says(tab), why);
    assert.equal(field.disabled, false);
    assert.equal(field.isFocused, true);
    await tab.press('open');
  }
  // Nothing was chosen after all.
  await tab.press('zip');
  tab.find('#zip').files = [];
  await tab.find('#zip').fire('change');
  assert.equal(says(tab), '');

  await tab.press('open');
  const { DecompressionStream } = globalThis;
  t.after(() => (globalThis.DecompressionStream = DecompressionStream));
  delete globalThis.DecompressionStream;
  await tab.press('zip');
  assert.equal(tab.find('[data-choose]').isGone, true);
  assert.match(says(tab), /^This browser is too old to open a zip\. Update it, or open this page/);
  await tab.press('open');
  assert.equal(tab.state(), 'open', 'and everything else works');
});

/** What the page says of a start page, when it says something. */
const saysOfStart = (tab) => {
  const { hidden, textContent } = tab.find('#no-start');
  return hidden === false ? textContent : null;
};
const NO_START =
  'These pages have no start page (index.html), so the address of your site will show nothing.';

test('pages without a start page say so, and can go online', async () => {
  const packAt = (folder) =>
    `${NO_START} There is one in the folder ${folder}, but it has to be outside of any folder: ` +
    'move everything out of that folder, next to the other files, and pack them all again.';
  for (const [paths, said] of [
    [['index.html', 'a/index.html'], null],
    // The site looks for this name alone, as it is written here.
    [['index.htm', 'home.html'], NO_START],
    [['Index.html', 'a.html'], `${NO_START} \u2068Index.html\u2069 has to be written index.html.`],
    [['photo.png'], NO_START],
    [['my/index.html', 'my/en/index.html', 'photo.png'], packAt('\u2068my\u2069')],
    [['en/index.html', 'styles.css', 'images/a.png'], packAt('\u2068en\u2069')],
    [['a/my/index.html', 'a/my/b.html'], packAt('\u2068a/my\u2069')],
    [['a/my/index.html', 'a/photo.png'], packAt('\u2068a/my\u2069')],
    // Moved there, the pages are still in a folder with something beside it.
    [['a/my/index.html', 'photo.png'], NO_START],
    [['a/b/my/index.html', 'a/b/photo.png'], NO_START],
    // Something would take the place of another.
    [['my/index.html', 'my/photo.png', 'Photo.png'], NO_START],
    [['my/index.html', 'my/images/a.png', 'images/b.png'], NO_START],
    [['my/index.html', 'my/my/a.png', 'photo.png'], NO_START],
    [['\u202em/index.html', 'photo.png'], packAt('\u2068\ufffdm\u2069')],
    // These are pages beside a folder, and not a folder around the pages.
    [['home.html', 'en/index.html'], NO_START],
    [['en/index.html', 'de/index.html'], NO_START],
    [['my/index.html', 'my-other/a.html'], NO_START],
  ]) {
    const { tab, at } = await siteForZips();
    const entries = paths.map((name) => ({ name, content: name }));
    await choose(tab, new File([pack(entries)], 'a.zip'));
    assert.equal(tab.state(), 'changes');
    assert.equal(saysOfStart(tab), said, paths.join());
    assert.equal(publishButton(tab).disabled, false);
    await submit(tab);
    assert.equal(at.live.number, 1);
  }
});

test('pages of the sandbox without a start page say so without a word of packing', async () => {
  const { tab } = await site();
  const files = (...paths) => paths.map((path) => ({ path, bytes: bytes(path) }));
  await tab.hand({ ...handOver(null), files: files('my/index.html', 'photo.png') });
  assert.equal(saysOfStart(tab), NO_START);
  await tab.press('drop');
  await tab.hand({ ...handOver(null), files: files('INDEX.HTML') });
  assert.equal(
    saysOfStart(tab),
    `${NO_START} \u2068INDEX.HTML\u2069 has to be written index.html.`,
  );
  await tab.press('drop');
  await tab.hand({ ...handOver(null), files: files('index.html') });
  assert.equal(saysOfStart(tab), null);
});

test('the same pages do not come twice while a zip is looked at', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['two'], { address: HERE, version: 3 }));
  await tab.hand(handOver(3, 'three'));
  assert.match(says(tab), /^New pages came /);
  tab.answers['POST versions'] = [500, {}];
  await submit(tab);
  const why = says(tab);
  assert.doesNotMatch(why, /^New pages came /);
  await tab.hand(handOver(3, 'three'));
  assert.equal(says(tab), why);
  await tab.hand(handOver(3, 'four'));
  assert.match(says(tab), /^New pages came /);
});

test('a new sentence that stays in sight is read from its start', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['two'], { address: HERE, version: 3 }));
  const place = tab.find('#says');
  place.dataset.stays = 'yes';
  place.scrollTop = 50;
  await tab.hand(handOver(3, 'three'));
  assert.match(says(tab), /^New pages came /);
  assert.equal(place.scrollTop, 0);
});

test('pages that come while a zip is chosen are announced there', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  await tab.press('zip');
  await tab.hand(handOver(3, 'two'));
  assert.equal(tab.state(), 'zip');
  assert.match(isWaiting(tab), /^New pages from the page where you build your site/);
  await tab.press('open');
  assert.equal(tab.state(), 'changes');
});

test('the messages of a zip are asked about after its pages', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  const messages = written(201);
  await choose(tab, zipOf(['two'], { address: HERE, version: 3, messages }));
  assert.equal(tab.find('[data-more]').hidden, false);
  assert.match(tab.find('[data-more]').textContent, /^This zip also holds 201 messages\. After this you are asked about them\.$/);
  await submit(tab);
  assert.equal(tab.state(), 'bring');
  assert.equal(says(tab), 'Published. This is version 4.');
  assert.equal(tab.find('[data-held]').textContent, 'This zip also holds 201 messages.');
  assert.equal(at.messages.size, 0, 'nothing comes in by itself');
  await submit(tab);
  assert.equal(tab.state(), 'open');
  assert.equal(says(tab), '201 messages came in.');
  assert.deepEqual([...at.messages.values()], messages);
  assert.equal(names(tab).filter((name) => name === 'POST messages').length, 3);

  // The same zip again: its pages are online, and its messages are here.
  await choose(tab, zipOf(['two'], { messages }));
  assert.equal(tab.state(), 'bring');
  await submit(tab);
  assert.equal(says(tab), '0 messages came in. 201 were here already.');

  await choose(tab, zipOf(['two'], { messages: written(1) }));
  assert.equal(tab.find('[data-held]').textContent, 'This zip also holds 1 message.');
  await tab.press('leaveOut');
  assert.equal(tab.state(), 'open');
  assert.equal(at.messages.size, 201);

  await choose(tab, zipOf(['three'], { address: HERE, version: 4, messages: written(1) }));
  assert.equal(
    tab.find('[data-more]').textContent,
    'This zip also holds 1 message. After this you are asked about it.'
  );
});

test('the messages can come in without the pages', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['two'], { messages: written(1) }));
  await tab.press('drop');
  assert.equal(tab.state(), 'bring');
  await submit(tab);
  assert.equal(says(tab), '1 message came in.');
  assert.deepEqual(at.live.files, await named('one'));
});

test('messages that stop half-way go on with the same button', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['one'], { messages: written(350) }));
  const takes = tab.answers['POST messages'];
  let round = 0;
  // The third hundred comes in, and the site's answer does not.
  tab.answers['POST messages'] = (body) => {
    round += 1;
    const answer = takes(body);
    return round === 3 ? undefined : answer;
  };
  await submit(tab);
  assert.equal(tab.state(), 'bring');
  assert.match(says(tab), /^200 messages came in\. 150 are left\. The site did not answer\./);
  assert.match(says(tab), /press the button again: it goes on/);

  // Signed out in between, they wait for the key.
  at.signedIn = false;
  await submit(tab);
  assert.equal(tab.state(), 'enter');
  await submit(tab);
  assert.equal(tab.state(), 'bring');
  await submit(tab);
  assert.equal(says(tab), '250 messages came in. 100 were here already.');
  assert.equal(at.messages.size, 350);
});

test('messages that the site does not take are left out, and are said to be', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  const messages = written(250);
  messages[0] = { ...messages[0], email: 'nobody' };
  messages[1] = { ...messages[1], created_at: 'yesterday' };
  messages[120] = { ...messages[120], message: 'long '.repeat(10_000) };
  for (let n = 130; n < 250; n += 1) messages[n] = { ...messages[n], email: '' };
  await choose(tab, zipOf(['one'], { messages }));
  await submit(tab);
  assert.equal(tab.state(), 'open');
  assert.equal(
    says(tab),
    '127 messages came in. 123 were left out, because the contact form does not take such messages.',
  );
  assert.equal(at.messages.size, 127);
  // Each hundred is asked about twice at most.
  assert.ok(names(tab).filter((name) => name === 'POST messages').length <= 6);
});

test('messages with a time to come are left, and can come in later', async (t) => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  const later = new Date(Date.now() + YEAR).toISOString();
  const messages = [...written(2, { created_at: later }), ...written(3)];
  await choose(tab, zipOf(['one'], { messages }));
  for (const [stored, known] of [
    [3, 0],
    [3, 0],
  ]) {
    await submit(tab);
    assert.equal(tab.state(), 'bring');
    assert.equal(at.messages.size, stored + known);
    assert.match(
      says(tab),
      sentence`^3 messages came in\. 2 are left\. What is left is dated later than now, up to ${later}: perhaps the clock`,
    );
  }
  t.mock.timers.enable({ apis: ['Date'], now: Date.now() + 2 * YEAR });
  await submit(tab);
  assert.equal(says(tab), '5 messages came in.');
});

test('a message that is refused for a time in the past is left out', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  // JavaScript reads this as a time, and the site does not.
  const messages = written(2);
  messages[0].created_at = '2026-05-01';
  await choose(tab, zipOf(['one'], { messages }));
  tab.answers['POST messages'] = ({ messages }) => {
    const index = messages.findIndex((it) => it.created_at === '2026-05-01');
    if (index < 0) return [200, { stored: messages.length, known: 0 }];
    return [400, { error: 'wrong_messages', wrong: [{ index, fields: ['created_at'] }] }];
  };
  await submit(tab);
  assert.equal(tab.state(), 'open');
  assert.match(says(tab), /^1 message came in\. 1 was left out,/);
});

test('very many messages with a time to come are counted', async () => {
  const { tab } = await siteForZips({ live: ['one'] });
  const later = new Date(Date.now() + YEAR).toISOString();
  await choose(tab, zipOf(['one'], { messages: written(200_000, { created_at: later }) }));
  await submit(tab);
  assert.match(says(tab), sentence`^0 messages came in\. 200,000 are left\. .*up to ${later}: `);
});

test('a zip that takes long to open says so', async (t) => {
  const { tab } = await siteForZips({ live: ['one'] });
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { answer, come } = later();
  const file = { name: 'a.zip', size: 10, arrayBuffer: () => answer };
  const choosing = choose(tab, file);
  await settle();
  t.mock.timers.tick(30_000);
  assert.match(says(tab), /^This takes unusually long\..*choose the zip once more/);
  come(new ArrayBuffer(10));
  await choosing;
  assert.match(says(tab), /^This is not a zip file/);
});

test('a link that is opened meanwhile leaves the messages of a zip where they are', async () => {
  const { tab, at } = await siteForZips({ live: ['one'] });
  await choose(tab, zipOf(['one'], { messages: written(1) }));
  const { answer, come } = later();
  tab.answers['POST messages'] = answer;
  tab.answers['POST code'] = [409, { error: 'code_used' }];
  const sending = submit(tab);
  await settle();
  tab.bring(`#${CODE}`);
  come([500, {}]);
  await sending;
  assert.equal(tab.state(), 'refused');
  assert.match(says(tab), /1 is left/);
  await tab.press('open');
  assert.equal(tab.state(), 'bring');
  assert.equal(at.messages.size, 0);
});

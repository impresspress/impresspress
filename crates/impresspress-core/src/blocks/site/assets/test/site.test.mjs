// The page of the site's owner (`site.js`): which state it shows, what it
// sends, and that a one-time code is out of the address first. Run with
// `node --test crates/impresspress-core/src/blocks/site/assets/test/*.test.mjs`.
//
// `page.rs` has the states. A stub of one here is any element that the script
// asks it for; that they are there is what the browser test shows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { describe, start } from './load.mjs';

const CODE = `code_${'7'.repeat(32)}`;

class StubElement {
  constructor(name) {
    this.name = name;
    this.attributes = new Map();
    this.listeners = new Map();
    this.dataset = {};
    this.value = '';
    this.textContent = '';
    // As `page.rs` has it.
    this.disabled = name === 'form button[type=submit]';
    this.checked = false;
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

/** One state of the page: each element it is asked for. */
class StubState {
  constructor(name) {
    this.name = name;
    this.elements = new Map();
  }
  querySelector(selector) {
    if (selector === '#address' && !['make', 'enter', 'replace'].includes(this.name)) return null;
    if (!this.elements.has(selector)) this.elements.set(selector, new StubElement(selector));
    return this.elements.get(selector);
  }
}

/**
 * A window at `/b/site` with `hash`. `answers` are what the site says to
 * `METHOD name`, as `[status, body]`; an error is no answer.
 */
function open({ hash = '', isSecureContext = true, answers = {} } = {}) {
  const log = [];
  const shown = [];
  const sent = [];
  const listeners = new Map();
  const page = {
    replaceChildren(state) {
      shown.push(state);
      log.push(`show ${state.name}`);
    },
    querySelector: (selector) => shown.at(-1).querySelector(selector),
    querySelectorAll: () => [],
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
    navigator: {},
    history: {
      replaceState(_state, _title, address) {
        log.push(`address ${address}`);
        location.hash = '';
      },
    },
    document: {
      getElementById: (id) =>
        id === 'page'
          ? page
          : { content: { cloneNode: () => new StubState(id.replace('state-', '')) } },
    },
    addEventListener: (type, listener) => listeners.set(type, listener),
    async fetch(address, { method, body }) {
      const name = `${method} ${address.replace('/b/site/api/', '')}`;
      log.push(name);
      sent.push({ name, body: body && JSON.parse(body) });
      const answer = answers[name];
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
  return { window, log, sent, answers, state, find, bring };
}

const NO_KEY = [200, { key_set: false, signed_in: false }];
const SIGNED_OUT = [200, { key_set: true, signed_in: false }];
const SIGNED_IN = [200, { key_set: true, signed_in: true }];
const NOTHING_ONLINE = [200, { live: null }];

test('the code leaves the address first', async () => {
  const tab = open({ hash: `#${CODE}` });
  await start(tab.window);
  assert.deepEqual(tab.log, ['address /b/site', 'show make']);

  const insecure = open({ hash: `#${CODE}`, isSecureContext: false });
  await start(insecure.window);
  assert.deepEqual(insecure.log, ['address /b/site', 'show insecure']);
});

test('a link opened in a tab that shows the page is taken too', async () => {
  const tab = open({ answers: { 'GET state': SIGNED_OUT } });
  await start(tab.window);
  assert.equal(tab.state(), 'enter');
  await tab.bring(`#${CODE}`);
  assert.equal(tab.state(), 'make');
  assert.deepEqual(tab.log.slice(-2), ['address /b/site', 'show make']);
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
  const tab = open({ hash: `#${CODE}` });
  await start(tab.window);
  const button = tab.find('form button[type=submit]');
  const tick = tab.find('#saved');
  assert.equal(button.disabled, true);
  // Enter in a field sends a form too.
  await tab.find('form').fire('submit');
  assert.deepEqual(tab.sent, []);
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
  assert.deepEqual(tab.sent[0], { name: 'POST key', body: { code: CODE, key: shown.value } });
  assert.equal(tab.state(), 'open');
});

test('a key stays the same until the site has answered', async () => {
  const tab = open({ hash: `#${CODE}` });
  await start(tab.window);
  const { value } = tab.find('#new');
  await sendNewKey(tab);
  assert.equal(tab.state(), 'make');
  assert.equal(tab.find('#new').type, 'text');
  assert.match(tab.find('#says').textContent, /did not answer/);
  await tab.find('form').fire('submit');
  assert.deepEqual(
    tab.sent.map((it) => it.body.key),
    [value, value],
  );
});

test('a link that was used or is not whole says so', async () => {
  for (const [error, says] of [
    ['code_used', /already used/],
    ['wrong', /newest link/],
  ]) {
    const tab = open({ hash: `#${CODE}`, answers: { 'POST key': [409, { error }] } });
    await start(tab.window);
    await sendNewKey(tab);
    assert.equal(tab.state(), 'refused');
    assert.match(tab.find('[data-why]').textContent, says);
    assert.equal(tab.find('[data-not-set]').isGone, undefined);
  }
  const cut = open({ hash: `#${CODE.slice(0, 30)}` });
  await start(cut.window);
  assert.equal(cut.state(), 'refused');
  assert.match(cut.find('[data-why]').textContent, /whole link/);
  assert.equal(cut.find('[data-not-set]').isGone, true, 'no key was shown');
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
  tab.find('form button[type=submit]').disabled = false; // as `page.rs` has it here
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
  let answer;
  const tab = open();
  tab.window.fetch = () => new Promise((resolve) => (answer = resolve));
  const started = start(tab.window);
  await tab.bring(`#${CODE}`);
  answer({ status: 200, headers: new Headers(), json: async () => ({}) });
  await started;
  assert.equal(tab.state(), 'make');
});

test('what is online is one sentence', () => {
  assert.equal(describe(null), 'Nothing is online yet.');
  const live = { published_at: '2026-12-30T14:05:00Z', files: [{ size: 10 }] };
  assert.match(describe(live), /^Online since 3[01] December 2026.*: 1 file, 1 KB\.$/);
  live.files = [{ size: 3 * 1024 * 1024 }, { size: 512 * 1024 }];
  assert.match(describe(live), /: 2 files, 3\.5 MB\.$/);
});

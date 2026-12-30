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
  append(...children) {
    this.children = [...(this.children ?? []), ...children];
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
  open: ['messages', 'replace', 'leave'],
  messages: ['open', 'messages'],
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
    navigator: {},
    history: {
      replaceState(_state, _title, address) {
        log.push(`address ${address}`);
        location.hash = '';
      },
    },
    document: {
      createElement: (tag) => new StubElement(tag),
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
      const answer = await answers[name];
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
    assert.ok(button, `${state()} has a button for ${what}`);
    return button.disabled ? undefined : button.fire('click');
  };
  return { window, log, sent, answers, state, find, bring, press };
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

const MAY_BE_REPLACED = 'The site did not answer, so the key may already be replaced. Keep both keys.';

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
  const live = { published_at: '2026-12-30T14:05:00Z', files: [{ size: 10 }] };
  assert.match(describe(live), /^Online since 3[01] December 2026.*: 1 file, 1 KB\.$/);
  live.files = [{ size: 3 * 1024 * 1024 }, { size: 512 * 1024 }];
  assert.match(describe(live), /: 2 files, 3\.5 MB\.$/);
});

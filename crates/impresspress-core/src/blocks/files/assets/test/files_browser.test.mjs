// The share links, downloads and deletes of `files-browser.js`, run in a `node:vm` context with a
// stub of the elements it reads. The stub holds the ids and attributes the
// server renders (`pages_user::objects::render_share_modal`), whose markup the
// Rust tests pin; chrome.js, which opens the dialog, asks a confirm and copies,
// is a listener and two functions here.
//
// Run: node --test crates/impresspress-core/src/blocks/files/assets/test/*.test.mjs
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = fs.readFileSync(path.join(here, '..', 'files-browser.js'), 'utf8');

const ORIGIN = 'https://files.example.com';
const TOKEN_PATH = '/b/storage/direct/0123abcd';

/** An element: properties, attributes, listeners, and a fixed answer per selector. */
class El {
  constructor(props = {}) {
    this.dataset = {};
    this.style = {};
    this.hidden = false;
    this.disabled = false;
    this.textContent = '';
    this.value = '';
    this.attrs = {};
    this.children = [];
    this.found = {};
    this.listeners = {};
    this.focused = 0;
    this.selected = 0;
    Object.assign(this, props);
  }
  querySelector(selector) {
    if (!(selector in this.found)) throw new Error(`stub has no ${selector}`);
    return this.found[selector];
  }
  querySelectorAll() {
    return this.children;
  }
  closest(selector) {
    return this.closestTo === selector ? this : (this.ancestors || {})[selector] || null;
  }
  setAttribute(name, value) {
    this.attrs[name] = value;
    // An input's value attribute is its value until it is typed in.
    if (name === 'value') this.value = value;
  }
  getAttribute(name) {
    return name in this.attrs ? this.attrs[name] : null;
  }
  addEventListener(type, fn) {
    (this.listeners[type] = this.listeners[type] || []).push(fn);
  }
  dispatchEvent(event) {
    return Promise.all((this.listeners[event.type] || []).map((fn) => fn(event)));
  }
  append(...items) {
    this.children.push(...items);
  }
  appendChild(item) {
    this.children.push(item);
  }
  remove() {}
  contains() {
    return false;
  }
  focus() {
    this.focused += 1;
  }
  select() {
    this.selected += 1;
  }
  getBoundingClientRect() {
    return { bottom: 0, right: 0 };
  }
}

/** The page: the share dialog, the document, and what the script did to them. */
function load({ copies = true, respond } = {}) {
  const submit = new El();
  const expires = new El({ value: '168' });
  const max = new El();
  const form = new El({
    found: { 'button[type="submit"]': submit },
    reset() {
      max.value = '';
    },
  });
  const url = new El();
  const parts = {
    form,
    '[data-share-result]': new El({ hidden: true }),
    '#share-object': new El(),
    'select[name="expires"]': expires,
    'input[name="max"]': max,
    '#share-max-error': new El({ hidden: true }),
    '#share-error': new El({ hidden: true }),
    '#share-link-file': new El(),
    '#share-url': url,
  };
  const dialog = new El({ found: parts, open: false });
  const body = new El();
  const doc = new El({
    readyState: 'complete',
    body,
    getElementById: (id) =>
      ({
        'share-link': dialog,
        'files-browser-bootstrap': new El({ textContent: '{"bucket":"photos"}' }),
      })[id] || null,
    querySelector: () => null,
    querySelectorAll: () => [],
    createElement: (tag) => new El({ tag, click: () => saved.push(body.children.at(-1)) }),
  });
  const toasts = [];
  const requests = [];
  const saved = [];
  const copied = [];
  const asked = [];
  const urls = { made: [], revoked: [] };
  body.addEventListener('showToast', (e) => toasts.push(e.detail.message));
  body.addEventListener('openModal', (e) => {
    assert.equal(e.detail.id, 'share-link');
    dialog.open = true;
  });
  const window = {
    document: doc,
    location: { origin: ORIGIN },
    setTimeout: (fn) => fn(),
    impresspressCopy: async (text, { opener }) => {
      copied.push({ text, opener });
      return copies;
    },
    impresspressConfirm: async (question) => {
      asked.push(question.question);
      return false;
    },
    addEventListener() {},
    innerWidth: 1000,
  };
  const context = {
    window,
    document: doc,
    URL: {
      createObjectURL: (blob) => {
        urls.made.push(blob);
        return `blob:${urls.made.length}`;
      },
      revokeObjectURL: (url) => urls.revoked.push(url),
    },
    CustomEvent: class {
      constructor(type, init) {
        this.type = type;
        this.detail = init.detail;
      }
    },
    fetch: async (to, init) => {
      requests.push(init ? { to, body: JSON.parse(init.body) } : { to });
      return respond ? respond(requests.length) : created();
    },
    encodeURIComponent,
  };
  vm.runInNewContext(source, context);

  const click = (target) => doc.dispatchEvent({ type: 'click', target, preventDefault() {}, stopPropagation() {} });
  /** Open a file's row menu and choose `label`. */
  async function choose(key, label) {
    const trigger = new El({ closestTo: '[data-action-menu]', dataset: { bucket: 'photos', key } });
    trigger.isConnected = true;
    body.children = [];
    await click(trigger);
    const items = body.children[0].children;
    const item = items.find((i) => i.textContent === label);
    assert.ok(item, `no ${label} in ${items.map((i) => i.textContent)}`);
    await item.dispatchEvent({ type: 'click' });
    return items.map((i) => i.textContent);
  }
  return {
    parts,
    dialog,
    submit,
    max,
    url,
    form,
    toasts,
    requests,
    saved,
    copied,
    asked,
    urls,
    click,
    choose,
    create: () => form.dispatchEvent({ type: 'submit', preventDefault() {} }),
  };
}

const created = () => ({
  ok: true,
  json: async () => ({ id: 's1', direct_url: TOKEN_PATH, token: '0123abcd' }),
});
/** Let what a menu item started, which nothing awaits, run to its end. */
const settled = () => new Promise((resolve) => setTimeout(resolve, 5));
const refused = (code, message) => ({ ok: false, json: async () => ({ code, message }) });

test('a link is created once and shown, selected', async () => {
  const page = load();
  await page.choose('a.txt', 'Share');
  await page.create();

  assert.deepEqual(page.requests, [
    {
      to: '/b/cloudstorage/shares',
      body: { bucket: 'photos', key: 'a.txt', expires_in_hours: 168 },
    },
  ]);
  assert.equal(page.form.hidden, true);
  assert.equal(page.parts['[data-share-result]'].hidden, false);
  assert.equal(page.url.value, ORIGIN + TOKEN_PATH);
  assert.equal(page.parts['#share-link-file'].textContent, 'photos/a.txt');
  assert.deepEqual(page.toasts, []);

  // A second submit of the same opening makes no second link.
  await page.create();
  assert.equal(page.requests.length, 1);
  assert.equal(page.url.selected, 1);
});

test('opening the dialog for another file starts on the form again', async () => {
  const page = load();
  await page.choose('a.txt', 'Share');
  await page.create();
  await page.choose('b.txt', 'Share');
  assert.equal(page.form.hidden, false);
  assert.equal(page.submit.disabled, false);
  assert.equal(page.parts['[data-share-result]'].hidden, true);
  assert.equal(page.parts['#share-object'].textContent, 'photos/b.txt');
});

test('a refused cap is said at its field, any other refusal above the buttons', async () => {
  const answers = [
    refused('invalid_max_access_count', 'Max accesses must be a whole number'),
    refused('permission_denied', 'Not your bucket'),
    created(),
  ];
  const page = load({ respond: (n) => answers[n - 1] });
  await page.choose('a.txt', 'Share');
  page.max.value = '0';
  await page.create();
  assert.equal(page.requests[0].body.max_access_count, 0);
  assert.equal(page.parts['#share-max-error'].hidden, false);
  assert.equal(page.parts['#share-max-error'].textContent, 'Max accesses must be a whole number');
  assert.equal(page.parts['#share-error'].hidden, true);
  assert.equal(page.max.focused, 1);

  await page.create();
  assert.equal(page.parts['#share-max-error'].hidden, true);
  assert.equal(page.parts['#share-error'].textContent, 'Not your bucket');
  assert.equal(page.form.hidden, false);

  await page.create();
  assert.equal(page.form.hidden, true);
  assert.deepEqual(page.toasts, []);
});

test('an answer that arrives after the dialog closed is toasted, not shown', async () => {
  let answer;
  const page = load({ respond: () => new Promise((resolve) => (answer = resolve)) });
  await page.choose('a.txt', 'Share');
  const creating = page.create();
  page.dialog.open = false;
  await page.dialog.dispatchEvent({ type: 'close' });
  await page.choose('b.txt', 'Share');
  answer(created());
  await creating;
  assert.equal(page.parts['[data-share-result]'].hidden, true);
  assert.equal(page.parts['#share-object'].textContent, 'photos/b.txt');
  assert.equal(page.toasts.length, 1);
  assert.match(page.toasts[0], /photos\/a\.txt created/);
});

for (const [answer, respond, said] of [
  ['no answer', () => Promise.reject(new Error('offline')), /No answer from the server.*photos\/a\.txt.*Check Shares/],
  [
    'an answer that cannot be read',
    () => ({ ok: false, json: async () => JSON.parse('<html>') }),
    /No answer from the server.*photos\/a\.txt.*Check Shares/,
  ],
  ['a refusal', () => refused('permission_denied', 'Not your bucket'), /couldn't be created: Not your bucket/],
]) {
  test(`${answer} after the dialog closed is reported for what it is`, async () => {
    let settle;
    const page = load({ respond: () => new Promise((resolve) => (settle = () => resolve(respond()))) });
    await page.choose('a.txt', 'Share');
    const creating = page.create();
    page.dialog.open = false;
    await page.dialog.dispatchEvent({ type: 'close' });
    settle();
    await creating;
    assert.equal(page.toasts.length, 1);
    assert.match(page.toasts[0], said);
  });
}

test('no answer while the dialog is open says so above the buttons', async () => {
  const page = load({ respond: () => Promise.reject(new Error('offline')) });
  await page.choose('a.txt', 'Share');
  await page.create();
  assert.match(page.parts['#share-error'].textContent, /No answer from the server.*Check Shares/);
  assert.equal(page.submit.disabled, false);
  assert.deepEqual(page.toasts, []);
});

test("a share row's Copy link copies the whole URL and says so only when it did", async () => {
  const row = new El({
    closestTo: '[data-action="copy-share-link"]',
    dataset: { shareLink: TOKEN_PATH, file: 'photos/a.txt' },
  });
  for (const [copies, toasts] of [
    [true, ['Link copied']],
    [false, []],
  ]) {
    const page = load({ copies });
    await page.click(row);
    assert.deepEqual(page.copied, [{ text: ORIGIN + TOKEN_PATH, opener: row }]);
    assert.deepEqual(page.toasts, toasts);
  }
});

test('Download fetches the file and saves it under its own name', async () => {
  const blob = { bytes: 'x' };
  const page = load({ respond: () => ({ ok: true, blob: async () => blob }) });
  const labels = await page.choose('nested/a b.txt', 'Download');
  await settled();
  assert.deepEqual(labels, ['Share', 'Download', 'Delete']);
  assert.deepEqual(page.requests, [{ to: '/b/storage/api/buckets/photos/objects/nested%2Fa%20b.txt' }]);
  assert.equal(page.saved.length, 1);
  assert.equal(page.saved[0].tag, 'a');
  assert.equal(page.saved[0].download, 'a b.txt');
  assert.equal(page.saved[0].href, 'blob:1');
  assert.deepEqual(page.urls, { made: [blob], revoked: ['blob:1'] });
  assert.deepEqual(page.toasts, []);
});

for (const [what, respond, said] of [
  ['refused', () => refused('not_found', 'Object not found'), "a.txt couldn't be downloaded: Object not found"],
  [
    'refused with no reason',
    () => ({ ok: false, json: async () => JSON.parse('<html>') }),
    "a.txt couldn't be downloaded. Try again.",
  ],
  [
    'never answered',
    () => Promise.reject(new Error('offline')),
    "a.txt couldn't be downloaded. Check your connection and try again.",
  ],
]) {
  test(`a Download that is ${what} is toasted and saves nothing`, async () => {
    const page = load({ respond });
    await page.choose('nested/a.txt', 'Download');
    await settled();
    assert.deepEqual(page.toasts, [said]);
    assert.deepEqual(page.saved, []);
    assert.deepEqual(page.urls.made, []);
  });
}

test('deleting a file says its share links stop working', async () => {
  const page = load();
  await page.choose('nested/a.txt', 'Delete');
  assert.deepEqual(page.asked, [
    "Delete a.txt? Share links to it stop working. This can't be undone.",
  ]);
});

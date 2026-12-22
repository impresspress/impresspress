// The share-link half of `files-browser.js`, run in a `node:vm` context with a
// stub of the elements it reads. The stub holds the ids and attributes the
// server renders (`pages_user::objects::render_share_modal`,
// `pages_user::render_share_link`), whose markup the Rust tests pin; chrome.js,
// which opens the dialog, is a listener here that sets `open`.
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
function load({ clipboard, respond } = {}) {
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
    '#share-note': new El(),
    '#share-url': url,
  };
  const dialog = new El({ found: parts, open: false });
  const body = new El();
  const doc = new El({
    readyState: 'complete',
    body,
    getElementById: (id) => (id === 'share-link' ? dialog : null),
    querySelector: () => null,
    querySelectorAll: () => [],
    createElement: () => new El(),
  });
  const toasts = [];
  const requests = [];
  const visited = [];
  body.addEventListener('showToast', (e) => toasts.push(e.detail.message));
  body.addEventListener('openModal', (e) => {
    assert.equal(e.detail.id, 'share-link');
    dialog.open = true;
  });
  const window = {
    document: doc,
    location: { origin: ORIGIN, assign: (to) => visited.push(to) },
    addEventListener() {},
    innerWidth: 1000,
  };
  const context = {
    window,
    document: doc,
    navigator: clipboard ? { clipboard } : {},
    CustomEvent: class {
      constructor(type, init) {
        this.type = type;
        this.detail = init.detail;
      }
    },
    fetch: async (to, init) => {
      requests.push({ to, body: JSON.parse(init.body) });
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
    visited,
    click,
    choose,
    create: () => form.dispatchEvent({ type: 'submit', preventDefault() {} }),
    copy: () =>
      click(new El({ closestTo: '[data-action="copy-share-url"]', ancestors: { dialog } })),
  };
}

const created = () => ({
  ok: true,
  json: async () => ({ id: 's1', direct_url: TOKEN_PATH, token: '0123abcd' }),
});
const refused = (code, message) => ({ ok: false, json: async () => ({ code, message }) });

test('with no clipboard the link is created once and shown', async () => {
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

  // Copying is its own outcome, and leaves the link there to select.
  await page.copy();
  assert.match(page.parts['#share-note'].textContent, /couldn't be copied/);
  assert.equal(page.url.value, ORIGIN + TOKEN_PATH);
  assert.equal(page.url.selected, 2);
});

test('a refused copy is a copy failure, a granted one says so', async () => {
  const written = [];
  let refuse = true;
  const page = load({
    clipboard: {
      writeText: async (text) => {
        if (refuse) throw new Error('NotAllowedError');
        written.push(text);
      },
    },
  });
  await page.choose('a.txt', 'Share');
  await page.create();
  await page.copy();
  assert.match(page.parts['#share-note'].textContent, /couldn't be copied/);
  refuse = false;
  await page.copy();
  assert.equal(page.parts['#share-note'].textContent, 'Link copied.');
  assert.deepEqual(written, [ORIGIN + TOKEN_PATH]);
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

test("a share row's Copy link copies the whole URL, or shows it", async () => {
  const row = new El({
    closestTo: '[data-action="copy-share-link"]',
    dataset: { shareLink: TOKEN_PATH, file: 'photos/a.txt' },
  });
  const written = [];
  const withClipboard = load({ clipboard: { writeText: async (t) => written.push(t) } });
  await withClipboard.click(row);
  assert.deepEqual(written, [ORIGIN + TOKEN_PATH]);
  assert.deepEqual(withClipboard.toasts, ['Link copied']);
  assert.equal(withClipboard.dialog.open, false);

  const without = load();
  await without.click(row);
  assert.deepEqual(without.toasts, []);
  assert.equal(without.dialog.open, true);
  assert.equal(without.url.value, ORIGIN + TOKEN_PATH);
  assert.match(without.parts['#share-note'].textContent, /couldn't be copied/);
});

test('the row menu shares, downloads and deletes', async () => {
  const page = load();
  const labels = await page.choose('nested/a b.txt', 'Download');
  assert.deepEqual(labels, ['Share', 'Download', 'Delete']);
  assert.deepEqual(page.visited, [
    '/b/storage/api/buckets/photos/objects/nested%2Fa%20b.txt?download=1',
  ]);
});

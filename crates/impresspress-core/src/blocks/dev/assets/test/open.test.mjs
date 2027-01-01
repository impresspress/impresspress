// The page that opens a zip of a site (`open.js`, served at
// /b/dev/static/open.js). Run with
// `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
//
// The document is `open.rs`'s, and what the workspace does with the files is in
// `tests/dev_replace.rs`. What a zip can be is in `ui/assets/test/unzip.test.mjs`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { pack } from '../../../../ui/assets/test/pack.mjs';
import { settle, startOpen } from './load.mjs';

const LIMITS = { max_files: 100, max_site_bytes: 10 * 1024 * 1024, max_file_bytes: 512 * 1024 };
const REPLACE = '/b/dev/api/site/replace';
const FILES = '/b/dev/api/site/files/';

const HIDDEN = ['refused', 'question', 'from', 'messages', 'start', 'done'];

class StubElement {
  /** What has the focus. */
  static active = null;
  children = [];
  listeners = new Map();
  #disabled = false;
  constructor(hidden) {
    this.hidden = hidden;
  }
  get disabled() {
    return this.#disabled;
  }
  /** What is disabled loses the focus. */
  set disabled(is) {
    this.#disabled = is;
    if (is && this.isFocused) StubElement.active = null;
  }
  get isFocused() {
    return StubElement.active === this;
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
  fire(type) {
    return this.listeners.get(type)({});
  }
  focus() {
    assert.ok(!this.disabled && !this.hidden);
    StubElement.active = this;
  }
  scrollIntoView() {
    this.seen = this.textContent;
  }
}

const shaOf = (content) => createHash('sha256').update(content).digest('hex');
const json = (status, body) => ({ status, ok: status < 300, json: async () => structuredClone(body) });

/**
 * The page, and a workspace that holds the site `first`. `answers` are what it
 * says to the first times it is asked to replace that, in the place of what it
 * would say, and `toFiles` the same for the files.
 */
function page({ answers = [], keepsNothing = false, toFiles = [] } = {}) {
  StubElement.active = null;
  const elements = new Map();
  const find = (id) => {
    if (!elements.has(id)) {
      elements.set(id, new StubElement(HIDDEN.some((it) => id === `open-${it}`)));
    }
    return elements.get(id);
  };
  find('open').dataset = { here: 'first', limits: JSON.stringify(LIMITS) };
  const requests = [];
  const workspace = { here: 'first', kept: new Map(), site: null };
  startOpen({
    document: {
      getElementById: find,
      createElement: (tag) => Object.assign(new StubElement(false), { tag }),
    },
    async fetch(path, { method, body }) {
      requests.push(`${method} ${path}`);
      if (path.startsWith(FILES)) {
        const stopped = toFiles.shift();
        if (stopped) return stopped;
        const name = path.slice(FILES.length);
        assert.equal(shaOf(Buffer.from(body)), name);
        if (!keepsNothing) workspace.kept.set(name, Buffer.from(body).toString());
        return { status: 204, ok: true };
      }
      assert.equal(path, REPLACE);
      const said = answers.shift();
      if (said instanceof Error) throw said;
      if (said) return said;
      const { expected_site_sha256: expected, files } = JSON.parse(body);
      if (expected !== workspace.here) return json(409, { error: 'changed', here: workspace.here });
      const missing = files.map((it) => it.sha256).filter((it) => !workspace.kept.has(it));
      if (missing.length) return json(409, { error: 'missing', files: [...new Set(missing)] });
      workspace.site = Object.fromEntries(
        files.map(({ path: its, sha256 }) => [its, workspace.kept.get(sha256)]),
      );
      return json(200, { started_at: 'now', online: null });
    },
  });
  const el = (id) => find(`open-${id}`);
  return {
    ...{ el, requests, workspace },
    /** As in Chromium, the file that the field has already is no change. */
    async choose(file) {
      const field = el('file');
      const value = file?.name ?? '';
      if (value && value === field.value) return;
      Object.assign(field, { value, files: file ? [file] : [] });
      await field.fire('change');
    },
    press() {
      el('replace').focus();
      return el('replace').fire('click');
    },
    /** What the page says, which has to be in sight. */
    says() {
      const { textContent, seen } = el('says');
      assert.equal(textContent && seen, textContent);
      return textContent;
    },
    shows: () => ['question', 'refused', 'done'].filter((it) => !el(it).hidden),
  };
}

const SHOP = [
  { name: 'index.html', content: '<h1>Shoes</h1>' },
  { name: 'css/all.css', content: 'h1{}' },
];
const zip = (entries, name = 'shoes.zip') => new File([pack(entries)], name);

/** The zip of a live site, as the site makes it. */
function live(more = {}, messages = [], address = 'https://bakery.example') {
  const about = {
    format: 1,
    pages: 'site/',
    ...{ address, version: 4, published_at: '2026-12-28T10:00:00Z' },
    ...more,
  };
  return zip([
    ...SHOP.map((it) => ({ ...it, name: `site/${it.name}` })),
    { name: 'impresspress-site.json', content: JSON.stringify(about) },
    { name: 'messages.json', content: JSON.stringify({ messages }) },
  ]);
}

const MESSAGE = { name: 'Ana', email: 'ana@example.com', message: 'Hi', created_at: 'today' };

test('nothing is sent before the yes', async () => {
  const tab = page();
  await tab.choose(zip(SHOP));
  assert.deepEqual(tab.requests, []);
  assert.deepEqual(tab.shows(), ['question']);
  assert.equal(tab.el('ask').isFocused, true);
  assert.equal(tab.el('name').textContent, 'shoes.zip');
  assert.equal(tab.el('size').textContent, '2 files, 1 KB');
  assert.equal(tab.workspace.site, null);

  const pressed = tab.press();
  assert.deepEqual([tab.el('replace').disabled, tab.el('file').disabled], [true, true]);
  await pressed;
  assert.deepEqual(tab.workspace.site, { 'css/all.css': 'h1{}', 'index.html': '<h1>Shoes</h1>' });
  assert.equal(tab.requests.filter((it) => it === `POST ${REPLACE}`).length, 2);
  assert.equal(tab.requests.length, 4);
  assert.deepEqual(tab.shows(), ['done']);
  assert.equal(tab.el('is-here').isFocused, true);
  assert.equal(tab.el('choose').hidden, true);
});

test('a file that is there twice, or already, is sent once or not at all', async () => {
  const tab = page();
  tab.workspace.kept.set(shaOf('h1{}'), 'h1{}');
  await tab.choose(zip([...SHOP, { name: 'copy.html', content: '<h1>Shoes</h1>' }]));
  await tab.press();
  assert.equal(tab.requests.filter((it) => it.includes(FILES)).length, 1);
  assert.equal(Object.keys(tab.workspace.site).length, 3);
});

test('the messages are left out and said', async () => {
  const tab = page();
  await tab.choose(live({}, [MESSAGE]));
  assert.equal(tab.el('messages').hidden, false);
  assert.equal(tab.el('size').textContent, '2 files, 1 KB');
  await tab.press();
  assert.deepEqual(Object.keys(tab.workspace.site).sort(), ['css/all.css', 'index.html']);

  await tab.choose(live());
  assert.equal(tab.el('messages').hidden, true, 'there are none');
});

test('a page or a folder is explained', async () => {
  const tab = page();
  const folder = { name: 'my-site', size: 4096, slice: () => ({ arrayBuffer: () => Promise.reject(new Error()) }) };
  for (const file of [new File(['<h1>Hi</h1>'], 'index.html'), new File([], 'x.zip'), folder]) {
    await tab.choose(file);
    assert.equal(
      tab.says(),
      `${file.name}: ` +
        'This is not a zip. Choose the file that ends in .zip, before it is unpacked.',
    );
    assert.deepEqual(tab.shows(), []);
  }
  // A zip is one under any name.
  await tab.choose(zip(SHOP, 'shoes'));
  assert.deepEqual([tab.says(), tab.shows()], ['', ['question']]);
  await tab.choose(null);
  assert.deepEqual([tab.says(), tab.shows()], ['', []]);
});

test('a zip sets no address', async () => {
  const tab = page();
  await tab.choose(live());
  assert.equal(tab.el('from').hidden, false);
  assert.equal(
    tab.el('from').textContent,
    'This zip was downloaded from bakery.example, version 4.',
  );
  const [, host] = tab.el('from').children;
  assert.deepEqual([host.tag, host.href], ['bdi', undefined], 'a text, and no link');
  let sent = '';
  const { stringify } = JSON;
  JSON.stringify = (value) => {
    const text = stringify(value);
    sent += text;
    return text;
  };
  try {
    await tab.press();
  } finally {
    JSON.stringify = stringify;
  }
  assert.ok(sent.includes('index.html'), sent);
  assert.ok(!sent.includes('bakery'), sent);

  // One that is no address is not shown.
  for (const address of ['javascript:alert(1)', 'bakery', '']) {
    await tab.choose(live({}, [], address));
    assert.equal(tab.el('from').hidden, true, address);
  }
});

test('a site without a start page is said to have none', async () => {
  const tab = page();
  await tab.choose(zip([{ name: 'about.html', content: 'x' }]));
  assert.equal(tab.el('start').hidden, false);
  await tab.choose(zip(SHOP));
  assert.equal(tab.el('start').hidden, true);
});

test('a site that is too large for this browser can go on at its own', async () => {
  const tab = page();
  const many = Array.from({ length: 101 }, (_, n) => ({ name: `${n}.html` }));
  await tab.choose(zip(many));
  assert.equal(
    tab.says(),
    'shoes.zip: There are 101 files in this zip. In this browser a site has at most 100 files with 10 MB ' +
      'together. Your own site can take more: open the zip there.',
  );
  await tab.choose(zip([{ name: 'a\u202eb.html', content: Buffer.alloc(512 * 1024 + 1) }]));
  assert.match(tab.says(), /^shoes\.zip: A file in this zip is larger than the 512 KB/);
  const name = tab.el('says').children.at(-1);
  assert.deepEqual([name.tag, name.textContent], ['bdi', 'a\u202eb.html']);
  assert.deepEqual([tab.shows(), tab.requests], [[], []]);
});

test('only the zip that was chosen last is asked about', async () => {
  const tab = page();
  const slow = zip(SHOP, 'slow.zip');
  let go;
  const bytes = Uint8Array.from(pack(SHOP)).buffer;
  slow.arrayBuffer = () =>
    new Promise((resolve) => {
      go = () => resolve(bytes);
    });
  const first = tab.choose(slow);
  await settle();
  await settle();
  assert.equal(typeof go, 'function');
  await tab.choose(zip([{ name: 'index.html', content: 'other' }], 'other.zip'));
  go();
  await first;
  assert.deepEqual([tab.el('name').textContent, tab.says()], ['other.zip', '']);
  await tab.press();
  assert.deepEqual(tab.workspace.site, { 'index.html': 'other' });
});

test('a change meanwhile is asked about again', async () => {
  const tab = page();
  await tab.choose(zip(SHOP));
  tab.workspace.here = 'second';
  await tab.press();
  assert.match(tab.says(), /^The site that is here was changed meanwhile.*press again\.$/);
  assert.deepEqual([tab.shows(), tab.workspace.site], [['question'], null]);
  assert.equal(tab.el('replace').disabled, false);
  await tab.press();
  assert.deepEqual(tab.shows(), ['done']);
});

test('what is not kept here is said, and nothing is replaced', async () => {
  const sentences = ['run.js is no file of a site.', '<b>x</b>'];
  const tab = page({ answers: [json(400, { error: 'refused', refused: sentences })] });
  await tab.choose(zip(SHOP));
  await tab.press();
  assert.equal(tab.says(), 'shoes.zip: This site cannot be opened here, and nothing was replaced:');
  assert.deepEqual(tab.el('refused').children.map((it) => it.textContent), sentences);
  assert.deepEqual(tab.shows(), ['refused']);
  assert.equal(tab.el('file').isFocused, true, 'the next to press');
  await tab.choose(zip(SHOP));
  assert.deepEqual(tab.shows(), ['question'], 'another one begins anew');
});

test('whatever goes wrong, another press goes on', async () => {
  for (const [answer, said] of [
    [json(401, { error: 'unauthenticated' }), /^You have to sign in again first\./],
    [json(403, { error: 'permission_denied' }), /^You have to sign in again first\./],
    [json(507, { error: 'no_room' }), /^There is no room for this site/],
    [json(500, { error: 'internal' }), /^That did not work\. Press again\./],
    [new TypeError('no network'), /^That did not work\. Press again\./],
  ]) {
    const tab = page({ answers: [answer] });
    await tab.choose(zip(SHOP));
    await tab.press();
    assert.match(tab.says(), said);
    assert.deepEqual(tab.shows(), ['question']);
    assert.deepEqual([tab.el('replace').disabled, tab.el('file').disabled], [false, false]);
    assert.equal(tab.el('replace').isFocused, true);
    await tab.press();
    assert.deepEqual(tab.shows(), ['done']);
  }
});

test('a file that is not taken ends the sending, and is said', async () => {
  for (const [status, said] of [
    [507, /^There is no room for this site/],
    [401, /^You have to sign in again first\./],
  ]) {
    const tab = page({ toFiles: [json(status, { error: 'x' })] });
    await tab.choose(zip(SHOP));
    await tab.press();
    assert.match(tab.says(), said);
    assert.equal(tab.requests.length, 2, 'the list, and one file');
    await tab.press();
    assert.deepEqual(tab.shows(), ['done']);
  }
});

test('a zip that was mended opens under the same name', async () => {
  const tab = page();
  await tab.choose(new File(['<h1>Hi</h1>'], 'shoes.zip'));
  assert.match(tab.says(), /^shoes\.zip: This is not a zip\./);
  await tab.choose(zip(SHOP));
  assert.deepEqual([tab.says(), tab.shows()], ['', ['question']]);
  assert.equal(tab.el('name').textContent, 'shoes.zip', 'its field is empty');
});

test('files that do not stay there are not sent for ever', async () => {
  const tab = page({ keepsNothing: true });
  await tab.choose(zip(SHOP));
  await tab.press();
  assert.equal(tab.requests.filter((it) => it.includes(FILES)).length, 6);
  assert.match(tab.says(), /^That did not work/);
});

test('a browser that cannot unpack says so', () => {
  const { DecompressionStream } = globalThis;
  delete globalThis.DecompressionStream;
  try {
    const tab = page();
    assert.match(tab.says(), /^This browser is too old to open a zip\./);
    assert.equal(tab.el('file').disabled, true);
  } finally {
    globalThis.DecompressionStream = DecompressionStream;
  }
});

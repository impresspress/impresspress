// The page about going online (`online.js`, served at
// /b/dev/static/online.js). Run with
// `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
//
// What it says is in the document (`tests/dev_places.rs`). What these pin is
// which part of it a browser shows first, and what comes of the buttons. That
// the script and the document name the same things is `online.rs`'s to test.
import test from 'node:test';
import assert from 'node:assert/strict';
import { pack } from '../../../../ui/assets/test/pack.mjs';
import { start } from './load.mjs';

const SYSTEMS = ['darwin-arm64', 'darwin-amd64', 'windows-amd64', 'linux-amd64', 'linux-arm64'];

const MAC = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15';
const WINDOWS = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36';
const LINUX = 'Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0';
const CHROMEBOOK = 'Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36';
const IPHONE = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1';
const ANDROID = 'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36';
const ANDROID_TABLET = 'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36';

class StubElement {
  attributes = new Map();
  listeners = new Map();
  textContent = '';
  hidden = false;
  constructor(more) {
    Object.assign(this, more);
  }
  getAttribute(name) {
    return this.attributes.get(name) ?? null;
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
  fire(type) {
    return this.listeners.get(type)({ preventDefault() {} });
  }
  focus() {
    this.isFocused = true;
  }
}

/** What there is to hand a site over with, when it has files. */
const handOver = () => ({
  'online-hand-over': new StubElement(),
  'online-address': new StubElement({ value: 'http://localhost:8090' }),
  'online-bring': new StubElement({ textContent: 'Put it online' }),
  'online-says': new StubElement(),
  'online-look': new StubElement({ hidden: true }),
  'online-use': new StubElement({ hidden: true }),
  'online-done': new StubElement({ hidden: true }),
});

// The document as `online.rs` writes it, before the script has run. `copy` is
// what the browser does with a text for its clipboard, if it has one. `kept` is
// what the tab keeps, and `zip` what the export answers.
function page(
  userAgent,
  {
    maxTouchPoints = 0,
    coarse = false,
    platform,
    copy = async () => {},
    steps = true,
    hasFiles = true,
    kept = new Map(),
    zip = null,
  } = {}
) {
  const others = {
    open: true,
    summary: { textContent: 'Choose your system' },
    systems: [...SYSTEMS],
    querySelector(selector) {
      if (selector === 'summary') return this.summary;
      const system = selector.match(/^\[data-system="([^"]*)"\]$/)[1];
      assert.ok(this.systems.includes(system), `${system} is on the page`);
      return system;
    },
  };
  const shown = [];
  const elements = {
    'online-phone': { hidden: true },
    'online-brought': { hidden: false },
    'online-steps': { open: true },
    'online-others': others,
    // An element that is put somewhere leaves the place where it was.
    'online-system': {
      append(system) {
        others.systems.splice(others.systems.indexOf(system), 1);
        shown.push(system);
      },
    },
    'online-linux-amd64': { textContent: 'mkdir my-site\ncd my-site' },
    ...(hasFiles && handOver()),
  };
  const listeners = [];
  const selected = [];
  // The site that somebody owns, in the tab that this page opens.
  const site = {
    opened: [],
    got: [],
    focus() {},
    postMessage: (message, address) => site.got.push([address, message]),
  };
  const requests = [];
  const hears = [];
  start({
    navigator: {
      userAgent,
      maxTouchPoints,
      ...(platform && { userAgentData: { platform } }),
      ...(copy && { clipboard: { writeText: copy } }),
    },
    matchMedia: (query) => {
      assert.equal(query, '(pointer: coarse)');
      return { matches: coarse };
    },
    getSelection: () => ({ selectAllChildren: (element) => selected.push(element) }),
    document: {
      getElementById: (id) => (steps ? (elements[id] ?? null) : null),
      addEventListener: (type, listener) => listeners.push({ type, listener }),
    },
    location: { origin: 'https://build.example' },
    sessionStorage: {
      getItem: (name) => kept.get(name) ?? null,
      setItem: (name, value) => kept.set(name, value),
      removeItem: (name) => kept.delete(name),
    },
    async fetch(address) {
      requests.push(address);
      return { ok: zip !== null, status: zip ? 200 : 500, blob: async () => new Blob([zip]) };
    },
    open(address) {
      site.opened.push(address);
      return site;
    },
    addEventListener: (_type, listener) => hears.push(listener),
    removeEventListener: (_type, listener) => hears.splice(hears.indexOf(listener), 1),
    // The tests do not wait for a site that is silent.
    setTimeout: (...args) => setTimeout(...args).unref(),
    clearTimeout: (timer) => clearTimeout(timer),
  });
  const status = { textContent: '' };
  const press = async () => {
    const button = { dataset: { copies: 'online-linux-amd64' }, nextElementSibling: status };
    assert.deepEqual(listeners.map((it) => it.type), ['click']);
    await listeners[0].listener({
      target: { closest: (selector) => (selector === '[data-action="online-copy"]' ? button : null) },
    });
    return status.textContent;
  };
  const find = (id) => elements[`online-${id}`];
  /** Put `text` into the field for the address, as a paste does. */
  const paste = (text) => {
    find('address').value = text;
    find('address').fire('input');
  };
  const submit = () => find('hand-over').fire('submit');
  /** What the site in the tab says, at `origin`, until the page has answered. */
  const says = async (what, origin, more = {}) => {
    const data = { type: `impresspress-site:${what}`, protocol: 1, ...more };
    await Promise.all([...hears].map((hear) => hear({ source: site, origin, data })));
  };
  /** What of the buttons below the state is there. */
  const offered = () => ['look', 'use', 'done'].filter((it) => !find(it).hidden);
  return {
    ...{ elements, others, shown, selected, listeners, press, status },
    ...{ find, paste, submit, says, offered, site, requests, kept },
  };
}

test('the lines are for the system of this browser', () => {
  for (const [userAgent, system] of [
    [MAC, 'darwin-arm64'],
    [WINDOWS, 'windows-amd64'],
    [LINUX, 'linux-amd64'],
    [LINUX.replace('x86_64', 'aarch64'), 'linux-arm64'],
    [LINUX.replace('x86_64', 'armv7l'), 'linux-arm64'],
  ]) {
    const { shown, others, elements } = page(userAgent);
    assert.deepEqual(shown, [system]);
    // Every other one, such as an Intel Mac's, stays within reach.
    assert.equal(others.open, false);
    assert.equal(others.summary.textContent, 'Another system');
    assert.deepEqual(others.systems, SYSTEMS.filter((it) => it !== system));
    assert.equal(elements['online-phone'].hidden, true);
    assert.equal(elements['online-steps'].open, true);
  }
  // Windows with a screen to touch is still a computer.
  assert.deepEqual(page(WINDOWS, { maxTouchPoints: 10, coarse: true }).shown, ['windows-amd64']);
  assert.deepEqual(page(LINUX, { maxTouchPoints: 10 }).shown, ['linux-amd64']);
  // Without one it is no tablet, whatever it is pointed at with.
  assert.deepEqual(page(LINUX, { coarse: true }).shown, ['linux-amd64']);
});

test('where the system cannot be told, all are there to choose from', () => {
  const { shown, others, elements } = page(CHROMEBOOK);
  assert.deepEqual(shown, []);
  assert.equal(others.open, true);
  assert.equal(others.summary.textContent, 'Choose your system');
  assert.equal(elements['online-phone'].hidden, true);
});

function needsAComputer(userAgent, device) {
  const { shown, elements } = page(userAgent, device);
  assert.equal(elements['online-phone'].hidden, false);
  assert.equal(elements['online-steps'].open, false);
  assert.deepEqual(shown, []);
}

test('a phone is told it needs a computer', () => {
  // The last is a phone that names no system.
  const other = 'Mozilla/5.0 (Mobile; rv:140.0) Gecko/140.0 Firefox/140.0';
  for (const userAgent of [IPHONE, ANDROID, ANDROID_TABLET, other]) {
    needsAComputer(userAgent, { maxTouchPoints: 5, coarse: true });
  }
});

test('an iPad that says it is a Mac is a tablet', () => {
  needsAComputer(MAC, { maxTouchPoints: 5 });
});

test('an Android tablet that says it is Linux is a tablet', () => {
  needsAComputer(LINUX, { maxTouchPoints: 5, coarse: true });
  needsAComputer(LINUX, { platform: 'Android' });
});

test('the lines can be copied', async () => {
  const copied = [];
  const { press, selected } = page(LINUX, { copy: async (text) => copied.push(text) });
  assert.equal(await press(), 'Copied.');
  assert.deepEqual(copied, ['mkdir my-site\ncd my-site']);
  assert.deepEqual(selected, []);
});

test('what was said about the last copy goes when the button is pressed again', async () => {
  let done;
  const waits = () => new Promise((resolve) => (done = resolve));
  const { press, status } = page(LINUX, { copy: waits });
  status.textContent = 'Copied.';
  const pressed = press();
  assert.equal(status.textContent, '');
  done();
  assert.equal(await pressed, 'Copied.');
});

test('where the browser does not copy, the lines are selected and it says so', async () => {
  const refuses = async () => {
    throw new Error('NotAllowedError');
  };
  for (const copy of [refuses, null]) {
    const { press, selected, elements } = page(LINUX, { copy });
    assert.equal(
      await press(),
      'Your browser did not let this page copy. The lines are selected: copy them yourself.'
    );
    assert.deepEqual(selected, [elements['online-linux-amd64']]);
  }
});

test('a page that only says what to put right has nothing for the script', () => {
  assert.deepEqual(page(LINUX, { steps: false }).listeners, []);
});

test('a site without files has nothing to hand over', () => {
  assert.deepEqual(page(LINUX, { hasFiles: false }).shown, ['linux-amd64']);
});

const BAKERY = 'https://bakery.example';
const WWW = 'https://www.bakery.example';
const CODE = `code_${'7'.repeat(32)}`;
const said = ({ find }) => find('says').textContent;

/** What the export answers, with a read-me of ours or of the site's own. */
const zipOf = (about) =>
  pack([
    { name: 'README.txt', content: 'read me' },
    { name: 'impresspress-site.json', content: JSON.stringify({ format: 1, pages: '', ...about }) },
    { name: 'index.html', content: '<h1>Hello</h1>', isDeflated: true },
  ]);

test('the button names the host', () => {
  const { find, paste } = page(LINUX);
  assert.equal(find('bring').textContent, 'Put it online at localhost:8090');
  paste('bakery.example');
  assert.equal(find('bring').textContent, 'Put it online at bakery.example');
  assert.equal(find('address').value, 'bakery.example', 'what is typed stays as it is');
  paste('bakery');
  assert.equal(find('bring').textContent, 'Put it online');
});

test('the site is not on this phone', () => {
  const { elements, find, submit, site } = page(IPHONE, { maxTouchPoints: 5, coarse: true });
  assert.equal(find('address').value, '');
  assert.equal(elements['online-brought'].hidden, true);
  assert.equal(find('bring').textContent, 'Put it online');
  submit();
  assert.deepEqual(site.opened, []);
});

test('an address that only the computer has is said on a phone while it is typed', () => {
  for (const typed of ['localhost:8090', 'http://127.0.0.1:8090/b/site']) {
    const tab = page(IPHONE, { maxTouchPoints: 5, coarse: true });
    tab.paste(typed);
    assert.match(said(tab), /^Only the computer where the program runs can open that address\./);
    assert.equal(tab.find('address').getAttribute('aria-invalid'), 'true');
    tab.paste('https://bakery.example');
    assert.deepEqual([said(tab), tab.find('address').getAttribute('aria-invalid')], ['', null]);
  }
  const computer = page(LINUX);
  computer.paste('localhost:8090');
  assert.equal(said(computer), '');
});

test('the code is in no field, storage or request', async () => {
  for (const [pasted, address] of [
    [`http://localhost:8090/b/site#${CODE}`, 'http://localhost:8090'],
    [`http://192.168.1.20:8090/b/site#${CODE}`, null],
    [CODE, null],
  ]) {
    const tab = page(LINUX, { zip: zipOf() });
    tab.paste(pasted);
    assert.ok(!tab.find('address').value.includes('code_'), 'gone at once');
    assert.match(said(tab), /^Only the address stays here\./);
    tab.submit();
    await tab.says('ready', address, { round: 1 });
    const everything = [tab.find('address').value, said(tab), ...tab.kept, tab.site, tab.requests];
    assert.doesNotMatch(JSON.stringify(everything), /code_/);
    assert.deepEqual(tab.site.opened, address ? [`${address}/b/site`] : []);
  }
});

/** What the field and the button say after each letter that is typed into it. */
function typeInto(tab, text, from = '') {
  tab.paste(from);
  for (const letter of text) tab.paste(tab.find('address').value + letter);
  return [tab.find('address').value, tab.find('bring').textContent];
}

test('an address is what was typed, letter by letter', () => {
  for (const [typed, host] of [
    ['https://restaurantzumgoldenenhirsch.de', 'restaurantzumgoldenenhirsch.de'],
    ['donaudampfschifffahrtsgesellschaft.example', 'donaudampfschifffahrtsgesellschaft.example'],
    ['https://website-of-my-bakery-in-the-old-town.example', 'website-of-my-bakery-in-the-old-town.example'],
    ['https://site-restaurantzumgoldenenhirsch.example/', 'site-restaurantzumgoldenenhirsch.example'],
    ['codeacademyforchildrenandteenagers.example', 'codeacademyforchildrenandteenagers.example'],
    ['https://site_restaurantzumgoldenenhirsch.example', 'site_restaurantzumgoldenenhirsch.example'],
    ['https://my_code_backstubeamaltenmarktplatz.example', 'my_code_backstubeamaltenmarktplatz.example'],
    ['https://0123456789abcdef0123456789abcdef.example:8443', '0123456789abcdef0123456789abcdef.example:8443'],
    ['http://localhost:8090/b/site', 'localhost:8090'],
    ['https://bakery.example/site_map_of_everything/a%20b%5Fc', 'bakery.example'],
    ['https://bakery.example/?page=home&code=abc', 'bakery.example'],
    ['https://bakery.example/about#opening-hours', 'bakery.example'],
    ['bäckerei-am-alten-markt.example', '\u2068bäckerei-am-alten-markt.example\u2069 (xn--bckerei-am-alten-markt-04b.example)'],
  ]) {
    const all = [typed, `Put it online at ${host}`];
    const tab = page(LINUX);
    assert.deepEqual(typeInto(tab, typed), all);
    // And when a letter in the middle is wrong at first, or one too many.
    for (let at = 0; at < typed.length; at += 1) {
      const [before, after] = [typed.slice(0, at), typed.slice(at + 1)];
      for (const wrong of ['', 'x', '#', '?', '_']) {
        tab.paste(before + wrong + after);
        assert.equal(tab.find('address').value, before + wrong + after);
      }
    }
  }
});

test('a code that is typed by hand never becomes a part of the address', () => {
  for (const address of [BAKERY, 'http://localhost:8090']) {
    const [field, button] = typeInto(page(LINUX), `${address}/b/site#${CODE}`);
    assert.equal(new URL(field).origin, address);
    assert.equal(button, `Put it online at ${new URL(address).host}`);
    assert.ok(!field.includes('code_'));
  }
});

test('an address that cannot be is said at the field, and nothing opens', () => {
  const tab = page(LINUX);
  tab.paste('http://bakery.example');
  tab.submit();
  assert.match(said(tab), /^This address has to start with https/);
  assert.equal(tab.find('address').getAttribute('aria-invalid'), 'true');
  assert.ok(tab.find('address').isFocused);
  assert.deepEqual([tab.site.opened, tab.requests, tab.kept.size], [[], [], 0]);
  tab.paste('https://bakery.example');
  assert.deepEqual([said(tab), tab.find('address').getAttribute('aria-invalid')], ['', null]);
});

test('the site gets its files, and what the export adds stays here', async () => {
  for (const [about, paths] of [
    [{ readme: true }, ['index.html']],
    // A read-me of the site's own goes along.
    [{ readme: false }, ['README.txt', 'index.html']],
  ]) {
    const tab = page(LINUX, { zip: zipOf(about) });
    tab.paste(`${BAKERY}/about.html`);
    tab.submit();
    assert.equal(tab.find('address').value, BAKERY);
    assert.match(said(tab), /^Your site has opened in another tab\. Go on there\./);
    await tab.says('ready', BAKERY, { round: 1 });
    const [[address, { files }]] = tab.site.got;
    assert.equal(address, BAKERY);
    assert.deepEqual(files.map(({ path }) => path), paths);
    assert.equal(new TextDecoder().decode(files.at(-1).bytes), '<h1>Hello</h1>');
    assert.deepEqual(tab.requests, ['/b/dev/api/export']);
  }
});

test('each state says what happened and offers what helps', async () => {
  const tab = page(LINUX, { zip: zipOf() });
  tab.paste(BAKERY);
  tab.submit();
  assert.deepEqual(tab.offered(), []);
  await tab.says('received', BAKERY);
  assert.match(said(tab), /^The pages have arrived\. Look at them there and press Publish\./);
  await tab.says('published', BAKERY, { version: 1 });
  assert.equal(said(tab), 'Your site is online at bakery.example.');
  assert.deepEqual(tab.offered(), ['look', 'done']);
  assert.equal(tab.find('look').href, `${BAKERY}/`);
  tab.find('done').fire('click');
  assert.deepEqual([said(tab), tab.offered(), tab.kept.size], ['', [], 0]);
  assert.ok(tab.find('bring').isFocused, 'its own button is gone');
  await tab.says('ready', BAKERY, { round: 2 });
  assert.deepEqual(tab.site.got, [], 'it is over');

  const here = page(LINUX);
  here.submit();
  await here.says('published', 'http://localhost:8090');
  assert.equal(
    said(here),
    'Your site is online at localhost:8090. Only this computer can open that address.'
  );
});

test('a site that moved on is used after a press', async () => {
  const tab = page(LINUX, { zip: zipOf() });
  tab.paste(BAKERY);
  tab.submit();
  await tab.says('ready', WWW, { round: 1 });
  assert.equal(said(tab), 'Your site answers at https://www.bakery.example.');
  assert.deepEqual([tab.offered(), tab.site.got], [['use'], []]);
  tab.find('use').fire('click');
  assert.ok(tab.find('bring').isFocused, 'its own button is gone');
  assert.equal(tab.find('address').value, WWW);
  assert.equal(tab.find('bring').textContent, 'Put it online at www.bakery.example');
  assert.deepEqual(tab.site.opened, [`${BAKERY}/b/site`, `${WWW}/b/site`]);
  await tab.says('ready', BAKERY, { round: 2 });
  await tab.says('ready', WWW, { round: 3 });
  assert.deepEqual(tab.site.got.map(([address, { round }]) => [address, round]), [[WWW, 3]]);
});

test('a page that is loaded again goes on', async () => {
  const kept = new Map();
  const first = page(LINUX, { kept });
  first.paste(BAKERY);
  first.submit();
  const again = page(LINUX, { kept, zip: zipOf() });
  assert.equal(again.find('address').value, BAKERY);
  assert.equal(again.find('bring').textContent, 'Put it online at bakery.example');
  assert.match(said(again), /^Your site has opened in another tab/);
  assert.deepEqual(again.site.opened, []);
  await again.says('ready', BAKERY, { round: 1 });
  assert.equal(again.site.got.length, 1);
  await again.says('published', BAKERY, { version: 1 });

  const later = page(LINUX, { kept });
  assert.equal(
    said(later),
    'Your pages went online at bakery.example. What you changed since then is not there until ' +
      'you put it online again.'
  );
  assert.deepEqual(later.offered(), ['look', 'done']);
  const twice = page(LINUX, { kept });
  assert.equal(said(twice), said(later));
});

test('a page that is loaded again after a try says that only this computer opens it', async () => {
  const kept = new Map();
  const first = page(LINUX, { kept });
  first.submit();
  await first.says('published', 'http://localhost:8090');
  assert.equal(
    said(page(LINUX, { kept })),
    'Your pages went online at localhost:8090. Only this computer can open that address. What ' +
      'you changed since then is not there until you put it online again.'
  );
});

test('a page that is loaded again offers the other address again', async () => {
  const kept = new Map();
  const first = page(LINUX, { kept });
  first.paste(BAKERY);
  first.submit();
  // Before the site answered, and nobody knows any more which tab was opened.
  const again = page(LINUX, { kept, zip: zipOf() });
  await again.says('ready', WWW, { round: 1 });
  const asks = `A site at ${WWW} asks for the pages. Is that yours? Use the address only if it is.`;
  assert.deepEqual([said(again), again.offered()], [asks, ['use']]);
  // And after it.
  const later = page(LINUX, { kept, zip: zipOf() });
  assert.deepEqual([said(later), later.offered()], [asks, ['use']]);
  assert.equal(later.find('address').value, BAKERY);
  assert.deepEqual([again.site.got, later.site.opened, later.requests], [[], [], []]);
  later.find('use').fire('click');
  assert.deepEqual(later.site.opened, [`${WWW}/b/site`]);
  await later.says('ready', WWW, { round: 2 });
  assert.deepEqual(later.site.got.map(([address]) => address), [WWW]);
});

test('a page that is loaded again says when no site asks', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const kept = new Map();
  const first = page(LINUX, { kept });
  first.paste(BAKERY);
  first.submit();
  const again = page(LINUX, { kept });
  t.mock.timers.tick(20_000);
  assert.match(said(again), /^No answer from bakery\.example yet\./);
});

test('files that cannot be read are said', async () => {
  const tab = page(LINUX, { zip: null });
  tab.submit();
  await tab.says('ready', 'http://localhost:8090', { round: 1 });
  assert.match(said(tab), /^Your site could not be read here, so nothing was handed over\./);
});

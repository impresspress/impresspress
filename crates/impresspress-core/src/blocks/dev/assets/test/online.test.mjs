// The page about going online (`online.js`, served at
// /b/dev/static/online.js). Run with
// `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
//
// What it says is in the document (`tests/dev_places.rs`). What these pin is
// which part of it a browser shows first, and what comes of the button. That
// the script and the document name the same things is `online.rs`'s to test.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = fs.readFileSync(path.join(here, '..', 'online.js'), 'utf8');

const SYSTEMS = ['darwin-arm64', 'darwin-amd64', 'windows-amd64', 'linux-amd64', 'linux-arm64'];

const MAC = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15';
const WINDOWS = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36';
const LINUX = 'Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0';
const CHROMEBOOK = 'Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36';
const IPHONE = 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1';
const ANDROID = 'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36';
const ANDROID_TABLET = 'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36';

// The document as `online.rs` writes it, before the script has run. `copy` is
// what the browser does with a text for its clipboard, if it has one.
function page(
  userAgent,
  { maxTouchPoints = 0, coarse = false, platform, copy = async () => {}, steps = true } = {}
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
  };
  const listeners = [];
  const selected = [];
  const world = vm.createContext({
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
      getElementById: (id) => (steps ? elements[id] : null),
      addEventListener: (type, listener) => listeners.push({ type, listener }),
    },
  });
  vm.runInContext(source, world);
  const status = { textContent: '' };
  const press = async () => {
    const button = { dataset: { copies: 'online-linux-amd64' }, nextElementSibling: status };
    assert.deepEqual(listeners.map((it) => it.type), ['click']);
    await listeners[0].listener({
      target: { closest: (selector) => (selector === '[data-action="online-copy"]' ? button : null) },
    });
    return status.textContent;
  };
  return { elements, others, shown, selected, listeners, press, status };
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

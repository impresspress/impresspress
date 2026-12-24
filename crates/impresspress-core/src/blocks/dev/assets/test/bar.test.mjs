// The bar over a site of pages (`bar.js`, served at /b/dev/static/bar.js). Run
// with `node --test crates/impresspress-core/src/blocks/dev/assets/test/*.test.mjs`.
//
// What these pin is what somebody who looks at their site meets: the words, the
// three links, and that the page under the bar is left as it is. The page has
// nothing but what is named below, so a request, a store or a second listener
// would be an error here.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = fs.readFileSync(path.join(here, '..', 'bar.js'), 'utf8');

const NAME = 'impresspress-draft-bar';
const BAR_HEIGHT = 68;

// The page the script has run on: a window of 568 pixels, in which `<body>` is
// `box` high and what it holds is `content` high. `run` runs it once more.
function page({ framed = false, box = 1000, content = box, overflow = {}, mode = 'CSS1Compat' } = {}) {
  const nav = { offsetHeight: BAR_HEIGHT };
  const space = { style: {} };
  const root = { innerHTML: '', adoptedStyleSheets: [], querySelector: (tag) => ({ nav, section: space })[tag] };
  const body = { children: [{}, {}], clientHeight: box, scrollHeight: content };
  const html = {
    added: [],
    append(...nodes) {
      this.added.push(...nodes);
    },
  };
  const script = {
    removed: 0,
    remove() {
      this.removed += 1;
    },
  };
  const defined = new Map();
  const observers = [];
  const window = {};
  window.top = framed ? {} : window;
  const document = {
    currentScript: script,
    documentElement: html,
    body,
    compatMode: mode,
    // Before Chromium 99 this list cannot be added to, only replaced.
    adoptedStyleSheets: Object.freeze([]),
    createElement(tag) {
      const element = new (defined.get(tag))();
      return Object.assign(element, { tag, attachShadow: ({ mode: open }) => Object.assign(root, { open }) });
    },
  };
  const world = vm.createContext({
    window,
    document,
    HTMLElement: class {},
    customElements: {
      get: (name) => defined.get(name),
      define(name, constructor) {
        assert.ok(!defined.has(name), `${name} is defined once`);
        defined.set(name, constructor);
      },
    },
    CSSStyleSheet: class {
      replaceSync(text) {
        this.text = text;
      }
    },
    getComputedStyle: (box) => ({ overflowY: (box === html ? overflow.html : overflow.body) ?? 'visible' }),
    ResizeObserver: class {
      constructor(changed) {
        this.changed = changed;
        this.watched = [];
        observers.push(this);
      }
      observe(part) {
        this.watched.push(part);
      }
    },
  });
  const names = Object.getOwnPropertyNames(world);
  const run = () => vm.runInContext(source, world);
  run();
  return { html, document, body, nav, space, root, script, defined, observers, run, names, world };
}

const text = (markup) => markup.replace(/<[^>]*>/g, '').trim();

test('the bar is what comes after the body, and nothing is written on the page', () => {
  // What was written there would be in every copy of the page, also in one that
  // goes online. The stand-ins have no attributes, so writing one is an error.
  const { html, root, script, world, names } = page();
  assert.deepEqual(html.added.map((it) => it.tag), [NAME]);
  assert.equal(root.open, 'open');
  // The tag that brought the script is no part of the page either.
  assert.equal(script.removed, 1);
  assert.deepEqual(Object.getOwnPropertyNames(world), names);
});

test('inside a frame there is no bar, and the page is a draft all the same', () => {
  // The contact form asks for the name.
  assert.ok(page().defined.has(NAME));

  const { html, document, script, observers, defined } = page({ framed: true });
  assert.ok(defined.has(NAME));
  assert.deepEqual(html.added, []);
  assert.deepEqual(document.adoptedStyleSheets, []);
  assert.equal(script.removed, 1);
  assert.equal(observers.length, 0);
});

test('a page that was copied with its bar shows one bar here, and none elsewhere', () => {
  // With the tag for the script in it, the page runs that twice.
  const { html, document, script, observers, run, defined, root } = page();
  run();
  assert.equal(html.added.length, 1);
  assert.equal(document.adoptedStyleSheets.length, 1);
  assert.equal(observers.length, 1);
  assert.equal(script.removed, 2);

  // With the element in it, that is an empty one: it draws nothing by itself.
  const copied = new (defined.get(NAME))();
  assert.deepEqual(Object.getOwnPropertyNames(copied), []);
  assert.deepEqual(Object.getOwnPropertyNames(Object.getPrototypeOf(copied)), ['constructor']);

  // With the shadow root in it as well, all of that is hidden. What shows it is
  // in a style sheet that no copy has.
  assert.match(root.innerHTML, /^\s*<section hidden>[^]*<\/section>\s*$/);
  assert.doesNotMatch(root.innerHTML, /<style/);
  assert.equal(root.adoptedStyleSheets.length, 1);
  assert.match(root.adoptedStyleSheets[0].text, /\n\s*section \{ display: block; \}/);
});

test('the bar says where the site is, and leads to three places', () => {
  const { root } = page();
  const words = root.innerHTML.match(/<p title="([^"]*)">([^<]*)<\/p>/);
  assert.equal(words[1], 'This site is stored in this browser only. Nobody else can see it.');
  assert.equal(words[2], 'Only in this browser');

  assert.match(root.innerHTML, /<nav [^>]*aria-label="This draft"/);
  const links = [...root.innerHTML.matchAll(/<a href="([^"]*)">(.*?)<\/a>/g)].map(([, to, name]) => [text(name), to]);
  assert.deepEqual(links, [
    ['Change this site', '/b/dev/enter'],
    ['Messages', '/b/dev/enter?to=messages'],
    ['Download', '/b/dev/enter?to=download'],
  ]);
  assert.equal(root.innerHTML.match(/<a[ >]/g).length, 3);
});

test('the page gets as much room at its end as the bar covers, and scrolling stops above it', () => {
  const { nav, space, body, document, observers } = page();
  const [sheet] = document.adoptedStyleSheets;
  assert.deepEqual({ ...space.style }, { marginTop: '0px', height: '68px' });
  assert.match(sheet.text, /html \{ scroll-padding-bottom: 68px !important; \}/);

  // The bar is higher where its text is larger or the window narrower.
  assert.equal(observers.length, 1);
  assert.deepEqual(observers[0].watched, [nav, ...body.children]);
  nav.offsetHeight = 130;
  observers[0].changed();
  assert.equal(space.style.height, '130px');
  assert.match(sheet.text, /html \{ scroll-padding-bottom: 130px !important; \}/);
});

test('in a window where the bar is the last line of the page, scrolling stops where the window ends', () => {
  const { root, document } = page();
  const low = root.adoptedStyleSheets[0].text.match(/@media (\([^)]*\)) \{ nav \{ position: static; \} \}/)[1];
  assert.ok(document.adoptedStyleSheets[0].text.startsWith(`@media not all and ${low} {`));
});

test('the room is below what sticks out of a body of a fixed height', () => {
  const { space, body, observers } = page({ box: 568, content: 1897 });
  assert.deepEqual({ ...space.style }, { marginTop: '1329px', height: '68px' });

  // A picture has loaded.
  body.scrollHeight = 2100;
  observers[0].changed();
  assert.equal(space.style.marginTop, '1532px');
});

test('nothing sticks out of a body that scrolls by itself, or where it cannot be told', () => {
  const inside = { box: 568, content: 1897 };
  assert.equal(page({ ...inside, overflow: { html: 'hidden', body: 'auto' } }).space.style.marginTop, '0px');
  // What only one of the two says is said for the window.
  assert.equal(page({ ...inside, overflow: { body: 'auto' } }).space.style.marginTop, '1329px');
  assert.equal(page({ ...inside, overflow: { html: 'auto' } }).space.style.marginTop, '1329px');
  // Without a doctype these numbers are the window's.
  assert.equal(page({ ...inside, mode: 'BackCompat' }).space.style.marginTop, '0px');
});

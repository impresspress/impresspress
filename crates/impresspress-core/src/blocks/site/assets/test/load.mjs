// The page's modules, as Node can load them: they are `.js` files, and no
// package.json beside them says that those are modules here.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const assets = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
// Those that open a zip and take pages are not of this page alone.
const shared = path.join(assets, '../../../ui/assets');
const read = (name) =>
  fs.readFileSync(path.join(['unzip.js', 'incoming.js'].includes(name) ? shared : assets, name), 'utf8');
const asModule = (source) =>
  `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;

// Node has none. A test that looks at heights calls what is kept here.
export const resized = new Map();
globalThis.ResizeObserver = class {
  constructor(callback) {
    this.callback = callback;
  }
  observe(element) {
    resized.set(element, this.callback);
  }
};

// The largest height that the page's style gives to a message.
globalThis.getComputedStyle = () => ({ maxHeight: '300.5px' });

const HTML = 'http://www.w3.org/1999/xhtml';

/** A link of a page, as the reader below finds it. */
class Link {
  namespaceURI = HTML;
  localName = 'a';
  constructor(href) {
    this.href = href;
  }
  getAttribute(name) {
    return name === 'href' ? this.href : null;
  }
  getAttributeNS() {
    return null;
  }
  setAttribute(name, value) {
    this[name] = value;
  }
  removeAttribute() {}
  hasAttribute() {
    return false;
  }
  matches() {
    return false;
  }
}

// Node has none. This one finds the links of a page, and nothing else in it.
// What the scripts read of a real one is in the browser test.
globalThis.DOMParser = class {
  parseFromString(text) {
    const links = [...text.matchAll(/<a href="([^"]*)">/g)].map(([, href]) => new Link(href));
    const written = () => {
      const now = links.map(({ href }) => href);
      return text
        .replace(/^<!doctype html>/, '')
        .replace(/<a href="[^"]*">/g, () => `<a href="${now.shift()}">`);
    };
    return {
      documentElement: {
        get outerHTML() {
          return written();
        },
      },
      querySelector: () => null,
      querySelectorAll: () => links,
      getElementsByTagName: () => [],
    };
  }
};

/** What each script is, by its name. */
export const scripts = {};
const urls = new Map();
/** The script `name`, and before it those that it imports. */
function load(name) {
  if (!urls.has(name)) {
    scripts[name] = read(name);
    const linked = scripts[name].replace(/from '\.\/([a-z]+\.js)'/g, (_, other) => {
      return `from ${JSON.stringify(load(other))}`;
    });
    urls.set(name, asModule(linked));
  }
  return urls.get(name);
}

export const { describe, start, takeCode } = await import(load('site.js'));
export const { fingerprint, make } = await import(load('secrets.js'));
export const { takeFiles } = await import(load('incoming.js'));
export const { letterTo, messagesBefore, showMessages } = await import(load('messages.js'));
export const { dateOf, isolated, visible } = await import(load('words.js'));
export const { listOf, sendMissing } = await import(load('changes.js'));
export const { addressOf, fileNames, kindOf, textOf } = await import(load('markup.js'));
export const { choices, closed, filesOf, namesBeside, pageForFrame, withNames, withPictures } =
  await import(load('preview.js'));
export const { describeLead, leadsOf, newLeads, refreshesTo } = await import(load('leads.js'));
export const { readZip } = await import(load('unzip.js'));

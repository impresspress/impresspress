// The page's modules, as Node can load them: they are `.js` files, and no
// package.json beside them says that those are modules here.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const assets = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (name) => fs.readFileSync(path.join(assets, name), 'utf8');
const asModule = (source) => `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;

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

const secrets = asModule(read('secrets.js'));
const messages = asModule(read('messages.js'));
export const { fingerprint, make } = await import(secrets);
export const { letterTo, messagesFrom, showMessages, whenSent } = await import(messages);
export const { describe, start, takeCode } = await import(
  asModule(
    read('site.js')
      .replace("'./secrets.js'", JSON.stringify(secrets))
      .replace("'./messages.js'", JSON.stringify(messages)),
  )
);

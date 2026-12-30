// The page's modules, as Node can load them: they are `.js` files, and no
// package.json beside them says that those are modules here.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const assets = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (name) => fs.readFileSync(path.join(assets, name), 'utf8');
const asModule = (source) =>
  `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;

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
export const { listOf, sendMissing } = await import(load('changes.js'));

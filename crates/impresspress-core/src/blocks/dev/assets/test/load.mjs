// The modules of the pages about going online, that open a zip and that take a site
// which is online, as Node can load them: they are `.js` files, and no package.json
// beside them says that those are modules here.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const assets = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
// Those that read a zip and take pages are not of these pages alone.
const shared = path.join(assets, '../../../ui/assets');

const urls = new Map();
/** The address of the script `name`, whose imports are loaded before it. */
function load(name) {
  if (!urls.has(name)) {
    const from = ['unzip.js', 'incoming.js'].includes(name) ? shared : assets;
    const source = fs.readFileSync(path.join(from, name), 'utf8');
    const linked = source.replace(
      /from '\.\/([a-z]+\.js)'/g,
      (_, other) => `from ${JSON.stringify(load(other))}`,
    );
    urls.set(name, `data:text/javascript;base64,${Buffer.from(linked).toString('base64')}`);
  }
  return urls.get(name);
}

export const { hostToRead, isOnThisComputer, siteAddress, withoutSecrets } = await import(
  load('address.js')
);
export const { handOver } = await import(load('handover.js'));
export const { start } = await import(load('online.js'));
export const { start: startOpen } = await import(load('open.js'));
export const { start: startChange } = await import(load('change.js'));

/** Let everything run that waits for nothing from outside. */
export const settle = () => new Promise((resolve) => setImmediate(resolve));

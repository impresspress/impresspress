// The modules of the page about going online, as Node can load them: they are
// `.js` files, and no package.json beside them says that those are modules here.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const assets = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
// The one that opens a zip is not of this page alone.
const shared = path.join(assets, '../../../ui/assets');

const urls = new Map();
/** The address of the script `name`, whose imports are loaded before it. */
function load(name) {
  if (!urls.has(name)) {
    const source = fs.readFileSync(path.join(name === 'unzip.js' ? shared : assets, name), 'utf8');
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

/** Let everything run that waits for nothing from outside. */
export const settle = () => new Promise((resolve) => setImmediate(resolve));

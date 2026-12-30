// The page's modules, as Node can load them: they are `.js` files, and no
// package.json beside them says that those are modules here.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const assets = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (name) => fs.readFileSync(path.join(assets, name), 'utf8');
const asModule = (source) =>
  `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;

const secrets = asModule(read('secrets.js'));
export const { fingerprint, make } = await import(secrets);
const incoming = asModule(read('incoming.js'));
export const { takeFiles } = await import(incoming);
const withSecrets = (name) => read(name).replace("'./secrets.js'", JSON.stringify(secrets));
const changes = asModule(withSecrets('changes.js'));
export const { listOf, sendMissing } = await import(changes);
export const { describe, start, takeCode } = await import(
  asModule(
    withSecrets('site.js')
      .replace("'./changes.js'", JSON.stringify(changes))
      .replace("'./incoming.js'", JSON.stringify(incoming)),
  )
);

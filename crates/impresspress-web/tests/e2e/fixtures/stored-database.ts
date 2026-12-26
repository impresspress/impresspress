import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { type Page } from '@playwright/test';

/**
 * The app's database as it lies in this browser's storage, for the specs that
 * change it from outside or read what is in it. Only while no worker of the
 * app runs (`stopWorkers`): a running one holds its own copy and writes it
 * back.
 */

export const DATABASE = 'impresspress.db';

const VENDOR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../pkg/vendor');

/** The bytes of the stored database, base64. */
export async function databaseBytes(page: Page): Promise<string> {
  return page.evaluate(async (name) => {
    const root = await navigator.storage.getDirectory();
    const file = await (await root.getFileHandle(name)).getFile();
    const url = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result as string);
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });
    return url.slice(url.indexOf(',') + 1);
  }, DATABASE);
}

/**
 * Run `sql` on the stored database, with the SQLite the app itself ships, and
 * return the rows of the last statement that has any. What it changes is
 * stored.
 */
export async function onTheDatabase(page: Page, sql: string): Promise<unknown[][]> {
  const [script, wasm] = await Promise.all([
    readFile(path.join(VENDOR, 'sql-wasm-esm.js'), 'utf8'),
    readFile(path.join(VENDOR, 'sql-wasm.wasm'), 'base64'),
  ]);
  // On a page of its own: one of the app's would ask the app's worker for
  // these two files, and that would start it.
  const bench = await page.context().newPage();
  try {
    const { rows, after } = await bench.evaluate(
      async ({ script, wasm, before, sql }) => {
        const bytes = (text: string) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
        const url = URL.createObjectURL(new Blob([script], { type: 'text/javascript' }));
        const { default: initSqlJs } = await import(url);
        const SQL = await initSqlJs({ wasmBinary: bytes(wasm) });
        const db = new SQL.Database(bytes(before));
        const rows = db.exec(sql).at(-1)?.values ?? [];
        let after = '';
        for (const byte of db.export() as Uint8Array) after += String.fromCharCode(byte);
        return { rows, after: btoa(after) };
      },
      { script, wasm, before: await databaseBytes(page), sql },
    );
    await page.evaluate(
      async ({ name, after }) => {
        const root = await navigator.storage.getDirectory();
        const writable = await (await root.getFileHandle(name)).createWritable();
        await writable.write(Uint8Array.from(atob(after), (c) => c.charCodeAt(0)));
        await writable.close();
      },
      { name: DATABASE, after },
    );
    return rows;
  } finally {
    await bench.close();
  }
}

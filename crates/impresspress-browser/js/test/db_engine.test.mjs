// Run with: node --import ./js/test/node-hooks.mjs --test js/test/db_engine.test.mjs
//
// The worker keeps its own copy of the database engine and hands it over;
// `dbInit` must use that one and fetch none. A file of its own: sql.js loads
// its engine once per process.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { dbInit, dbQueryRaw } from '../bridge.js';
import { installMemoryOpfs } from './memory_opfs.mjs';

test('the database engine is the one the worker hands over', async (t) => {
    installMemoryOpfs();
    const vendored = new URL('../../../impresspress-bundle/assets/vendor/sql-wasm.wasm', import.meta.url);
    const engine = new Uint8Array(await readFile(vendored)).buffer;
    globalThis.__impresspressDatabaseEngine = engine;
    const instantiate = t.mock.method(WebAssembly, 'instantiate');

    await dbInit();

    assert.deepEqual(dbQueryRaw('SELECT 1', []).values, [[1]]);
    const [loaded] = instantiate.mock.calls[0].arguments;
    assert.equal(loaded.buffer ?? loaded, engine);
});

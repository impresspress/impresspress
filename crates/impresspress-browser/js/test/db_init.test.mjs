// Run with: node --import ./js/test/node-hooks.mjs --test js/test/db_init.test.mjs
// (see node-hooks.mjs's header comment for why the --import hook is needed).
//
// `dbInit` opens the database stored in OPFS. Only a file that does not exist
// (`getFileHandle` rejecting with `NotFoundError`) means a first run, which
// opens an empty database — and only where none was saved before: that one is
// missing, and the start stops (`DatabaseMissing`). Any other failure to read
// it rejects with an error named `DatabaseUnreadable` and leaves no database
// open. Treating every failure as "no file yet" turned a transient read error
// into a wipe: boot opened an empty database, migrated it, and the flush that
// followed wrote it over the user's data with `createWritable()`.
//
// And what is saved stays saved when the browser has crashed before
// (`startNewBlock`): the second half of this file.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import initSqlJs from '/vendor/sql-wasm-esm.js';
import * as bridge from '../bridge.js';
import { crash, failCloseOn, failNextRead, full, installMemoryOpfs, logged, openAgain, settled } from './memory_opfs.mjs';

const { dbInit, dbExecRaw, dbFlush, dbQueryRaw } = bridge;
const DB_FILENAME = 'impresspress.db';
const SAVED_MARK = 'impresspress.saved';
const FILL = 'impresspress.fill-';
const BLOCK = 32 * 1024;

beforeEach(installMemoryOpfs);

const root = () => navigator.storage.getDirectory();
/** The bytes of every file in the root, by its name. */
async function files() {
    const all = {};
    for await (const [name, entry] of (await root()).entries()) {
        if (entry.kind === 'file') all[name] = new Uint8Array(await (await entry.getFile()).arrayBuffer());
    }
    return all;
}
const names = async () => Object.keys(await files()).sort();
async function remove(name) {
    await (await root()).removeEntry(name, { recursive: true });
}
async function empty(name) {
    const writable = await (await (await root()).getFileHandle(name, { create: true })).createWritable();
    await writable.close();
}
const text = (value) => new TextEncoder().encode(value);

let starts = 0;
/** The bridge of a worker that starts now. */
const start = async () => {
    starts += 1;
    return import(`../bridge.js?db=${starts}`);
};
const rows = ({ dbQueryRaw }) => dbQueryRaw('SELECT id FROM t ORDER BY id', []).values.flat();
const tables = () => dbQueryRaw("SELECT name FROM sqlite_master WHERE type = 'table'", []).values;
const rejection = (started) =>
    started.then(
        () => assert.fail('dbInit resolved'),
        (e) => e,
    );

/** A database with one row, saved. */
async function saved({ dbInit, dbExecRaw, dbFlush } = bridge) {
    await dbInit();
    dbExecRaw('CREATE TABLE t (id TEXT PRIMARY KEY)', []);
    dbExecRaw("INSERT INTO t (id) VALUES ('kept')", []);
    await dbFlush();
}

// **Fails with the old `catch (_e) {}`**: `dbInit` resolves on an empty
// database, and the flush boot makes next writes it over the stored rows.
test('a file that could not be read is neither opened empty nor written over', async () => {
    await saved();
    const before = await files();

    failNextRead.set(DB_FILENAME, 'NotReadableError');
    const failure = await rejection(dbInit());
    assert.equal(failure.name, 'DatabaseUnreadable');
    assert.equal(failure.cause.name, 'NotReadableError');
    assert.match(String(failure), /^DatabaseUnreadable: .*NotReadableError/);

    // What boot does next: a flush. With no database open it writes nothing.
    const at = logged();
    await dbFlush();
    assert.equal(logged(), at, 'nothing is written');
    assert.deepEqual(await files(), before);

    // The next open reads the file, and the row is there.
    await dbInit();
    assert.deepEqual(rows(bridge), ['kept']);
});

// The browser reports a missing file as `NotFoundError` (the File System spec,
// and every engine): that alone is a first run.
test('no file yet is a first run: an empty database, saved and marked before anything else is stored', async () => {
    await dbInit();
    assert.deepEqual(tables(), []);
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
    assert.ok((await files())[DB_FILENAME].byteLength > 0, 'a file of no bytes would be no database');
    await dbInit();
    assert.deepEqual(tables(), []);
});

// Every other failure before the bytes reach sql.js is unreadable too: here,
// OPFS itself is unavailable.
test('an OPFS that cannot be opened is unreadable, not a first run', async () => {
    Object.defineProperty(globalThis.navigator, 'storage', {
        configurable: true,
        value: {
            async getDirectory() {
                throw new DOMException('storage is blocked', 'SecurityError');
            },
        },
    });
    const failure = await rejection(dbInit());
    assert.equal(failure.name, 'DatabaseUnreadable');
    assert.equal(failure.cause.name, 'SecurityError');
});

for (const [how, lose] of [
    ['is gone', () => remove(DB_FILENAME)],
    ['is empty', () => empty(DB_FILENAME)],
]) {
    for (const [what, other] of [
        ['the mark', async () => {}],
        ['a stored file', async () => {
            await bridge.storagePut('site', 'blog/a', text('a'), 'text/plain');
            await remove(SAVED_MARK);
        }],
    ]) {
        test(`a start stops and says so when the database ${how} and ${what} is there`, async () => {
            await saved();
            await other();
            await lose();
            const left = await files();
            const at = logged();

            const failure = await rejection(dbInit());
            assert.equal(failure.name, 'DatabaseMissing');
            assert.match(failure.message, /^What this app had saved in this browser is gone: /);
            assert.ok(failure.message.length <= 300, 'sw.js passes it on whole (CAUSE_MAX_CHARS)');

            await dbFlush();
            assert.equal(logged(), at, 'nothing is written');
            assert.deepEqual(await files(), left, 'what is still there stays');
        });
    }
}

test('empty folders and the files of another app do not say that a database was saved', async () => {
    const opfs = await root();
    await (await opfs.getDirectoryHandle('storage', { create: true })).getDirectoryHandle('site', { create: true });
    await opfs.getFileHandle('of-another-app.txt', { create: true });
    await (await opfs.getDirectoryHandle('elsewhere', { create: true })).getFileHandle('b', { create: true });
    await dbInit();
    assert.deepEqual(tables(), []);
});

test('reading makes no folder', async () => {
    const missing = (e) => e.name === 'NotFoundError';
    await assert.rejects(bridge.storageGet('site', 'a'), missing);
    await assert.rejects(bridge.storageGetStream('site', 'a'), missing);
    await assert.rejects(bridge.storageList('site', '', 0, 0), missing);
    assert.deepEqual(await bridge.storageListFolders(), []);
    await assert.rejects((await root()).getDirectoryHandle('storage'), missing);
});

// The steps of `eraseData` in the boot shell (`loader.js.tmpl`; its own tests
// pin their order): the mark, the database, the rest in any order, the mark.
const ERASING = 'impresspress.erasing';
const REST = ['storage', SAVED_MARK, 'of-another-app.txt'];
const ERASES = [REST, [...REST].reverse()].map((rest) => [`+${ERASING}`, DB_FILENAME, ...rest, ERASING]);
for (const steps of ERASES) {
    for (let done = 0; done <= steps.length; done++) {
        const last = done ? steps[done - 1] : 'nothing';
        test(`an erase that ends after "${last}" (${steps[2]} first) is followed by a start without a question`, async () => {
            await saved();
            await bridge.storagePut('site', 'blog/a', text('a'), 'text/plain');
            await (await root()).getFileHandle('of-another-app.txt', { create: true });
            for (const step of steps.slice(0, done)) {
                if (step.startsWith('+')) await (await root()).getFileHandle(step.slice(1), { create: true });
                else await remove(step);
            }

            await dbInit();
            // Before the database is gone nothing is, and it all stays.
            const kept = done < 2;
            assert.deepEqual(tables().flat(), kept ? ['t'] : []);
            assert.deepEqual(await bridge.storageListFolders(), kept ? ['site'] : []);
            assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK, ...(kept ? ['of-another-app.txt'] : [])].sort());

            // What is stored from now on is nobody's to erase.
            dbExecRaw('CREATE TABLE since (id TEXT)', []);
            await dbFlush();
            await bridge.storagePut('site', 'since', text('b'), 'text/plain');
            await (await start()).dbInit();
            await dbInit();
            assert.ok(tables().flat().includes('since'));
            assert.ok((await bridge.storageList('site', '', 0, 0)).keys.includes('since'));
        });
    }
}

test('a database that an erase could not remove, or that was saved since, is kept', async () => {
    await saved();
    await remove(SAVED_MARK);
    await (await root()).getFileHandle(ERASING, { create: true });
    await dbInit();
    assert.deepEqual(rows(bridge), ['kept']);
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
});

test('a file that an erase could not remove does not stop the app, now or later', async () => {
    await saved();
    await bridge.storagePut('site', 'open', text('a'), 'text/plain');
    await (await root()).getFileHandle(ERASING, { create: true });
    await remove(DB_FILENAME);
    const folder = await (await (await root()).getDirectoryHandle('storage')).getDirectoryHandle('site');
    const writable = await (await folder.getFileHandle('open')).createWritable();
    await dbInit();
    assert.deepEqual(tables(), []);
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
    await writable.abort();
    await dbInit();
    assert.deepEqual(tables(), []);
});

test('an erase stays unfinished until the new database is saved', async () => {
    await saved();
    await bridge.storagePut('site', 'a', text('a'), 'text/plain');
    await (await root()).getFileHandle(ERASING, { create: true });
    await remove(DB_FILENAME);
    failCloseOn.add(DB_FILENAME);
    await dbInit();
    assert.ok((await names()).includes(ERASING));
    failCloseOn.clear();
    await dbInit();
    assert.deepEqual(tables(), []);
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
});

test('after everything is erased the next start is a first run', async () => {
    await saved();
    await remove(DB_FILENAME);
    await remove(SAVED_MARK);
    await dbInit();
    assert.deepEqual(tables(), []);
});

test('a mark that cannot be made fails neither the save nor the start, and the next save makes it', async () => {
    full.refuses = (name) => name === SAVED_MARK;
    await saved();
    await dbInit();
    assert.deepEqual(rows(bridge), ['kept']);
    assert.deepEqual(await names(), [DB_FILENAME]);
    full.refuses = null;
    await dbFlush();
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
});

test('a save that fails at the start does not fail the start', async () => {
    failCloseOn.add(DB_FILENAME);
    await dbInit();
    assert.equal((await names()).includes(SAVED_MARK), false);
    failCloseOn.clear();
    await dbFlush();
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
});

// ─── After a crash of the browser ────────────────────────────────────────────

/** A site in use, then a crash, and the browser started again. */
async function crashed() {
    await saved(await start());
    crash();
    openAgain();
}

/** The next start of the browser finds the database with these rows. */
async function expectKept(expected) {
    openAgain();
    const next = await start();
    await next.dbInit();
    assert.deepEqual(rows(next), expected);
    return next;
}

// What this file system loses, or the tests below would prove nothing.
test('what is written right behind a crash is gone at the next start of the browser', async () => {
    await crashed();
    const opfs = await root();
    await empty('written.txt');
    assert.ok(await opfs.getFileHandle('written.txt'));
    openAgain();
    await assert.rejects(opfs.getFileHandle('written.txt'), (e) => e.name === 'NotFoundError');
});

test('what is saved and stored after a crash is there at every later start', async () => {
    await crashed();
    const after = await start();
    await after.dbInit();
    after.dbExecRaw("INSERT INTO t (id) VALUES ('new')", []);
    await after.dbFlush();
    await after.storagePut('site', 'blog/a', text('a'), 'text/plain');
    const next = await expectKept(['kept', 'new']);
    assert.equal(new TextDecoder().decode((await next.storageGet('site', 'blog/a')).data), 'a');
    await expectKept(['kept', 'new']);
});

for (const [what, write] of [
    ['stored', (b) => b.storagePut('site', 'a', text('a'), 'text/plain')],
    ['uploaded', async (b) => {
        const id = await b.storagePutStreamStart('site', 'a');
        await b.storagePutStreamChunk(id, text('a'));
        await b.storagePutStreamFinish(id, 'text/plain');
    }],
    ['stored in a new folder', async (b) => {
        await b.storageCreateFolder('site');
        await b.storagePut('site', 'a', text('a'), 'text/plain');
    }],
]) {
    test(`a file ${what} first thing after a crash is there at the next start`, async () => {
        await crashed();
        const after = await start();
        await after.dbInit();
        await write(after);
        const next = await expectKept(['kept']);
        assert.deepEqual((await next.storageList('site', '', 0, 0)).keys, ['a']);
    });
}

test('a file removed first thing after a crash stays removed, as does its folder', async () => {
    const before = await start();
    await saved(before);
    await before.storagePut('site', 'a', text('a'), 'text/plain');
    crash();
    openAgain();
    const after = await start();
    await after.dbInit();
    await after.storageDeleteFolder('site');
    const next = await expectKept(['kept']);
    assert.deepEqual(await next.storageListFolders(), []);
});

/** Web Locks between the workers of these tests, one at a time in the order asked. */
function installLocks() {
    let last = Promise.resolve();
    navigator.locks = {
        request(name, work) {
            const turn = last.then(work);
            last = turn.catch(() => {});
            return turn;
        },
    };
}

/**
 * Run `other` at the `n`th step that a start takes in the root, before that step.
 *
 * @returns {Promise<boolean>} whether the start took so many
 */
async function interleave(n, other, startIt) {
    const opfs = await root();
    const own = { getFileHandle: opfs.getFileHandle, getDirectoryHandle: opfs.getDirectoryHandle, removeEntry: opfs.removeEntry };
    let step = 0;
    let running = null;
    for (const [name, call] of Object.entries(own)) {
        opfs[name] = async (...args) => {
            if (running === null && ++step === n) {
                // The other worker's own steps are not counted.
                running = other();
                // One that waits for its turn cannot be waited for here.
                await Promise.race([running, settled()]);
            }
            return call(...args);
        };
    }
    try {
        await startIt();
    } finally {
        Object.assign(opfs, own);
    }
    await running;
    return running !== null;
}

test('a start that is refused its turn is unreadable, and opens nothing', async () => {
    await saved();
    navigator.locks = {
        async request() { throw new DOMException('the locks are not available', 'InvalidStateError'); },
    };
    const next = await start();
    const failure = await rejection(next.dbInit());
    assert.equal(failure.name, 'DatabaseUnreadable');
    assert.equal(failure.cause.name, 'InvalidStateError');
    const at = logged();
    await next.dbFlush();
    assert.equal(logged(), at, 'nothing is written');
});

test('what stops a start in its turn is reported by its own name', async () => {
    await saved();
    installLocks();
    failNextRead.set(DB_FILENAME, 'NotReadableError');
    const unreadable = await rejection(dbInit());
    assert.equal(unreadable.name, 'DatabaseUnreadable');
    assert.equal(unreadable.cause.name, 'NotReadableError');
    await remove(DB_FILENAME);
    assert.equal((await rejection(dbInit())).name, 'DatabaseMissing');
});

test('a database that sql.js has no memory for is unreadable', async (t) => {
    await saved();
    // The one that bridge.js gets: sql.js loads once.
    const { Database } = await initSqlJs();
    const run = t.mock.method(Database.prototype, 'create_function', () => {
        throw new RangeError('Array buffer allocation failed');
    });
    const failure = await rejection(dbInit());
    run.mock.restore();
    assert.equal(failure.name, 'DatabaseUnreadable');
    assert.equal(failure.cause.name, 'RangeError');
    await dbInit();
    assert.deepEqual(rows(bridge), ['kept']);
});

for (const [what, before] of [
    ['with nothing stored', async () => {}],
    ['after an erase that was cut short', async () => {
        await saved(await start());
        await (await root()).getFileHandle(ERASING, { create: true });
        await remove(DB_FILENAME);
    }],
]) {
    test(`two workers that start at once ${what} both start, and what one stores stays`, async () => {
        let steps = 0;
        for (let n = 1, reached = true; reached; n++, steps++) {
            assert.ok(n < 400, 'a start has an end');
            installMemoryOpfs();
            installLocks();
            await before();
            const [slow, quick] = [await start(), await start()];
            reached = await interleave(
                n,
                async () => {
                    await saved(quick);
                    await quick.storagePut('site', 'a', text('a'), 'text/plain');
                },
                () => slow.dbInit(),
            );
            if (!reached) break;
            const next = await start();
            await next.dbInit();
            assert.deepEqual(rows(next), ['kept'], `step ${n}`);
            assert.deepEqual((await next.storageList('site', '', 0, 0)).keys, ['a'], `step ${n}`);
        }
        assert.ok(steps > 5, `${steps} steps`);
    });
}

test('a database that is saved while a start looks for it is not called missing', async () => {
    // By a worker of an earlier version, which does not take turns.
    for (let n = 1, reached = true; reached; n++) {
        installMemoryOpfs();
        const [slow, earlier] = [await start(), await start()];
        reached = await interleave(
            n,
            async () => {
                await earlier.dbInit();
                await earlier.storagePut('site', 'a', text('a'), 'text/plain');
            },
            () => slow.dbInit(),
        );
    }
});

test('two workers that start at once after a crash both keep what they store', async () => {
    await crashed();
    const both = await Promise.all([start(), start()]);
    await Promise.all(both.map((b) => b.dbInit()));
    await Promise.all(both.map((b, i) => b.storagePut('site', `${i}`, text('a'), 'text/plain')));
    const next = await expectKept(['kept']);
    assert.deepEqual((await next.storageList('site', '', 0, 0)).keys, ['0', '1']);
});

// Chromium refuses to make a name that is just being removed.
test('two workers never prepare with the same names', async () => {
    const opfs = await root();
    const { getFileHandle } = opfs;
    const made = [];
    opfs.getFileHandle = (name, options) => {
        if (name.startsWith(FILL)) made.push(name);
        return getFileHandle(name, options);
    };
    for (const b of [await start(), await start()]) await b.storageCreateFolder('site');
    assert.ok(made.length > 0);
    assert.equal(new Set(made).size, made.length);
});

test('a name that another worker has cleaned up already does not fail the preparation', async () => {
    const opfs = await root();
    const { removeEntry } = opfs;
    opfs.removeEntry = async (name, options) => {
        if (name.startsWith(FILL)) await removeEntry(name);
        return removeEntry(name, options);
    };
    await dbInit();
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
});

test('the preparation writes more than a block, once a worker, and leaves no name', async () => {
    await saved();
    const again = await start();
    await again.dbInit();
    let at = logged();
    await again.storagePut('site', 'a', text('a'), 'text/plain');
    assert.ok(logged() - at > BLOCK, `${logged() - at} bytes`);
    at = logged();
    await again.storagePut('site', 'b', text('b'), 'text/plain');
    assert.ok(logged() - at < 3000, `${logged() - at} bytes`);
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
});

test('a start that writes nothing prepares nothing', async () => {
    await saved();
    const at = logged();
    const again = await start();
    await again.dbInit();
    assert.deepEqual(rows(again), ['kept']);
    assert.equal(logged(), at);
});

test('names that a preparation cut short has left are removed by the next one', async () => {
    await saved();
    const opfs = await root();
    for (const i of [1, 2]) await opfs.getFileHandle(`${FILL}left-${i}`, { create: true });
    const next = await start();
    await next.dbInit();
    await next.storageCreateFolder('site');
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
});

test('a preparation that fails is done before the next write, and only then is the database marked', async () => {
    crash();
    openAgain();
    full.refuses = (name) => name.startsWith(FILL);
    await saved();
    assert.deepEqual(await names(), [DB_FILENAME], 'saved, but it may not stay');
    full.refuses = null;
    await dbFlush();
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
    await expectKept(['kept']);
});

test('a database that an earlier version saved after a crash is saved again, marked, and stays', async () => {
    await saved(await start());
    await remove(SAVED_MARK);
    crash();
    openAgain();
    // The earlier version's save, which prepared nothing.
    const bytes = (await files())[DB_FILENAME];
    const writable = await (await (await root()).getFileHandle(DB_FILENAME)).createWritable();
    await writable.write(bytes);
    await writable.close();

    await (await start()).dbInit();
    assert.deepEqual(await names(), [DB_FILENAME, SAVED_MARK]);
    await expectKept(['kept']);
});

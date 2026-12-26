// Run with: node --import ./js/test/node-hooks.mjs --test js/test/storage_turns.test.mjs
// (see node-hooks.mjs's header comment for why the --import hook is needed).
//
// The worker answers several requests at once. What one of them asks of a
// stored file finds the file whole, whatever another one is doing to it or to
// its folder: bridge.js lets its storage calls take turns.
//
// Most tests hold one step of the browser's open, as a slow disk would, ask for
// something else meanwhile, and let the step go on.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import {
    _turns,
    readerCancel,
    removeLeftSwapFiles,
    storageCreateFolder,
    storageDelete,
    storageDeleteFolder,
    storageGet,
    storageGetStream,
    storageList,
    storageListFolders,
    storagePut,
    storagePutStreamAbort,
    storagePutStreamChunk,
    storagePutStreamFinish,
    storagePutStreamStart,
} from '../bridge.js';
import { endBrowser, failCloseOn, failNextOpen, failNextRemove, hold, installMemoryOpfs, logged, settled, webkit } from './memory_opfs.mjs';

beforeEach(installMemoryOpfs);

const bytes = (text) => new TextEncoder().encode(text);
const put = (folder, key, text) => storagePut(folder, key, bytes(text), 'text/plain');
const upload = async (folder, key, text) => {
    const id = await storagePutStreamStart(folder, key);
    await storagePutStreamChunk(id, bytes(text));
    await storagePutStreamFinish(id, 'text/plain');
};
const read = async (folder, key) => new TextDecoder().decode((await storageGet(folder, key)).data);
/** What a listing shows: the size of every object, by its key. */
const listed = async (folder, bridge = { storageList }) => {
    const { keys, sizes, total } = await bridge.storageList(folder, '', 0, 0);
    assert.equal(total, keys.length);
    return Object.fromEntries(keys.map((key, i) => [key, sizes[i]]));
};

let starts = 0;
/**
 * End the browser, in the middle of whatever it is doing, and answer the bridge
 * of its next start. It finds the same files.
 */
const restart = () => {
    endBrowser();
    starts += 1;
    return import(`../bridge.js?start=${starts}`);
};

// ─── One file ────────────────────────────────────────────────────────────────

const ASKING = [
    ['a read', () => read('site', 'blog/a'), 'the new one'],
    // OPFS has one file for both.
    ["a read by the file's other name", () => read('site/blog', 'a'), 'the new one'],
    ['the start of a download', async () => (await storageGetStream('site', 'blog/a')).meta.size, 11],
    ['a listing', () => listed('site'), { 'blog/a': 11, 'blog/b': 1 }],
];

for (const [what, ask, answer] of ASKING) {
    test(`${what} during a write of the file finds what was written`, async () => {
        await put('site', 'blog/a', 'old');
        await put('site', 'blog/b', 'b');
        const goOn = hold('commit', 'a');
        const written = put('site', 'blog/a', 'the new one');
        await settled();
        const asked = ask();
        await settled();
        goOn();
        assert.deepEqual(await asked, answer);
        await written;
    });

    test(`${what} during the end of an upload of the file finds what was uploaded`, async () => {
        await put('site', 'blog/a', 'old');
        await put('site', 'blog/b', 'b');
        const id = await storagePutStreamStart('site', 'blog/a');
        await storagePutStreamChunk(id, bytes('the new one'));
        const goOn = hold('commit', 'a');
        const finished = storagePutStreamFinish(id, 'text/plain');
        await settled();
        const asked = ask();
        await settled();
        goOn();
        assert.deepEqual(await asked, answer);
        await finished;
    });
}

test('reads that came before a write find the version they came for', async () => {
    await put('site', 'a', 'old');
    const goOn = hold('read', 'a');
    const slow = read('site', 'a');
    await settled();
    const quick = read('site', 'a');
    const written = put('site', 'a', 'new');
    await settled();
    goOn();
    assert.deepEqual(await Promise.all([slow, quick]), ['old', 'old']);
    await written;
    assert.equal(await read('site', 'a'), 'new');
});

test('a listing that has seen a file before its write finds what was written', async () => {
    await put('site', 'a', 'old');
    await put('site', 'blog/b', 'b');
    const walkOn = hold('list', 'blog');
    const asked = listed('site');
    await settled();
    const goOn = hold('commit', 'a');
    const written = put('site', 'a', 'the new one');
    await settled();
    walkOn();
    await settled();
    goOn();
    assert.deepEqual(await asked, { a: 11, 'blog/b': 1 });
    await written;
});

test('a write that fails does not stop what was asked for after it', async () => {
    await put('site', 'a', 'old');
    failCloseOn.add('a');
    const failed = put('site', 'a', 'new');
    const asked = read('site', 'a');
    await assert.rejects(failed, { name: 'QuotaExceededError' });
    assert.equal(await asked, 'old');
});

// ─── Who does not wait ───────────────────────────────────────────────────────
//
// A turn that is waited for in vain leaves the test's promise pending, which
// Node reports as a failure.

test('reads of one file run side by side', async () => {
    await put('site', 'a', 'a');
    const goOn = hold('read', 'a');
    const first = read('site', 'a');
    await settled();
    assert.equal(await read('site', 'a'), 'a');
    assert.equal((await storageGetStream('site', 'a')).meta.size, 1);
    goOn();
    assert.equal(await first, 'a');
});

test('different files are written and read side by side', async () => {
    await put('site', 'b', 'old');
    const goOn = hold('commit', 'a');
    const written = put('site', 'a', 'a');
    await settled();
    assert.equal(await read('site', 'b'), 'old');
    await put('site', 'b', 'new');
    await upload('site', 'c', 'c');
    goOn();
    await written;
});

// Whoever sends an upload or reads a download may be slow, or stop.
test('an upload whose body never ends holds nobody up', async () => {
    await put('site', 'a', 'old');
    await put('site', 'blog/b', 'b');
    await put('elsewhere', 'c', 'c');
    const id = await storagePutStreamStart('site', 'a');
    await storagePutStreamChunk(id, bytes('half of'));

    assert.equal(await read('site', 'a'), 'old');
    await put('site', 'd', 'd');
    await storageDelete('site', 'blog/b');
    await storageDeleteFolder('elsewhere');
    assert.deepEqual(await listed('site'), { a: 3, d: 1 });
});

test('a folder that an upload arrives in is not removed, and the upload ends well', async () => {
    const id = await storagePutStreamStart('site', 'a');
    await storagePutStreamChunk(id, bytes('half of '));
    await assert.rejects(storageDeleteFolder('site'), { name: 'NoModificationAllowedError' });
    await storagePutStreamChunk(id, bytes('it'));
    await storagePutStreamFinish(id, 'text/plain');
    assert.equal(await read('site', 'a'), 'half of it');
});

for (const [what, stored] of [['an object', 'stored'], ['an empty object', '']]) {
    test(`an upload that breaks off leaves ${what} that was stored in the meantime`, async () => {
        const id = await storagePutStreamStart('site', 'a');
        await storagePutStreamChunk(id, bytes('half of'));
        await put('site', 'a', stored);
        await storagePutStreamAbort(id);
        assert.equal(await read('site', 'a'), stored);
    });
}

test('an upload that ends after an object was stored under its new name is an overwrite', async () => {
    const id = await storagePutStreamStart('site', 'a');
    await storagePutStreamChunk(id, bytes('uploaded'));
    await put('site', 'a', 'stored');
    failCloseOn.add('a.__meta__');
    await assert.rejects(storagePutStreamFinish(id, 'text/plain'), { name: 'QuotaExceededError' });
    assert.equal(await read('site', 'a'), 'uploaded');
});

test('an upload that breaks off leaves an object that was stored while it started', async () => {
    const goOn = hold('remove', 'a.__meta__');
    const started = storagePutStreamStart('site', 'a');
    await settled();
    const written = put('site', 'a', 'stored');
    await settled();
    goOn();
    await written;
    await storagePutStreamAbort(await started);
    assert.equal(await read('site', 'a'), 'stored');
});

test('an upload that breaks off leaves nothing of a removal that was cut short', async () => {
    await put('site', 'a', 'old');
    const first = await restart();
    hold('remove', 'a.__meta__');
    first.storageDelete('site', 'a');
    await settled();

    const next = await restart();
    const id = await next.storagePutStreamStart('site', 'a');
    await next.storagePutStreamChunk(id, bytes('half of'));
    await next.storagePutStreamAbort(id);
    assert.deepEqual(await listed('site', next), {});
    await assert.rejects(next.storageGet('site', 'a'), { name: 'NotFoundError' });
});

test('a download that nobody reads holds nobody up', async () => {
    await put('site', 'a', 'old');
    const { stream_id } = await storageGetStream('site', 'a');

    await put('site', 'a', 'new');
    assert.equal(await read('site', 'a'), 'new');
    await storageDelete('site', 'a');
    assert.deepEqual(await listed('site'), {});
    await readerCancel(stream_id);
});

// ─── Removals ────────────────────────────────────────────────────────────────

for (const [stored, store] of [['written', put], ['uploaded', upload]]) {
    test(`a file ${stored} into a folder that a removal would empty is there`, async () => {
        await put('site', 'blog/old', 'old');
        const goOn = hold('open', 'new');
        const written = store('site', 'blog/new', 'new');
        await settled();
        const removed = storageDelete('site', 'blog/old');
        await settled();
        goOn();
        await Promise.all([written, removed]);
        assert.equal(await read('site', 'blog/new'), 'new');
        assert.deepEqual(await listed('site'), { 'blog/new': 3 });
    });

    test(`a folder is removed after what was being ${stored} into it`, async () => {
        await put('site', 'a', 'a');
        const goOn = hold('commit', 'b');
        const written = store('site', 'b', 'b');
        await settled();
        const removed = storageDeleteFolder('site');
        await settled();
        goOn();
        await Promise.all([written, removed]);
        await assert.rejects(listed('site'), { name: 'NotFoundError' });
    });
}

for (const [what, open] of [['a read', storageGet], ['the start of a download', storageGetStream]]) {
    test(`${what} that came before the removal of its file finds the file and its type`, async () => {
        await put('site', 'a', 'a');
        const goOn = hold('read', 'a.__meta__');
        const asked = open('site', 'a');
        await settled();
        const removed = storageDelete('site', 'a');
        await settled();
        goOn();
        assert.deepEqual((await asked).meta, { content_type: 'text/plain', size: 1 });
        await removed;
    });
}

test('a file written after its folder is removed is there', async () => {
    await put('site', 'a', 'old');
    const goOn = hold('remove', 'site');
    const removed = storageDeleteFolder('site');
    await settled();
    const written = put('site', 'a', 'new');
    await settled();
    goOn();
    await Promise.all([removed, written]);
    assert.equal(await read('site', 'a'), 'new');
});

test('a listing that came before a removal finds everything that was there', async () => {
    await put('site', 'a', 'a');
    await put('site', 'blog/b', 'b');
    const goOn = hold('list', 'blog');
    const asked = listed('site');
    await settled();
    const removed = storageDelete('site', 'blog/b');
    await settled();
    goOn();
    assert.deepEqual(await asked, { a: 1, 'blog/b': 1 });
    await removed;
    assert.deepEqual(await listed('site'), { a: 1 });
});

test('the list of the folders names none that is being removed', async () => {
    await put('site', 'a', 'a');
    await put('elsewhere', 'b', 'b');
    const goOn = hold('remove', 'site');
    const removed = storageDeleteFolder('site');
    await settled();
    const asked = storageListFolders();
    await settled();
    goOn();
    assert.deepEqual(await asked, ['elsewhere']);
    await removed;
});

test('a folder made after its parent is removed is there', async () => {
    await put('site', 'a', 'a');
    const goOn = hold('remove', 'site');
    const removed = storageDeleteFolder('site');
    await settled();
    const made = storageCreateFolder('site/blog');
    await settled();
    goOn();
    await Promise.all([removed, made]);
    assert.deepEqual(await listed('site/blog'), {});
});

// ─── The rest ────────────────────────────────────────────────────────────────

test('a listing shows the files of the app, and none that the browser keeps beside them', async () => {
    await put('site', 'a', 'a');
    await put('site', 'a.crswap', 'an object');
    await storagePutStreamStart('site', 'a');
    await storagePutStreamStart('site', 'a');
    assert.deepEqual(await listed('site'), { a: 1, 'a.crswap': 9 });
});

test('a listing during the write of the metadata of a file shows the file alone', async () => {
    const goOn = hold('commit', 'a.__meta__');
    const written = put('site', 'a', 'a');
    await settled();
    const asked = listed('site');
    await settled();
    goOn();
    assert.deepEqual(await asked, { a: 1 });
    await written;
});

test('what is left when the browser ends during a write is listed, and can be removed', async () => {
    const first = await restart();
    await first.storagePutStreamStart('site', 'blog/a');
    hold('commit', 'b.__meta__');
    first.storagePut('site', 'blog/b', bytes('b'), 'text/plain');
    await settled();

    const next = await restart();
    const left = { 'blog/a': 0, 'blog/a.crswap': 0, 'blog/b': 1, 'blog/b.__meta__.crswap': 0 };
    assert.deepEqual(await listed('site', next), left);
    for (const key of Object.keys(left)) await next.storageDelete('site', key);
    assert.deepEqual(await listed('site', next), {});
    // With the last of them its folder is gone, and the name is free.
    await next.storagePut('site', 'blog', bytes('a page'), 'text/plain');
});

test('what is left of a write is listed beside the next write of the file, too', async () => {
    await put('site', 'a', 'old');
    const first = await restart();
    await first.storagePutStreamStart('site', 'a');

    const next = await restart();
    const goOn = hold('commit', 'a');
    const written = next.storagePut('site', 'a', bytes('new'), 'text/plain');
    await settled();
    const asked = listed('site', next);
    await settled();
    goOn();
    assert.deepEqual(await asked, { a: 3, 'a.crswap': 0 });
    await written;
});

/** Every file there is, by its path. */
const allFiles = async () => {
    const files = [];
    const walk = async (dir, path) => {
        for await (const [name, entry] of dir.entries()) {
            if (entry.kind === 'directory') await walk(entry, `${path}${name}/`);
            else files.push(path + name);
        }
    };
    await walk(await navigator.storage.getDirectory(), '');
    return files.sort();
};
/** Begin to write `name` beside the database, and end the browser. */
const breakOff = async (name) => {
    const root = await navigator.storage.getDirectory();
    await (await root.getFileHandle(name, { create: true })).createWritable();
    endBrowser();
};

test('what is left when the browser ends during a write is removed at the next start', async () => {
    const first = await restart();
    await first.storagePut('site', 'blog/a', bytes('a'), 'text/plain');
    await first.storagePutStreamStart('site', 'blog/a');
    await first.storagePutStreamStart('site', 'blog/a');
    await first.storagePut('site', 'blog/b', bytes('b'), 'text/plain');
    hold('commit', 'b.__meta__');
    first.storagePut('site', 'blog/b', bytes('new'), 'text/plain');
    await settled();
    await breakOff('impresspress.db');
    await breakOff('impresspress.db');
    await breakOff('somebody-elses');

    const next = await restart();
    let at = logged();
    await next.removeLeftSwapFiles();
    assert.ok(logged() - at > 32 * 1024, 'the storage is prepared before the first removal');
    at = logged();
    await next.removeLeftSwapFiles();
    assert.equal(logged(), at, 'nothing is written where nothing is left');
    assert.deepEqual(await allFiles(), [
        'impresspress.db',
        'somebody-elses',
        'somebody-elses.crswap',
        'storage/site/blog/a',
        'storage/site/blog/a.__meta__',
        'storage/site/blog/b',
        'storage/site/blog/b.__meta__',
    ]);
});

test('an object called like a swap file is kept, also while it is written', async () => {
    await put('site', 'a.crswap', 'an object');
    const goOn = hold('open', 'b.crswap.__meta__');
    const written = put('site', 'b.crswap', 'another');
    const arriving = await storagePutStreamStart('site', 'c.crswap');
    await settled();
    const removed = removeLeftSwapFiles();
    await settled();
    goOn();
    await Promise.all([written, removed]);
    await storagePutStreamChunk(arriving, bytes('a third'));
    await storagePutStreamFinish(arriving, 'text/plain');
    assert.deepEqual(await listed('site'), { 'a.crswap': 9, 'b.crswap': 7, 'c.crswap': 7 });
});

for (const [stored, store] of [
    ['written', (bridge, key, text) => bridge.storagePut('site', key, bytes(text), 'text/plain')],
    ['uploaded', async (bridge, key, text) => {
        const id = await bridge.storagePutStreamStart('site', key);
        await bridge.storagePutStreamChunk(id, bytes(text));
        await bridge.storagePutStreamFinish(id, 'text/plain');
    }],
]) {
    test(`an object called like a swap file is kept while another worker has just ${stored} it`, async () => {
        const other = await import('../bridge.js?another-worker');
        const goOn = hold('open', 'a.crswap.__meta__');
        const written = store(other, 'a.crswap', 'an object');
        await settled();
        const removed = removeLeftSwapFiles();
        await settled();
        goOn();
        await Promise.all([written, removed]);
        assert.equal(await read('site', 'a.crswap'), 'an object');
    });
}

for (const [whose, importIt] of [
    ["this worker's", () => import('../bridge.js')],
    ["another worker's", () => import('../bridge.js?another-worker')],
]) {
    test(`an upload called like a swap file arrives whole where a file being written can be removed (${whose})`, async () => {
        webkit.removesWritten = true;
        const uploading = await importIt();
        const id = await uploading.storagePutStreamStart('site', 'blog/a.crswap');
        await uploading.storagePutStreamChunk(id, bytes('an '));
        await removeLeftSwapFiles();
        await uploading.storagePutStreamChunk(id, bytes('object'));
        await uploading.storagePutStreamFinish(id, 'text/plain');
        assert.equal(await read('site', 'blog/a.crswap'), 'an object');
    });
}

test('what such an upload that ended badly could not remove is tidied up', async () => {
    const id = await storagePutStreamStart('site', 'a.crswap');
    failCloseOn.add('a.crswap');
    failNextRemove.set('a.crswap', 'UnknownError');
    await assert.rejects(storagePutStreamFinish(id, 'text/plain'), { name: 'QuotaExceededError' });
    assert.deepEqual(await leftFiles(), ['storage/site/a.crswap']);
    await removeLeftSwapFiles();
    assert.deepEqual(await leftFiles(), []);
});

/** Leave these files, as a write that broke off leaves its swap file. */
const leave = async (...paths) => {
    for (const path of paths) {
        const names = path.split('/');
        let dir = await navigator.storage.getDirectory();
        for (const name of names.slice(0, -1)) dir = await dir.getDirectoryHandle(name, { create: true });
        await dir.getFileHandle(names.at(-1), { create: true });
    }
};
const leftFiles = async () => (await allFiles()).filter((name) => name.endsWith('.crswap'));

test('an object called like a swap file is kept when the browser does not say whether it is one', async () => {
    await put('site', 'a.crswap', 'an object');
    failNextOpen.set('a.crswap.__meta__', 'UnknownError');
    await assert.rejects(removeLeftSwapFiles(), { name: 'UnknownError' });
    assert.equal(await read('site', 'a.crswap'), 'an object');
});

test('a folder that goes, or a file, before its turn does not stop the tidying', async () => {
    // Read in the opposite order: `site/b`, then the two that are gone by then.
    await leave('storage/early/a.crswap', 'storage/site/a/a.crswap', 'storage/site/b/a.crswap', 'storage/site/b/b.crswap');
    const goOn = hold('list', 'b');
    const tidied = removeLeftSwapFiles();
    await settled();
    const removed = [storageDelete('site', 'b/a.crswap'), storageDeleteFolder('site/a')];
    await settled();
    assert.equal((await leftFiles()).length, 4, 'a removal waits for the folder that is being read');
    goOn();
    await Promise.all([tidied, ...removed]);
    assert.deepEqual(await leftFiles(), []);
});

test('a folder that is removed while it is tidied is gone', async () => {
    await leave('storage/site/a.crswap');
    const goOn = hold('remove', 'a.crswap');
    const tidied = removeLeftSwapFiles();
    await settled();
    const removed = storageDeleteFolder('site');
    await settled();
    goOn();
    await Promise.all([tidied, removed]);
    assert.deepEqual(await storageListFolders(), []);
});

test('a write that is under way keeps its swap file, and ends well', async () => {
    const upload = await storagePutStreamStart('site', 'a');
    await storagePutStreamChunk(upload, bytes('whole'));
    await removeLeftSwapFiles();
    assert.ok((await allFiles()).includes('storage/site/a.crswap'));
    await storagePutStreamFinish(upload, 'text/plain');
    assert.equal(await read('site', 'a'), 'whole');
});

test('a start without any files removes nothing and makes no folder', async () => {
    await removeLeftSwapFiles();
    assert.deepEqual(await Array.fromAsync((await navigator.storage.getDirectory()).entries()), []);
});

test('nothing is kept of the turns that are over', async () => {
    await put('site', 'a', 'a');
    failCloseOn.add('b');
    await Promise.allSettled([
        read('site', 'a'),
        put('site', 'a', 'new'),
        put('site', 'b', 'fails'),
        read('site', 'c'),
        listed('site'),
        storageDelete('site', 'a'),
    ]);
    await settled();
    assert.equal(_turns.size, 0);
});

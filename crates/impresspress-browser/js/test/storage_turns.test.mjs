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
    storageCreateFolder,
    storageDelete,
    storageDeleteFolder,
    storageGet,
    storageGetStream,
    storageList,
    storagePut,
    storagePutStreamAbort,
    storagePutStreamChunk,
    storagePutStreamFinish,
    storagePutStreamStart,
} from '../bridge.js';
import { failCloseOn, hold, installMemoryOpfs, settled } from './memory_opfs.mjs';

beforeEach(installMemoryOpfs);

const bytes = (text) => new TextEncoder().encode(text);
const put = (folder, key, text) => storagePut(folder, key, bytes(text), 'text/plain');
const read = async (folder, key) => new TextDecoder().decode((await storageGet(folder, key)).data);
/** What a listing shows: the size of every object, by its key. */
const listed = async (folder) => {
    const { keys, sizes } = await storageList(folder, '', 0, 0);
    return Object.fromEntries(keys.map((key, i) => [key, sizes[i]]));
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

test('a read that came before a write finds the version it came for', async () => {
    await put('site', 'a', 'old');
    const goOn = hold('read', 'a');
    const asked = read('site', 'a');
    await settled();
    const written = put('site', 'a', 'new');
    await settled();
    goOn();
    assert.equal(await asked, 'old');
    await written;
    assert.equal(await read('site', 'a'), 'new');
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

test('a file written into a folder that a removal would empty is there', async () => {
    await put('site', 'blog/old', 'old');
    const goOn = hold('open', 'new');
    const written = put('site', 'blog/new', 'new');
    await settled();
    const removed = storageDelete('site', 'blog/old');
    await settled();
    goOn();
    await Promise.all([written, removed]);
    assert.equal(await read('site', 'blog/new'), 'new');
    assert.deepEqual(await listed('site'), { 'blog/new': 3 });
});

test('a folder is removed after what was being written into it', async () => {
    await put('site', 'a', 'a');
    const goOn = hold('commit', 'b');
    const written = put('site', 'b', 'b');
    await settled();
    const removed = storageDeleteFolder('site');
    await settled();
    goOn();
    await Promise.all([written, removed]);
    await assert.rejects(listed('site'), { name: 'NotFoundError' });
});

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

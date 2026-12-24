// Run with: node --import ./js/test/node-hooks.mjs --test js/test/storage_stream.test.mjs
// (see node-hooks.mjs's header comment for why the --import hook is needed).
//
// The chunked OPFS read/write bridge behind `storage.rs`'s `get_streaming` and
// `put_streaming`. Neither can be exercised from Rust — the bridge functions
// are wasm-bindgen extern imports and `wasm-pack test --node` has no OPFS — so
// the real bridge functions are driven against the files in memory of
// `memory_opfs.mjs`, which can also be made to fail where OPFS fails.
import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import {
    metaName,
    storageGet,
    storageGetStream,
    storageList,
    storagePut,
    storagePutStreamStart,
    storagePutStreamChunk,
    storagePutStreamFinish,
    storagePutStreamAbort,
    readerNextChunk,
    readerCancel,
} from '../bridge.js';
import { abortedFiles, failCloseOn, goneOnRead, installMemoryOpfs } from './memory_opfs.mjs';

beforeEach(installMemoryOpfs);

async function drain(streamId) {
    const chunks = [];
    for (;;) {
        const chunk = await readerNextChunk(streamId);
        if (chunk === null) break;
        chunks.push(...chunk);
    }
    return chunks;
}

/** Every key `storageList` reports for `folder`, sidecars excluded as usual. */
async function listKeys(folder) {
    const { keys } = await storageList(folder, '', 0, 0);
    return keys;
}

// ─── Tests ───────────────────────────────────────────────────────────────────

test('a chunked write is readable as one object, with the size it actually received', async () => {
    const id = await storagePutStreamStart('docs', 'nested/report.bin');
    assert.equal(
        typeof id,
        'string',
        // `storage.rs::put_streaming` errors WITHOUT aborting on a non-string
        // id, because the id is the only handle to the open writable — there
        // would be nothing to abort with. This is where that invariant lives.
        'the writer id is the only handle to the open writable, so it must be a string',
    );
    await storagePutStreamChunk(id, new Uint8Array([1, 2, 3]));
    await storagePutStreamChunk(id, new Uint8Array([4, 5]));
    await storagePutStreamFinish(id, 'application/octet-stream');

    const started = await storageGetStream('docs', 'nested/report.bin');
    assert.equal(started.meta.content_type, 'application/octet-stream');
    assert.equal(
        started.meta.size,
        5,
        'the sidecar size must be the bytes that arrived, not a length declared up front',
    );
    assert.deepEqual(await drain(started.stream_id), [1, 2, 3, 4, 5]);
});

test('an aborted chunked write of a new key leaves nothing listed or gettable', async () => {
    const id = await storagePutStreamStart('docs', 'half.bin');
    await storagePutStreamChunk(id, new Uint8Array([1, 2, 3]));
    await storagePutStreamAbort(id);

    // The abort path is routine here — any upstream stream error takes it —
    // and `createWritable()` needs the file to exist, so the start had to
    // create it. Listing returns every non-sidecar file and both read paths
    // fall back to a default content type when the sidecar is missing, so a
    // file left behind here is served as a valid empty object.
    assert.deepEqual(await listKeys('docs'), [], 'the abandoned key is still listed');
    await assert.rejects(() => storageGet('docs', 'half.bin'), { name: 'NotFoundError' });
    await assert.rejects(() => storageGetStream('docs', 'half.bin'), { name: 'NotFoundError' });

    // Abort is called from every Rust error path and must not itself throw,
    // including when it is called twice or on an id that never existed.
    await storagePutStreamAbort(id);
    await storagePutStreamAbort('write-does-not-exist');

    // A chunk against the abandoned id must be refused rather than silently
    // dropped — dropped bytes would produce a short object reporting success.
    await assert.rejects(
        () => storagePutStreamChunk(id, new Uint8Array([9])),
        /unknown writer id/,
    );
    await assert.rejects(
        () => storagePutStreamFinish(id, 'text/plain'),
        /unknown writer id/,
    );
});

test('an aborted overwrite leaves the previous object exactly as it was', async () => {
    await storagePut('docs', 'a.txt', new TextEncoder().encode('hello'), 'text/plain');

    const id = await storagePutStreamStart('docs', 'a.txt');
    await storagePutStreamChunk(id, new TextEncoder().encode('XXXXXXXXXX'));
    await storagePutStreamAbort(id);

    // `createWritable()` writes to a swap file, so only a successful `close()`
    // replaces the original bytes — and the cleanup that removes a NEW key
    // must not touch an existing one.
    assert.deepEqual(await listKeys('docs'), ['a.txt']);
    const { data, meta } = await storageGet('docs', 'a.txt');
    assert.equal(new TextDecoder().decode(data), 'hello');
    assert.equal(meta.content_type, 'text/plain');
});

test('a close that fails aborts the writable and leaves a new key unwritten', async () => {
    failCloseOn.add('quota.bin');

    const id = await storagePutStreamStart('docs', 'quota.bin');
    await storagePutStreamChunk(id, new Uint8Array([1, 2, 3]));

    await assert.rejects(() => storagePutStreamFinish(id, 'text/plain'), {
        name: 'QuotaExceededError',
    });

    // The lock is the point: `close()` is the one step that can fail while the
    // exclusive writable is still open, so dropping the bookkeeping entry
    // before it resolves left the caller's abort with nothing to find and the
    // file locked for the life of the Service Worker.
    assert.deepEqual(
        abortedFiles,
        ['quota.bin'],
        'the writable was never aborted, so its exclusive lock is still held',
    );
    assert.deepEqual(await listKeys('docs'), []);
    await assert.rejects(() => storageGet('docs', 'quota.bin'), { name: 'NotFoundError' });

    // And the entry really is gone, so the Rust error path's follow-up abort
    // is a no-op rather than a second cleanup.
    await storagePutStreamAbort(id);
    assert.deepEqual(abortedFiles, ['quota.bin']);
});

test('a sidecar write that fails does not leave a new key served as a valid object', async () => {
    failCloseOn.add(metaName('orphan.bin'));

    const id = await storagePutStreamStart('docs', 'orphan.bin');
    await storagePutStreamChunk(id, new Uint8Array([1, 2, 3]));

    await assert.rejects(() => storagePutStreamFinish(id, 'text/plain'), {
        name: 'QuotaExceededError',
    });

    // The body committed before the sidecar failed, so without cleanup the key
    // would be listed and served under the default content type while the
    // caller was told the upload failed.
    assert.deepEqual(await listKeys('docs'), []);
    await assert.rejects(() => storageGet('docs', 'orphan.bin'), { name: 'NotFoundError' });
});

test('a buffered put is readable through the streaming path, and the reverse', async () => {
    // The two write paths and the two read paths write and read the same
    // object and the same sidecar; nothing about an object records which one
    // produced it.
    await storagePut('docs', 'a.txt', new TextEncoder().encode('hello'), 'text/plain');

    const started = await storageGetStream('docs', 'a.txt');
    assert.equal(started.meta.content_type, 'text/plain');
    assert.equal(started.meta.size, 5);
    assert.deepEqual(await drain(started.stream_id), [104, 101, 108, 108, 111]);
});

test('a sidecar missing a field keeps that field default rather than erasing it', async () => {
    // `GetMeta` on the Rust side has no optional fields, so a partial sidecar
    // that replaced the defaults produced a value neither read path could
    // decode — and on the streaming path that decode failure stranded a
    // registered reader holding an OPFS file handle.
    await storagePut('docs', 'partial.bin', new Uint8Array([7, 7]), 'text/plain');

    // Reach the same directory the bridge writes into: everything lives under
    // `STORAGE_DIR` below the OPFS root, not at the root itself.
    const root = await navigator.storage.getDirectory();
    const folder = await (await root.getDirectoryHandle('storage')).getDirectoryHandle('docs');

    const sidecar = await folder.getFileHandle(metaName('partial.bin'), { create: true });
    const writable = await sidecar.createWritable();
    await writable.write(JSON.stringify({ size: 2 }));
    await writable.close();

    const buffered = await storageGet('docs', 'partial.bin');
    assert.equal(buffered.meta.content_type, 'application/octet-stream');
    const started = await storageGetStream('docs', 'partial.bin');
    assert.equal(started.meta.content_type, 'application/octet-stream');
    await readerCancel(started.stream_id);
});

test('a sidecar claiming a wrong size does not change the size either read reports', async () => {
    // An overwrite whose sidecar write failed leaves the previous sidecar
    // beside the new bytes. `storage.rs` caches what `storageGet` reports, so
    // a stale sidecar size would outlive the read in the Service Worker's
    // memory; the bytes actually read are the authority on both paths.
    await storagePut('docs', 'sized.bin', new Uint8Array([1, 2, 3]), 'text/plain');

    const root = await navigator.storage.getDirectory();
    const folder = await (await root.getDirectoryHandle('storage')).getDirectoryHandle('docs');
    const sidecar = await folder.getFileHandle(metaName('sized.bin'), { create: true });
    const writable = await sidecar.createWritable();
    await writable.write(JSON.stringify({ content_type: 'text/plain', size: 99 }));
    await writable.close();

    const buffered = await storageGet('docs', 'sized.bin');
    assert.equal(buffered.data.length, 3);
    assert.equal(buffered.meta.size, 3, 'storageGet must report the bytes it read');
    assert.equal(buffered.meta.content_type, 'text/plain');
    const started = await storageGetStream('docs', 'sized.bin');
    assert.equal(started.meta.size, 3, 'storageGetStream must report the file it streams');
    await readerCancel(started.stream_id);
});

test('streaming a missing object rejects as NotFoundError, like the buffered read', async () => {
    await assert.rejects(() => storageGetStream('docs', 'absent.txt'), (err) => {
        // `storage.rs::map_rejection` keys on exactly this name to answer
        // `StorageError::NotFound` rather than `Internal`.
        assert.equal(err.name, 'NotFoundError');
        return true;
    });
});

test('an empty object streams as zero chunks, not as an error', async () => {
    const id = await storagePutStreamStart('docs', 'empty.bin');
    await storagePutStreamFinish(id, 'application/octet-stream');

    const started = await storageGetStream('docs', 'empty.bin');
    assert.equal(started.meta.size, 0);
    assert.deepEqual(await drain(started.stream_id), []);
});

test('abandoning a read releases the OPFS reader', async () => {
    await storagePut('docs', 'a.txt', new TextEncoder().encode('hello'), 'text/plain');
    const started = await storageGetStream('docs', 'a.txt');

    await readerCancel(started.stream_id);
    await assert.rejects(() => readerNextChunk(started.stream_id), /unknown stream id/);
});

test('a listing reports each object size, for the requested page', async () => {
    await storagePut('blobs', 'b/two', new Uint8Array(12), 'application/octet-stream');
    await storagePut('blobs', 'a/one', new Uint8Array(3), 'application/octet-stream');
    const id = await storagePutStreamStart('blobs', 'c/three');
    await storagePutStreamChunk(id, new Uint8Array(4));
    await storagePutStreamChunk(id, new Uint8Array(3));
    await storagePutStreamFinish(id, 'application/octet-stream');

    assert.deepEqual(await storageList('blobs', '', 0, 0), {
        keys: ['a/one', 'b/two', 'c/three'],
        sizes: [3, 12, 7],
        total: 3,
    });
    assert.deepEqual(
        await storageList('blobs', '', 1, 1),
        { keys: ['b/two'], sizes: [12], total: 3 },
        'a page carries the sizes of its own keys',
    );
    assert.deepEqual(
        await storageList('blobs', 'b/', 0, 0),
        { keys: ['b/two'], sizes: [12], total: 1 },
        'a prefix is matched against the whole key',
    );
});

test('an object removed between the walk and its size read is dropped from the page', async () => {
    await storagePut('blobs', 'a', new Uint8Array(1), 'application/octet-stream');
    await storagePut('blobs', 'b', new Uint8Array(2), 'application/octet-stream');
    await storagePut('blobs', 'c', new Uint8Array(3), 'application/octet-stream');
    goneOnRead.add('b');

    assert.deepEqual(await storageList('blobs', '', 0, 0), {
        keys: ['a', 'c'],
        sizes: [1, 3],
        total: 3,
    });
});

test('a size read that fails for another reason still fails the listing', async () => {
    await storagePut('blobs', 'a', new Uint8Array(1), 'application/octet-stream');
    const root = await navigator.storage.getDirectory();
    const folder = await (await root.getDirectoryHandle('storage')).getDirectoryHandle('blobs');
    const file = await folder.getFileHandle('a');
    file.getFile = async () => {
        const err = new Error('denied');
        err.name = 'NotAllowedError';
        throw err;
    };

    await assert.rejects(() => storageList('blobs', '', 0, 0), { name: 'NotAllowedError' });
});

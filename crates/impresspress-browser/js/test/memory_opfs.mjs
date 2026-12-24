// The browser's files (OPFS) in memory, for the tests of bridge.js's storage
// functions: a tree of directories and files with the calls bridge.js makes.
// Node's own `Blob` gives a file its `size`, `text()`, `arrayBuffer()` and a
// real `stream()`.
//
// It is as strict as Chromium: no read of a file whose write is just being
// committed, or that was written or removed since it was opened, no removal of a
// file or a folder that is being written to, no write into a folder that is
// gone. While `x` is written, `x.crswap` stands beside it, or `x.1.crswap` when
// that name is taken, and it stays when the browser ends in the middle of the
// write. And it fails where OPFS fails: `close()` is what commits a write, so it
// is where a quota error surfaces.

/** File names whose `close()` rejects, as a quota failure would. */
export let failCloseOn = new Set();
/** Names whose writable was aborted, in order. */
export let abortedFiles = [];
/** File names whose `getFile()` rejects as if the file had just been removed. */
export let goneOnRead = new Set();

/** Steps that wait, by `<step> <name>`. */
let held = new Map();
/** For every open writer, what the end of the browser does to it. */
let openWriters = new Set();

/** End the browser: its writers let go of their files, and commit nothing. */
export function endBrowser() {
    for (const end of openWriters) end();
    openWriters = new Set();
}

/**
 * Hold the next such step of this file open, as a slow disk would.
 *
 * @param {'open' | 'read' | 'commit' | 'remove' | 'list'} step
 * @param {string} name - of the file, or of the folder that is removed or listed
 * @returns {() => void} lets it go on
 */
export function hold(step, name) {
    let goOn;
    held.set(`${step} ${name}`, new Promise((resolve) => { goOn = resolve; }));
    return goOn;
}

async function pass(step, name) {
    const wait = held.get(`${step} ${name}`);
    held.delete(`${step} ${name}`);
    await wait;
}

/** Everything that can go on without a held step has gone as far as it can. */
export const settled = () => new Promise((resolve) => { setTimeout(resolve, 5); });

const failure = (name, message) => Object.assign(new Error(message), { name });
const notFound = (name) => failure('NotFoundError', `no such entry: ${name}`);
const locked = (name) => failure('NoModificationAllowedError', `being written to: ${name}`);

// An entry of the tree: `handle` is what bridge.js sees of it.

function makeDir(dirName) {
    const entries = new Map();
    let gone = false;
    const own = (name, kind) => {
        if (gone) throw notFound(name);
        const entry = entries.get(name);
        if (entry && entry.handle.kind !== kind) throw failure('TypeMismatchError', `not a ${kind}: ${name}`);
        return entry;
    };
    const handle = {
        kind: 'directory',
        async getDirectoryHandle(name, { create = false } = {}) {
            if (!own(name, 'directory')) {
                if (!create) throw notFound(name);
                entries.set(name, makeDir(name));
            }
            return entries.get(name).handle;
        },
        async getFileHandle(name, { create = false } = {}) {
            if (create) await pass('open', name);
            if (!own(name, 'file')) {
                if (!create) throw notFound(name);
                entries.set(name, makeFile(name, entries));
            }
            return entries.get(name).handle;
        },
        async removeEntry(name, { recursive = false } = {}) {
            await pass('remove', name);
            const entry = entries.get(name);
            if (gone || !entry) throw notFound(name);
            if (entry.written()) throw locked(name);
            if (entry.size?.() && !recursive) throw failure('InvalidModificationError', `not empty: ${name}`);
            entry.remove();
            entries.delete(name);
        },
        async *entries() {
            await pass('list', dirName);
            if (gone) throw notFound(dirName);
            for (const [name, entry] of [...entries]) yield [name, entry.handle];
        },
    };
    return {
        handle,
        size: () => entries.size,
        written: () => [...entries.values()].some((entry) => entry.written()),
        remove: () => {
            gone = true;
            for (const entry of entries.values()) entry.remove();
        },
    };
}

function makeFile(name, beside) {
    let bytes = new Uint8Array(0);
    let writers = 0;
    let committing = false;
    let gone = false;
    const handle = {
        kind: 'file',
        async getFile() {
            if (gone || committing || goneOnRead.has(name)) throw notFound(name);
            const file = new Blob([bytes]);
            const arrayBuffer = file.arrayBuffer.bind(file);
            const opened = bytes;
            file.arrayBuffer = async () => {
                await pass('read', name);
                if (gone) throw notFound(name);
                if (bytes !== opened) throw failure('NotReadableError', `changed since it was opened: ${name}`);
                return arrayBuffer();
            };
            file.text = async () => new TextDecoder().decode(await file.arrayBuffer());
            return file;
        },
        async createWritable() {
            if (gone) throw notFound(name);
            writers += 1;
            let swap = `${name}.crswap`;
            for (let n = 1; beside.has(swap); n++) swap = `${name}.${n}.crswap`;
            const swapFile = makeFile(swap, beside);
            beside.set(swap, swapFile);
            const parts = [];
            let closed = false;
            const letGo = () => {
                closed = true;
                writers -= 1;
            };
            const end = () => {
                committing = false;
                letGo();
            };
            openWriters.add(end);
            const close = () => {
                letGo();
                openWriters.delete(end);
                swapFile.remove();
                beside.delete(swap);
            };
            return {
                async write(chunk) {
                    if (closed) throw new Error('write after close');
                    parts.push(new Blob([chunk]));
                },
                async close() {
                    committing = true;
                    await pass('commit', name);
                    committing = false;
                    close();
                    // OPFS commits the swap file here, so this is where a quota
                    // failure lands, and the swap file's contents are NOT
                    // applied when it does.
                    if (failCloseOn.has(name)) throw failure('QuotaExceededError', `quota exceeded writing ${name}`);
                    bytes = new Uint8Array(await new Blob(parts).arrayBuffer());
                },
                async abort() {
                    if (!closed) close();
                    abortedFiles.push(name);
                },
            };
        },
    };
    return { handle, written: () => writers > 0, remove: () => { gone = true; } };
}

/** A fresh, empty OPFS behind `navigator.storage`, with nothing failing or held. */
export function installMemoryOpfs() {
    failCloseOn = new Set();
    goneOnRead = new Set();
    abortedFiles = [];
    held = new Map();
    openWriters = new Set();
    const root = makeDir('').handle;
    // Node defines `navigator` as a getter-only global, so it is redefined
    // rather than assigned.
    Object.defineProperty(globalThis, 'navigator', {
        configurable: true,
        value: { storage: { getDirectory: async () => root } },
    });
}

// The browser's files (OPFS) in memory, for the tests of bridge.js's storage
// functions: a tree of directories and files with the calls bridge.js makes.
// Node's own `Blob` gives a file its `size`, `text()`, `arrayBuffer()` and a
// real `stream()`.
//
// It is as strict as Chromium: no read of a file whose write is just being
// committed, or that was written or removed since it was opened, no removal of a
// file or a folder that is being written to, or of its swap file, or of a folder
// one of whose entries is just being removed, no write into a folder that is gone. While `x` is written, `x.crswap` stands beside it, or `x.1.crswap` when
// that name is taken, and it stays when the browser ends in the middle of the
// write. And it fails where OPFS fails: `close()` is what commits a write, so it
// is where a quota error surfaces.
//
// It also loses what Chromium up to 160 loses after a crash (`startNewBlock` in
// bridge.js): it keeps a log of its names, `crash()` damages the end of it, and
// `openAgain()` reads it, without what follows the damage in its block.

/** File names whose `close()` rejects, as a quota failure would. */
export let failCloseOn = new Set();
/** Names whose writable was aborted, in order. */
export let abortedFiles = [];
/** File names whose `getFile()` rejects as if the file had just been removed. */
export let goneOnRead = new Set();

/** The error `getFile()` of a name rejects with, once. */
export let failNextRead = new Map();
/** The error `getFileHandle()` of a name rejects with, once. */
export let failNextOpen = new Map();
/** The error `removeEntry()` of a name rejects with, once. */
export let failNextRemove = new Map();
/** Set to a function: the names it answers `true` for cannot be made, as on a full disk. */
export const full = { refuses: null };

/** Set to `true`: a file that is being written can be removed, as in WebKit. */
export const webkit = { removesWritten: false };

/** Every change of a name: where it lies in the log, and what it did. */
let log = [];
let logSize = 0;
/** Where a crash has damaged the log. */
let damaged = [];
const BLOCK = 32 * 1024;

/** `entry` is what `name` stands for from now on, `null` for nothing. */
function note(entries, name, entry, size) {
    log.push({ at: logSize, entries, name, entry, version: entry?.version() });
    logSize += size;
}

/** The sizes Chromium writes, measured. */
const making = (name) => 182 + 2 * name.length;
const removing = (name) => 90 + name.length;

/** How much has been written to the log of names. */
export const logged = () => logSize;

/** Crash the browser in the middle of a change of a name. */
export function crash() {
    endBrowser();
    damaged.push(logSize);
    logSize += 7;
}

/** Start the browser again: its files are those its log names, as far as it can be read. */
export function openAgain() {
    endBrowser();
    const lost = ({ at }) => damaged.some((from) => at >= from && at < (Math.floor(from / BLOCK) + 1) * BLOCK);
    for (const { entries } of log) entries.clear();
    for (const change of log) {
        if (lost(change)) continue;
        const { entries, name, entry, version } = change;
        // The bytes of an older version are gone, and Chromium does not name
        // a file without bytes.
        if (entry && entry.restore(version)) entries.set(name, entry);
        else entries.delete(name);
    }
}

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
    // How many of its entries are just being removed.
    let removals = 0;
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
                note(entries, name, entries.get(name), making(name));
            }
            return entries.get(name).handle;
        },
        async getFileHandle(name, { create = false } = {}) {
            if (create) await pass('open', name);
            const error = failNextOpen.get(name);
            failNextOpen.delete(name);
            if (error) throw failure(error, `could not be opened: ${name}`);
            if (!own(name, 'file')) {
                if (!create) throw notFound(name);
                if (full.refuses?.(name)) throw failure('QuotaExceededError', `no room for ${name}`);
                entries.set(name, makeFile(name, entries));
                note(entries, name, entries.get(name), making(name));
            }
            return entries.get(name).handle;
        },
        async removeEntry(name, { recursive = false } = {}) {
            removals += 1;
            try {
                await pass('remove', name);
            } finally {
                removals -= 1;
            }
            const error = failNextRemove.get(name);
            failNextRemove.delete(name);
            if (error) throw failure(error, `could not be removed: ${name}`);
            const entry = entries.get(name);
            if (gone || !entry) throw notFound(name);
            if (entry.written() && !(webkit.removesWritten && entry.handle.kind === 'file')) throw locked(name);
            if (entry.size?.() && !recursive) throw failure('InvalidModificationError', `not empty: ${name}`);
            entry.remove();
            entries.delete(name);
            note(entries, name, null, removing(name));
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
        written: () => removals > 0 || [...entries.values()].some((entry) => entry.written()),
        remove: () => {
            gone = true;
            for (const [name, entry] of entries) {
                entry.remove();
                note(entries, name, null, removing(name));
            }
        },
        version: () => 0,
        restore: () => {
            gone = false;
            return true;
        },
    };
}

/** @param {() => boolean} [ofWrite] - for a swap file: whether its write goes on */
function makeFile(name, beside, ofWrite = () => false) {
    let bytes = new Uint8Array(0);
    let writers = 0;
    let committing = false;
    let gone = false;
    let version = 0;
    const handle = {
        kind: 'file',
        async getFile() {
            const error = failNextRead.get(name);
            failNextRead.delete(name);
            if (error) throw failure(error, `could not be read: ${name}`);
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
            const parts = [];
            let closed = false;
            const swapFile = makeFile(swap, beside, () => !closed);
            beside.set(swap, swapFile);
            note(beside, swap, swapFile, making(swap));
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
                note(beside, swap, null, removing(swap));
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
                    if (gone) throw notFound(name);
                    // OPFS commits the swap file here, so this is where a quota
                    // failure lands, and the swap file's contents are NOT
                    // applied when it does.
                    if (failCloseOn.has(name)) throw failure('QuotaExceededError', `quota exceeded writing ${name}`);
                    bytes = new Uint8Array(await new Blob(parts).arrayBuffer());
                    version += 1;
                    note(beside, name, entry, making(name));
                },
                async abort() {
                    if (!closed) close();
                    abortedFiles.push(name);
                },
            };
        },
    };
    const entry = {
        handle,
        written: () => writers > 0 || ofWrite(),
        remove: () => { gone = true; },
        version: () => version,
        restore: (named) => !gone && named === version,
    };
    return entry;
}

/** Web Locks, whichever worker asks: in the order asked, those that share side by side. */
function makeLocks() {
    const asked = new Map();
    return {
        request(name, ...rest) {
            const work = rest.pop();
            const { mode, ifAvailable } = rest[0] ?? {};
            const before = asked.get(name) ?? { alone: Promise.resolve(), all: Promise.resolve() };
            if (ifAvailable && asked.has(name)) return Promise.resolve().then(() => work(null));
            const turn = (mode === 'shared' ? before.alone : before.all).then(() => work({ name }));
            const over = Promise.allSettled([before.all, turn]).then(() => {
                if (asked.get(name)?.all === over) asked.delete(name);
            });
            asked.set(name, { alone: mode === 'shared' ? before.alone : over, all: over });
            return turn;
        },
    };
}

/** A fresh, empty OPFS behind `navigator.storage`, with nothing failing or held. */
export function installMemoryOpfs() {
    failCloseOn = new Set();
    goneOnRead = new Set();
    failNextRead = new Map();
    failNextOpen = new Map();
    failNextRemove = new Map();
    full.refuses = null;
    webkit.removesWritten = false;
    log = [];
    logSize = 0;
    damaged = [];
    abortedFiles = [];
    held = new Map();
    openWriters = new Set();
    const root = makeDir('').handle;
    // Node defines `navigator` as a getter-only global, so it is redefined
    // rather than assigned.
    Object.defineProperty(globalThis, 'navigator', {
        configurable: true,
        value: { storage: { getDirectory: async () => root }, locks: makeLocks() },
    });
}

// sql.js ESM wrapper is statically imported. Dynamic import() is forbidden in
// Service Workers, so this must be a static import. The wrapper is vendored
// inside impresspress-browser and written to `/vendor/sql-wasm-esm.js` by the
// framework's `export-assets` bin. The matching binary is the one sw.js hands
// over (`__impresspressDatabaseEngine`: its bytes, which that worker keeps with
// its own version); under a worker that hands over none, sql.js fetches
// `/vendor/sql-wasm.wasm`.
import initSqlJs from '/vendor/sql-wasm-esm.js';

// Module-level state
let _db = null;
const SQL_WASM_PATH = '/vendor/sql-wasm.wasm';
const DB_FILENAME = 'impresspress.db';

/**
 * An empty file that says a database was saved in this browser, to stay. Made
 * once, after the first save that followed `startNewBlock`, and never written
 * again; an erase of the app's data takes it along with everything else
 * (`eraseData` in `loader.js.tmpl`).
 */
const SAVED_MARK = 'impresspress.saved';

/**
 * An empty file that says an erase of the app's data was begun: `eraseData` in
 * `loader.js.tmpl` (the same name there) makes it, removes the database before
 * anything else, and this file last.
 */
const ERASE_MARK = 'impresspress.erasing';

// ─── Database (sql.js) ────────────────────────────────────────────────────────

/**
 * Load sql.js WASM and open the database stored in OPFS at `impresspress.db`,
 * or an empty one on a first run. Then sets the connection up — see
 * `configureConnection`.
 *
 * Opening has five outcomes, and only the first two start empty:
 * - **First run.** `getFileHandle` rejects with `NotFoundError` and nothing
 *   says that a database was ever saved here (`SAVED_MARK`, `hasStoredFiles`),
 *   so it is new. The same with a zero-length file. `createWritable()`
 *   writes a swap file that replaces the original only on `close()`, so a
 *   flush killed halfway never leaves an empty file behind; the only
 *   zero-length one is the file `exportToOpfs`'s `getFileHandle(…,
 *   {create: true})` made before its first write was committed, which never
 *   held data.
 * - **Erased.** There is no file, or an empty one, and an erase was begun and
 *   did not get to its end (`ERASE_MARK`): what is left was to go as well, so
 *   what can be removed is, and the app starts as on a first run. A database
 *   that is there is opened, whatever the mark says: the erase did not get to
 *   it, or could not remove it and the person went on without erasing, or it
 *   was saved since.
 * - **Missing.** There is no file, or an empty one, and a database was saved
 *   here before: the browser has lost it. Rejects with an `Error` whose `name`
 *   is `'DatabaseMissing'` and whose message is for the person who opened the
 *   app. A new database would hide the loss, and be saved over what may be left
 *   to look at. sw.js reports it as the stage `content`, keyed on
 *   that `name`, where the person decides (`STAGE_CONTENT` in `sw.js.tmpl`).
 * - **Unreadable.** Anything else that fails before a statement reads the bytes:
 *   loading sql.js, the turn (`oneStartAtATime`),
 *   `navigator.storage.getDirectory()`, any other `getFileHandle` rejection,
 *   `getFile()`, `arrayBuffer()`, handing the bytes to sql.js. Rejects with an
 *   `Error` whose `name` is `'DatabaseUnreadable'` and whose `cause` is the
 *   original. This says nothing about the data — the file may be whole and
 *   readable next time — so the database is neither opened empty nor ever
 *   written over: sw.js reports it as the stage `open`, keyed on
 *   that `name` (`STAGE_OPEN` in `sw.js.tmpl`). (`arrayBuffer()` resolves
 *   with the whole file or rejects; there is no short read to detect.)
 * - **Corrupt.** The bytes were read but are not a database SQLite can use.
 *   sql.js opens them without looking, and so does `configureConnection`
 *   (neither of its statements reads the file); the first statement that
 *   reads the schema throws SQLite's own error ("file is not a database").
 *   At boot that is the block-settings load in `BrowserServices::builder`
 *   (`src/boot/mod.rs`), before any migration runs. That fails the runtime's
 *   `initialize()`, which sw.js reports as stage `start`.
 *
 * Where the database is not marked as saved yet (`SAVED_MARK`), it is saved
 * before this resolves: a new one, so that no file is ever stored without a
 * database beside it, and one from a version that made no mark.
 *
 * `_db` is cleared first and set only once the connection is set up, so after
 * any failed call it is `null` and `exportToOpfs` writes nothing: no flush
 * can replace the file this call could not open.
 */
export async function dbInit() {
    _db = null;
    _newBlock = null;
    let SQL;
    try {
        SQL = await initSqlJs({
            wasmBinary: globalThis.__impresspressDatabaseEngine,
            locateFile: () => SQL_WASM_PATH,
        });
    } catch (cause) {
        throw databaseUnreadable(cause);
    }
    await oneStartAtATime(() => openDatabase(SQL));
}

/**
 * Run `work` while no other worker of this app does. Two can start at once: one
 * that finds no database must not take it for lost, or begin with a new one,
 * while another is saving the first. A browser without Web Locks runs it as it
 * is; none that runs the app is without.
 *
 * What `work` rejects with goes through as it is. A turn that the browser
 * refuses says nothing about the data, so that is `DatabaseUnreadable`.
 */
async function oneStartAtATime(work) {
    const locks = globalThis.navigator?.locks;
    if (!locks) return work();
    let itsOwn;
    try {
        return await locks.request('__impresspress_database_start', () =>
            work().catch((e) => {
                itsOwn = e;
                throw e;
            })
        );
    } catch (e) {
        throw e === itsOwn ? e : databaseUnreadable(e);
    }
}

/** `dbInit`, from the look at what is stored to the first save. */
async function openDatabase(SQL) {
    let existingData;
    let erasing;
    let saidSaved;
    try {
        // The database is looked for last. It was there before what says that
        // it was saved, so a worker of an earlier version, which waits for
        // nobody, cannot save it in between and have it called missing.
        erasing = await isInRoot(ERASE_MARK);
        const marked = await isInRoot(SAVED_MARK);
        saidSaved = marked || (!erasing && (await hasStoredFiles()));
        existingData = await readDatabaseFile();
        if (!existingData && erasing) await removeLeftovers();
        _markedSaved = marked && existingData !== null;
    } catch (cause) {
        throw databaseUnreadable(cause);
    }
    if (!existingData && !erasing && saidSaved) throw databaseMissing();

    try {
        const db = existingData ? new SQL.Database(existingData) : new SQL.Database();
        // Writes the header: a new database is a file of no bytes until something does.
        if (!existingData) db.run('PRAGMA user_version = 0;');
        configureConnection(db);
        _db = db;
    } catch (cause) {
        // No statement has read the bytes yet, so this says nothing about them:
        // no memory for the copy, say.
        throw databaseUnreadable(cause);
    }
    if (!_markedSaved) {
        try {
            await dbFlush();
        } catch (e) {
            console.warn('impresspress: could not save the database at the start; the next save tries again:', e);
        }
    }
    // Only beside a saved database: without one, the next start needs it. One
    // that stays is removed by the next start.
    if (erasing && _markedSaved) {
        try {
            await (await navigator.storage.getDirectory()).removeEntry(ERASE_MARK);
        } catch (e) {
            console.warn('impresspress: could not note that the erase is done; the next start tries again:', e);
        }
    }
}

/**
 * The bytes of `impresspress.db` in OPFS, or `null` when there is no file or
 * it is empty — a first run (see `dbInit`). Rejects with the browser's own
 * error on every other failure.
 */
async function readDatabaseFile() {
    const root = await navigator.storage.getDirectory();
    let fileHandle;
    try {
        fileHandle = await root.getFileHandle(DB_FILENAME);
    } catch (e) {
        if (e && e.name === 'NotFoundError') return null;
        throw e;
    }
    const file = await fileHandle.getFile();
    const buffer = await file.arrayBuffer();
    return buffer.byteLength > 0 ? new Uint8Array(buffer) : null;
}

/** Whether `SAVED_MARK` is there, as far as this worker knows. */
let _markedSaved = false;

/** Whether there is a file of this name beside the database. */
async function isInRoot(name) {
    const root = await navigator.storage.getDirectory();
    try {
        await root.getFileHandle(name);
        return true;
    } catch (e) {
        if (e && e.name === 'NotFoundError') return false;
        throw e;
    }
}

/** Remove what an erase that did not get to its end has left, as far as that can be done. */
async function removeLeftovers() {
    const root = await navigator.storage.getDirectory();
    const names = [];
    for await (const [name] of root.entries()) if (name !== ERASE_MARK) names.push(name);
    for (const name of names) {
        try {
            await root.removeEntry(name, { recursive: true });
        } catch (e) {
            console.warn('impresspress: could not remove what an erase has left:', e);
        }
    }
}

/**
 * Whether a file is stored under `storage/`. The database was saved before the
 * first of them was. Folders say nothing: an erase can leave empty ones. Nor
 * does the rest of OPFS, which another app of this origin may use.
 */
async function hasStoredFiles() {
    const holdsFile = async (folder) => {
        for await (const [, entry] of folder.entries()) {
            if (entry.kind === 'file' || (await holdsFile(entry))) return true;
        }
        return false;
    };
    try {
        return await holdsFile(await getStorageRoot());
    } catch (e) {
        if (e && e.name === 'NotFoundError') return false;
        throw e;
    }
}

/**
 * Make `SAVED_MARK`, once there is a saved database. One that cannot be made is
 * no reason to fail the start or the save: the next save tries again.
 */
async function markSaved() {
    if (_markedSaved) return;
    try {
        const root = await navigator.storage.getDirectory();
        await root.getFileHandle(SAVED_MARK, { create: true });
        _markedSaved = true;
    } catch (e) {
        console.warn('impresspress: could not note that the database is saved:', e);
    }
}

// ─── After a crash of the browser ────────────────────────────────────────────
//
// Chromium keeps the names of an origin's files in a LevelDB log, in blocks of
// 32 KB, and writes on in that log after a crash. When the crash cut its last
// record short, the browser reads the names written behind it in the same block
// only until it opens the log again: at its next start, or after ten idle
// minutes. So the first thing this worker writes is a block's worth of names
// nobody needs, and everything it stores after that is in a sound block.
//
// Chromium 161 no longer writes on in a log it finds ("LevelDB: disable
// reuse_logs", 2026-12-11). This section can go when no browser built on
// Chromium 160 or older has to be supported any more; `SAVED_MARK` stays.
// Firefox and WebKit do not need it, and spend some milliseconds on it.

const FILL_PREFIX = 'impresspress.fill-';
/** Making and removing a name of this length writes about 870 bytes: 38 pass a whole block. */
const FILL_NAME_LENGTH = 200;
/** More than 38, as one that another worker removes first writes less. */
const FILL_NAMES = 60;

/** This worker's `fillBlock`, running or done; `null` before it and after one that failed. */
let _newBlock = null;

/**
 * Awaited before everything this worker writes to OPFS. Never rejects: a write
 * goes on after a failed fill (a removal may be what makes room for the next),
 * and the next write tries to fill again.
 *
 * @returns {Promise<boolean>} whether what is written now is in a sound block
 */
function startNewBlock() {
    _newBlock ??= fillBlock().then(
        () => true,
        (e) => {
            _newBlock = null;
            console.warn('impresspress: could not prepare the storage for writing; the next write tries again:', e);
            return false;
        }
    );
    return _newBlock;
}

async function fillBlock() {
    const root = await navigator.storage.getDirectory();
    // Names of its own: two workers may start at once, and a browser refuses
    // to make a file that is just being removed.
    const own = `${FILL_PREFIX}${crypto.randomUUID()}-`;
    for (let i = 0; i < FILL_NAMES; i++) {
        const name = `${own}${i}-`.padEnd(FILL_NAME_LENGTH, 'x');
        await root.getFileHandle(name, { create: true });
        await removeFillName(root, name);
    }
    // What a fill that was cut short left.
    const left = [];
    for await (const [name] of root.entries()) if (name.startsWith(FILL_PREFIX)) left.push(name);
    for (const name of left) {
        try {
            await removeFillName(root, name);
        } catch (e) {
            console.warn('impresspress: could not remove an empty file:', e);
        }
    }
}

/** Remove a name, unless another worker has done so already. */
async function removeFillName(root, name) {
    try {
        await root.removeEntry(name);
    } catch (e) {
        if (!e || e.name !== 'NotFoundError') throw e;
    }
}

/** The error `dbInit` rejects with when a database saved before is not there. */
function databaseMissing() {
    const error = new Error(
        // For somebody who has never heard of a database. sw.js passes on 300
        // characters, and adds the full stop.
        'What this app had saved in this browser is gone: its accounts, its settings and its lists of files. ' +
            'Trying again rarely brings it back. Some files may still be here, though the app cannot show them. ' +
            'Nothing has been erased. A reset erases what is left, and the app starts anew'
    );
    error.name = 'DatabaseMissing';
    return error;
}

/** The error `dbInit` rejects with when the stored database could not be read. */
function databaseUnreadable(cause) {
    const error = new Error(`the stored database could not be read: ${cause}`, { cause });
    error.name = 'DatabaseUnreadable';
    return error;
}

/**
 * Per-connection setup, which SQLite does not store in the database file:
 * foreign-key enforcement and the `base64_decode` scalar function.
 *
 * Run on every connection `_db` holds, not once per `dbInit`: sql.js's
 * `export()` (which `dbFlush` calls) closes the connection and opens a new
 * one on the same in-memory file, and drops every registered function on the
 * way, so the connection after a flush starts from SQLite's defaults.
 */
function configureConnection(db) {
    db.run('PRAGMA foreign_keys = ON;');

    // Custom scalar fn used by BrowserVectorService.upsert to ship f32 blobs
    // through JSON params (params can't carry binary). Rust packs the vector
    // as little-endian f32 BLOB → base64 → string param → BLOB column via
    // base64_decode() inside the INSERT.
    db.create_function('base64_decode', (b64) => {
        if (!b64) return new Uint8Array(0);
        const bin = atob(b64);
        const out = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
        return out;
    });
}

/**
 * Execute SQL that modifies data (INSERT/UPDATE/DELETE/DDL).
 * @param {string} sql
 * @param {unknown[]} params - bind values, positional (sql.js accepts the
 *   array directly — no JSON encode/decode round trip on either side; see
 *   `db_codec::params_to_js`/`empty_params` on the Rust side).
 * @returns {number} rows-modified count. Does NOT flush to OPFS — see
 *   `dbFlush`'s doc comment for the durability contract.
 */
export function dbExecRaw(sql, params) {
    _db.run(sql, params);
    return _db.getRowsModified();
}

/**
 * Execute a SELECT SQL query.
 * @param {string} sql
 * @param {unknown[]} params - bind values, positional (see `dbExecRaw`)
 * @returns {{ columns: string[], values: unknown[][] }} sql.js's own result
 *   shape — the column names in `SELECT` order and each row's values in that
 *   order — as a plain JS object, NOT a JSON string. Positional rather than
 *   one object per row, because a JS object cannot keep a result's column
 *   order (integer-like names such as `1` enumerate first) nor two columns of
 *   one name. Decoded on the Rust side with `serde_wasm_bindgen`
 *   (`db_codec::ordered_rows_from_js`), then mapped to `Record`s by the shared
 *   `wafer_core::interfaces::database::codec::record_from_columns`.
 */
export function dbQueryRaw(sql, params) {
    const results = _db.exec(sql, params);
    if (!results || results.length === 0) {
        return { columns: [], values: [] };
    }
    const { columns, values } = results[0];
    return { columns, values };
}

/**
 * Export the sql.js DB to a Uint8Array and write it to OPFS at
 * `impresspress.db`.
 *
 * Durability contract (`with_flush_mapped` in `database.rs`; the scope's
 * half in `src/flush_scope.rs`): outside a flush scope, the Rust side calls
 * this exactly ONCE per logical `DatabaseService` mutation
 * (`create`/`update`/`delete`/`upsert`/`exec_raw`/schema changes), not once
 * per SQL statement — a logical mutation that issues several statements
 * (e.g. an `ensure_table`'s CREATE TABLE and its ADD COLUMNs) is one flush,
 * not N.
 * Inside a flush scope (one request), a mutation calls nothing: it records
 * that the scope owes a flush, and the scope calls this exactly ONCE when
 * its work is done, before the request's reply is returned. Work inside the
 * scope that needs its mutations on disk before it goes on has this called
 * there and then (`persist_now`), and the scope then owes a flush only for
 * what mutates after that. A scope that mutated nothing calls it too, or
 * awaits a running call, when another scope's mutations are not yet exported
 * (the epoch rule in `src/flush_scope.rs`), and otherwise does not call it.
 * Either way the flush happens even when a logical operation's own result is
 * an error, since an earlier statement inside it may already have mutated the
 * in-memory sql.js DB. There is no
 * background/debounced/timer-based flush — a `DatabaseService` call made
 * outside a scope has attempted its flush by the time it returns, and a
 * scope has attempted the flush it owes by the time it hands its output back,
 * so the only crash-loss windows are "mid-flush" (the tab or Service
 * Worker is killed while `dbFlush` itself is exporting/writing) and, inside
 * a scope, between a mutation and the end of every scope that could report
 * it done: by the epoch rule no scope ends, and so no reply is sent, while a
 * mutation completed before its end is unexported, whichever scope made it.
 *
 * sql.js's `export()` closes the connection and opens a new one, which rolls
 * back a transaction still open on it. The Rust side ends any such
 * transaction itself before calling this (`end_open_transaction` in
 * `database.rs`), so that rollback is reported rather than silent. With
 * calls serialized (below), `export()` runs at least a microtask after the
 * call, and behind a running flush only once that flush's whole OPFS write
 * has finished, so other code runs on the connection in between. A complete
 * transaction there is still safe: the Rust side runs `BEGIN`, its
 * statements and `COMMIT` synchronously (`in_transaction` in
 * `database.rs`, no `await` in between), so no export can land inside
 * one. Only a stray `BEGIN` left open through `query_raw` across an
 * `await` could be rolled back, silently, by an export that lands in that
 * window.
 *
 * Calls are serialized: each one exports only after every earlier call has
 * finished writing (or failed). The service worker handles several requests
 * at once and each flushes at its own end, so two calls can overlap; each
 * would open its own `createWritable()` swap file, and the last `close()` to
 * land would win — an earlier export finishing after a later one would put
 * an older snapshot back on disk. Queued behind the running one, a call
 * exports when its turn comes, so the export it writes holds every mutation
 * made before the call, and its promise settles only once that export is
 * written. A failed call rejects its own caller and does not stop the next.
 */
export function dbFlush() {
    const flush = _flushTail.then(exportToOpfs);
    _flushTail = flush.catch(() => {});
    return flush;
}

/** The last `dbFlush` queued, settled or not; see `dbFlush`. */
let _flushTail = Promise.resolve();

/**
 * One export of the whole database, written to OPFS. Run only by `dbFlush`.
 *
 * Writes nothing while no database is open: `dbInit` leaves `_db` `null`
 * after any failed call, so a flush that follows one cannot put an empty or
 * half-opened database over the file it could not open.
 */
async function exportToOpfs() {
    if (!_db) return;
    const stays = await startNewBlock();
    // A copy with its buffer to itself, as every write to a file needs
    // (`src/bridge.rs` says why).
    const data = _db.export();
    // `export()` reopened the connection; set the new one up before anything
    // can run on it.
    configureConnection(_db);
    const root = await navigator.storage.getDirectory();
    const fileHandle = await root.getFileHandle(DB_FILENAME, { create: true });
    const writable = await fileHandle.createWritable();
    await writable.write(data);
    await writable.close();
    if (stays) await markSaved();
}

// ─── Storage (OPFS) ──────────────────────────────────────────────────────────

// Key-path helpers (dir/leaf splitting, metadata sidecar naming). Pure —
// no DOM/OPFS APIs — and `export`ed so `js/test/storage_paths.test.mjs`
// covers them directly with `node --test`, importing this file as its
// single source of truth (no separate `storage_paths.mjs` copy to drift
// out of sync). bridge.js's other top-level import
// (`/vendor/sql-wasm-esm.js`) doesn't resolve under plain Node, so the
// test run resolves it to the vendored build via `js/test/node-hooks.mjs`
// (`node --import ./js/test/node-hooks.mjs --test ...`); see that file's
// header comment. These helpers ARE also reachable from real
// request-handling code (storagePut/storageGet/storageDelete/storageList
// below), so — unlike a cross-file import — nothing here can 404 at
// runtime: wasm-bindgen only ever needs to find `bridge.js` itself
// (`#[wasm_bindgen(module = "/js/bridge.js")]` in `bridge.rs`), and these
// functions live inside it.
// Mirrored on the Rust side as `impresspress_core::pages_site::META_SUFFIX`,
// which refuses it in the path of a site's or a workspace's file so a file
// named after a sidecar can never reach `splitKey` below. Both sides carry
// the other's name: change one and change the other.
const META_SUFFIX = '.__meta__';

// Reject path separators and control characters (including DEL); spaces
// and other printable/unicode characters are legitimate in a file name
// (OPFS itself allows them) so they're accepted here. Matches the Rust-side
// path rules used for native storage (see Plan 1 Task 6), which also allow
// spaces.
const INVALID_SEGMENT_CHARS = /[\\/\x00-\x1f\x7f]/;

/**
 * The error for a folder or a key that cannot be stored under its name. It has
 * a `name` of its own, by which `storage.rs` tells it from the `TypeError` of a
 * fault in this file.
 */
function invalidName(message) {
    const error = new Error(message);
    error.name = 'InvalidStorageName';
    return error;
}

export function validateSegments(segments) {
    if (!Array.isArray(segments) || segments.length === 0) {
        throw invalidName('storage path must have at least one segment');
    }
    for (const s of segments) {
        if (typeof s !== 'string' || s === '' || s === '.' || s === '..') {
            throw invalidName(`invalid storage path segment: ${JSON.stringify(s)}`);
        }
        if (INVALID_SEGMENT_CHARS.test(s)) {
            throw invalidName(`storage path segment contains an invalid character: ${JSON.stringify(s)}`);
        }
        // EVERY segment, not just the leaf: a DIRECTORY named `page.html.__meta__`
        // lands in the same OPFS directory as the sidecar of a sibling file
        // named `page.html`, and the two then fight over one name. The Rust
        // producer refuses the suffix on every segment for exactly this reason
        // (`paths.rs::validate_path`); this is the same rule at the boundary
        // that owns the sidecars.
        if (s.endsWith(META_SUFFIX)) {
            throw invalidName(`storage path segment may not name a metadata sidecar: ${JSON.stringify(s)}`);
        }
    }
    return segments;
}

/** @returns {{dirs: string[], leaf: string}} */
export function splitKey(key) {
    if (typeof key !== 'string' || key === '' || key.endsWith('/')) {
        throw invalidName(`invalid storage key: ${JSON.stringify(key)}`);
    }
    // `validateSegments` refuses META_SUFFIX on every segment, the leaf
    // included, so there is no separate leaf check here.
    const segments = validateSegments(key.split('/'));
    return { dirs: segments.slice(0, -1), leaf: segments[segments.length - 1] };
}

export function joinKey(dirs, leaf) {
    return [...dirs, leaf].join('/');
}

/** Sidecar name for `leaf`. The suffix is mirrored in Rust — see `META_SUFFIX`. */
export function metaName(leaf) {
    return `${leaf}${META_SUFFIX}`;
}

/** Whether `name` is a sidecar. The suffix is mirrored in Rust — see `META_SUFFIX`. */
export function isMetaName(name) {
    return name.endsWith(META_SUFFIX);
}

const STORAGE_DIR = 'storage';

/** The folder all others are in. Only what writes creates it. */
async function getStorageRoot(create = false) {
    const root = await navigator.storage.getDirectory();
    return root.getDirectoryHandle(STORAGE_DIR, { create });
}

export function storageFolderSegments(folder) {
    // StorageService folder names are logical paths. Native storage resolves
    // `wafer-run/web/site` below its storage root, but OPFS rejects `/` in a
    // single getDirectoryHandle() name. Walk each component so browser
    // storage has the same nested-folder semantics as the other backends.
    const segments = folder.split('/');
    // The names the storage handler refuses in a folder, and no others: a
    // folder of any other name may be in use.
    const unusable = (segment) =>
        !segment || segment === '.' || segment === '..' || segment.includes('\\');
    if (segments.some(unusable)) {
        throw invalidName(`invalid storage folder: ${folder}`);
    }
    return segments;
}

async function getFolderHandle(storageRoot, folder, create = false) {
    let handle = storageRoot;
    for (const segment of storageFolderSegments(folder)) {
        handle = await handle.getDirectoryHandle(segment, { create });
    }
    return handle;
}

/**
 * Resolve the OPFS directory handle a key's leaf file lives in, walking the
 * key's own `dirs` segments (from `splitKey`) below the folder handle.
 * These are nested directories WITHIN a storage folder — distinct from
 * `getFolderHandle`'s folder-name segments above. Only `storagePut` passes
 * `create: true`; parents are created only by `put`, per the storage
 * contract (`get`/`delete` pass `create: false` and let a missing directory
 * surface as the same `NotFoundError` a missing file would).
 */
async function getKeyParent(folderHandle, dirs, create) {
    let handle = folderHandle;
    for (const segment of dirs) {
        handle = await handle.getDirectoryHandle(segment, { create });
    }
    return handle;
}

// ─── Turns ──────────────────────────────────────────────────────────────────
//
// The worker answers several requests at once, so two calls can meet at one
// file, and browsers do not sort that out. Chromium and Firefox refuse to read
// a file whose write is just being committed, WebKit may answer with parts of
// both versions, and Chromium writes nothing into a folder that is just being
// removed. So the calls take turns:
//
// - A read of a file waits for the writes of that file asked for before it,
//   and a write for the reads too. Different files do not wait for each other.
// - A removal is alone in the whole storage, because it takes the folders it
//   empties along (`pruneEmptyDirs`), and another file may be on its way into
//   one of them.
//
// Every function that touches `storage/` goes through `reading`, `writing` or
// `removing`. One that is about no single file shares the turn of the whole
// storage, as `storageList` does.
//
// Nobody outside this browser can hold a turn. An upload takes one to open its
// file and one to commit or discard it, and none while its body arrives. A
// download takes one to open the file, and none while its body is read.

/** The name of the turn everybody shares, and a removal has alone. */
const WHOLE_STORAGE = '';

/**
 * By name, the last things asked for: `written` settles with the last one that
 * was alone, `done` with all of them. Neither rejects. Exported for its test.
 */
export const _turns = new Map();
const NOTHING_ASKED = { written: Promise.resolve(), done: Promise.resolve() };

/**
 * Run `work` when its turn comes, and settle as it does. One that fails does
 * not stop those after it.
 *
 * @param {string} name - `WHOLE_STORAGE`, or a file's path
 * @param {boolean} shared - whether others that share may run at the same time
 * @param {() => Promise<T>} work
 * @returns {Promise<T>}
 * @template T
 */
function inTurn(name, shared, work) {
    const { written, done } = _turns.get(name) ?? NOTHING_ASKED;
    const turn = (shared ? written : done).then(work);
    const settled = turn.then(() => {}, () => {});
    const last = shared
        ? { written, done: done.then(() => settled) }
        : { written: settled, done: settled };
    _turns.set(name, last);
    last.done.then(() => {
        if (_turns.get(name) === last) _turns.delete(name);
    });
    return turn;
}

// OPFS keeps `("a", "b/c")` and `("a/b", "c")` as one file, so its turn goes by
// the joined path.

/** Read a file, or its size. */
function reading(folder, key, work) {
    return inTurn(WHOLE_STORAGE, true, () => inTurn(`${folder}/${key}`, true, work));
}

/** Write a file and its metadata. */
function writing(folder, key, work) {
    const write = key.endsWith(SWAP_SUFFIX)
        ? () => withSwapName(`${folder}/${key}`, { mode: 'shared' }, work)
        : work;
    return inTurn(WHOLE_STORAGE, true, () => inTurn(`${folder}/${key}`, false, () => startNewBlock().then(write)));
}

/** Remove a file or a folder. */
function removing(work) {
    return inTurn(WHOLE_STORAGE, false, () => startNewBlock().then(work));
}

/**
 * Write file + metadata to OPFS.
 * @param {string} folder
 * @param {string} key
 * @param {Uint8Array} data - with its buffer to itself (`src/bridge.rs` says why)
 * @param {string} contentType
 */
export function storagePut(folder, key, data, contentType) {
    return writing(folder, key, () => putObject(folder, key, data, contentType));
}

async function putObject(folder, key, data, contentType) {
    const storageRoot = await getStorageRoot(true);
    const folderHandle = await getFolderHandle(storageRoot, folder, true);
    const { dirs, leaf } = splitKey(key);
    const parent = await getKeyParent(folderHandle, dirs, true);

    // Write file data
    const fileHandle = await parent.getFileHandle(leaf, { create: true });
    const writable = await fileHandle.createWritable();
    await writable.write(data);
    await writable.close();

    // Write metadata
    const meta = { content_type: contentType, size: data.length };
    const metaHandle = await parent.getFileHandle(metaName(leaf), { create: true });
    const metaWritable = await metaHandle.createWritable();
    await metaWritable.write(JSON.stringify(meta));
    await metaWritable.close();
}

/**
 * Read file + metadata from OPFS.
 * @param {string} folder
 * @param {string} key
 * @returns {{data: Uint8Array, meta: {content_type: string, size: number}}}
 *   A plain JS object — NOT a JSON string. `storage.rs` decodes it directly
 *   with `serde_wasm_bindgen::from_value`; `data` deserializes straight into
 *   a Rust `Vec<u8>` from the real `Uint8Array` here, with no
 *   Uint8Array→Array<number>→JSON round trip in either direction.
 */
export function storageGet(folder, key) {
    return reading(folder, key, () => getObject(folder, key));
}

async function getObject(folder, key) {
    const storageRoot = await getStorageRoot();
    const folderHandle = await getFolderHandle(storageRoot, folder, false);
    const { dirs, leaf } = splitKey(key);
    const parent = await getKeyParent(folderHandle, dirs, false);

    // Read file data
    const fileHandle = await parent.getFileHandle(leaf);
    const file = await fileHandle.getFile();
    const buffer = await file.arrayBuffer();
    const data = new Uint8Array(buffer);

    // Read metadata
    // Merged over the defaults rather than replacing them: a sidecar that
    // parses but is missing a field would otherwise hand Rust an object it
    // cannot decode (`GetMeta` has no optional fields), and on the streaming
    // path that decode failure used to strand a registered reader.
    let meta = { content_type: 'application/octet-stream' };
    try {
        const metaHandle = await parent.getFileHandle(metaName(leaf));
        const metaFile = await metaHandle.getFile();
        const metaText = await metaFile.text();
        meta = { ...meta, ...JSON.parse(metaText) };
    } catch (_e) {
        // No metadata file — use defaults
    }
    // The sidecar's `size` was written at upload time and can be stale (an
    // overwrite whose sidecar write failed keeps the previous one); the bytes
    // just read are the authority, exactly as `storageGetStream` takes
    // `file.size`.
    meta.size = data.length;

    return { data, meta };
}

/**
 * Delete file + metadata from OPFS.
 * @param {string} folder
 * @param {string} key
 */
export function storageDelete(folder, key) {
    return removing(() => deleteObject(folder, key));
}

async function deleteObject(folder, key) {
    const storageRoot = await getStorageRoot();
    const folderHandle = await getFolderHandle(storageRoot, folder, false);
    const { dirs, leaf } = splitKey(key);
    const parent = await getKeyParent(folderHandle, dirs, false);
    await parent.removeEntry(leaf);
    try {
        await parent.removeEntry(metaName(leaf));
    } catch (_e) {
        // Metadata may not exist
    }
    await pruneEmptyDirs(folderHandle, dirs);
}

/**
 * Drop the directories `dirs` names, deepest first, for as long as they are
 * empty. Stops at `folderHandle`, which is the storage folder itself and is
 * never removed.
 *
 * A storage key namespace is flat to its callers — `blog/post.html` is a key,
 * not a file in a directory — but OPFS makes `blog` a real directory, and a
 * directory OUTLIVES the last key under it. That leftover is not merely
 * untidy: a name is a directory or a file and never both, so an empty `blog`
 * makes `storagePut(folder, 'blog', …)` throw `TypeMismatchError` at
 * `getFileHandle(…, {create: true})` forever. The dev sandbox reaches that
 * state by publishing a site where a path stops being a directory and becomes
 * a page — see `publisher.rs`, which orders such a deletion before the write
 * precisely so this prune can free the name in time.
 *
 * Best-effort by construction: `removeEntry` without `recursive` throws
 * `InvalidModificationError` on a directory that is not empty, which is the
 * normal case (a sibling key still lives there) and the signal to stop
 * walking up.
 */
async function pruneEmptyDirs(folderHandle, dirs) {
    for (let depth = dirs.length; depth > 0; depth -= 1) {
        let parent = folderHandle;
        try {
            for (const segment of dirs.slice(0, depth - 1)) {
                parent = await parent.getDirectoryHandle(segment, { create: false });
            }
            await parent.removeEntry(dirs[depth - 1]);
        } catch (_e) {
            // Not empty, or already gone. Either way nothing above it can be
            // empty either, so stop.
            return;
        }
    }
}

/**
 * List files in a folder matching `prefix`, paginated by `limit`/`offset`.
 * Walks nested directories recursively so a hierarchical key like
 * `assets/app.js` (see `storagePut`/`storage_paths.mjs`) shows up as one
 * joined key rather than being hidden inside a subdirectory; `prefix`
 * matches against that full joined key.
 * @param {string} folder
 * @param {string} prefix
 * @param {number} limit
 * @param {number} offset
 * @returns {{keys: string[], sizes: number[], total: number}} A plain JS
 *   object — NOT a JSON string. `sizes[i]` is the byte size of `keys[i]`.
 *   `total` is the full count of matching entries BEFORE slicing to the
 *   requested page (previously this returned only the page, and the caller
 *   reported the page length as the total).
 *
 *   Each size is read off the object's own file (`getFile().size`, which
 *   reads the file's metadata, not its bytes), for the requested page only.
 *   Not off the metadata sidecar: that would be a second file handle, a read
 *   of its bytes and a JSON parse per object, and after a streaming overwrite
 *   whose sidecar write failed it can describe the previous body
 *   (`storage.rs::put_streaming`), where the file itself cannot.
 *
 *   An object that is gone at its size read is dropped from the page: another
 *   worker deleted it (this one's removals wait for the listing), and a listing
 *   taken a moment later would say the same. Rejecting instead would surface as
 *   `NotFoundError`, which `storage.rs` reads as "the folder is missing" — and
 *   the dev sandbox's collector as an empty folder. `total` still counts it; it
 *   describes the walk the page was cut from.
 *
 *   OPFS's directory iterator (`FileSystemDirectoryHandle.entries()`) has no
 *   native pagination, count, or cursor/skip-ahead API — it's
 *   iterate-everything-or-nothing, and there is no separate persisted index
 *   of keys to consult instead. A true cursor (resuming a listing without
 *   re-scanning the directory) would require maintaining that index
 *   ourselves, which is a bigger change out of scope here; this instead
 *   returns an HONEST total by counting matches, during the one full
 *   enumeration this already required, before applying offset/limit.
 */
export function storageList(folder, prefix, limit, offset) {
    return inTurn(WHOLE_STORAGE, true, () => listObjects(folder, prefix, limit, offset));
}

async function listObjects(folder, prefix, limit, offset) {
    const storageRoot = await getStorageRoot();
    const folderHandle = await getFolderHandle(storageRoot, folder, false);

    const found = [];
    async function walk(handle, dirs) {
        const entries = new Map();
        for await (const [name, entry] of handle.entries()) entries.set(name, entry);
        for (const [name, entry] of entries) {
            if (entry.kind === 'directory') {
                await walk(entry, [...dirs, name]);
                continue;
            }
            const key = joinKey(dirs, name);
            if (isMetaName(name) || (prefix && !key.startsWith(prefix))) continue;
            // An object may be called like a swap file. It has a sidecar.
            const isObject = entries.has(metaName(name));
            if (isObject || !(await isSwapFile(`${folder}/${key}`, entry))) found.push({ key, entry });
        }
    }
    await walk(folderHandle, []);

    found.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
    const total = found.length;
    const page = found.slice(offset, limit > 0 ? offset + limit : undefined);
    const sized = await Promise.all(
        page.map(async ({ key, entry }) => ({
            key,
            size: await inTurn(`${folder}/${key}`, true, () => sizeOf(entry)),
        })),
    );
    const present = sized.filter(({ size }) => size !== null);
    return {
        keys: present.map(({ key }) => key),
        sizes: present.map(({ size }) => size),
        total,
    };
}

/** The size of a file that a listing has found, or `null` when it is gone. */
async function sizeOf(entry) {
    try {
        return (await entry.getFile()).size;
    } catch (e) {
        if (e && e.name === 'NotFoundError') return null;
        throw e;
    }
}

const SWAP_SUFFIX = '.crswap';

/**
 * Run `work` with the Web Lock of an object that is called like a swap file.
 * Whoever writes one shares it until the sidecar is there, an upload from its
 * start to its end (`holdSwapName`). `removeLeftSwapFiles` asks to have it alone,
 * and leaves a file whose lock it does not get at once. So nobody waits for an
 * upload that stops arriving. Turns would not do: they are this worker's alone,
 * and two workers can run at once while a new version of the app takes over.
 *
 * No other write asks for one. Without Web Locks it is as in `oneStartAtATime`.
 *
 * @param {string} path - the folder and the key
 * @param {LockOptions} options
 * @param {(free: boolean) => Promise<T>} work
 * @returns {Promise<T>}
 * @template T
 */
function withSwapName(path, options, work) {
    const locks = globalThis.navigator?.locks;
    if (!locks) return work(true);
    return locks.request(`__impresspress_swap_name:${path}`, options, (lock) => work(lock !== null));
}

/** Hold it for a write that goes on; answers what lets it go. */
function holdSwapName(path) {
    return new Promise((held, refused) => {
        withSwapName(path, { mode: 'shared' }, () => new Promise((letGo) => { held(letGo); })).catch(refused);
    });
}

/**
 * Whether Chromium has this file for a write that is under way. It keeps what
 * is written to `x` in `x.crswap` until the write is committed, or in
 * `x.1.crswap` when that name is taken.
 *
 * In the turn of `x` nothing is being committed to it. An upload of `x` that is
 * still arriving has such a file, and that of a write which has ended since the
 * folder was read is gone. Any other belongs to no write of this worker:
 * Chromium leaves it when the browser ends in the middle of a write, and nobody
 * uses it any more. So it is listed, and whoever cleans the folder up can remove
 * it, as `removeLeftSwapFiles` does.
 *
 * @param {string} path
 * @param {FileSystemFileHandle} entry
 */
async function isSwapFile(path, entry) {
    if (!path.endsWith(SWAP_SUFFIX)) return false;
    const written = path.slice(0, -SWAP_SUFFIX.length);
    for (const name of new Set([written, written.replace(/\.\d+$/, '')])) {
        // A sidecar is written in the turn of its object.
        const file = isMetaName(name) ? name.slice(0, -META_SUFFIX.length) : name;
        const inUse = await inTurn(file, true, async () => isArriving(file) || (await sizeOf(entry)) === null);
        if (inUse) return true;
    }
    return false;
}

/**
 * Remove the swap files (`isSwapFile`) an earlier browser session left behind:
 * those of the database, and those in `storage/`. Files outside of the two are
 * not ours to judge. They only take up space, but Chromium refuses to write a
 * file that has a hundred of them.
 *
 * One that is in use stays, whichever worker uses it: Chromium refuses to
 * remove it. A folder is read in one turn, so nothing waits for the whole pass.
 */
export async function removeLeftSwapFiles() {
    const root = await navigator.storage.getDirectory();
    const ofDatabase = [];
    let storage = null;
    for await (const [name, entry] of root.entries()) {
        if (name === STORAGE_DIR) storage = entry;
        const written = name.endsWith(SWAP_SUFFIX) && name.slice(0, -SWAP_SUFFIX.length).replace(/\.\d+$/, '');
        if (written === DB_FILENAME) ofDatabase.push(name);
    }
    for (const name of ofDatabase) await removeUnused(root, name);

    const folders = storage ? [{ handle: storage, path: '' }] : [];
    while (folders.length > 0) {
        const { handle, path } = folders.pop();
        const names = [];
        await inTurn(WHOLE_STORAGE, true, async () => {
            try {
                for await (const [name, entry] of handle.entries()) {
                    if (entry.kind === 'directory') folders.push({ handle: entry, path: `${path}${name}/` });
                    else if (name.endsWith(SWAP_SUFFIX)) names.push(name);
                }
            } catch (e) {
                // The folder was removed since its parent was read.
                if (e?.name !== 'NotFoundError') throw e;
            }
        });
        for (const name of names) {
            // An object may be called like a swap file, and has its sidecar at
            // the end of its write.
            await inTurn(WHOLE_STORAGE, true, () => withSwapName(`${path}${name}`, { ifAvailable: true }, async (free) => {
                if (free && !(await hasSidecar(handle, name))) await removeUnused(handle, name);
            }));
        }
    }
}

async function hasSidecar(parent, name) {
    try {
        await parent.getFileHandle(metaName(name));
        return true;
    } catch (e) {
        if (e?.name === 'NotFoundError') return false;
        throw e;
    }
}

/** Remove a file, unless it is being used or already gone. */
async function removeUnused(parent, name) {
    await startNewBlock();
    try {
        await parent.removeEntry(name);
    } catch (e) {
        if (e?.name !== 'NoModificationAllowedError' && e?.name !== 'NotFoundError') throw e;
    }
}

/**
 * Create OPFS directory under storage root.
 * @param {string} name
 */
export function storageCreateFolder(name) {
    return inTurn(WHOLE_STORAGE, true, () => createFolder(name));
}

async function createFolder(name) {
    await startNewBlock();
    const storageRoot = await getStorageRoot(true);
    await getFolderHandle(storageRoot, name, true);
}

/**
 * Remove a nested OPFS directory recursively.
 * @param {string} name
 */
export function storageDeleteFolder(name) {
    return removing(() => deleteFolder(name));
}

async function deleteFolder(name) {
    const storageRoot = await getStorageRoot();
    const segments = storageFolderSegments(name);
    const leaf = segments.pop();
    let parent = storageRoot;
    for (const segment of segments) {
        parent = await parent.getDirectoryHandle(segment, { create: false });
    }
    await parent.removeEntry(leaf, { recursive: true });
}

/**
 * List top-level storage directories.
 * @returns {string[]} A plain JS array of folder name strings — NOT a JSON
 *   string.
 */
export function storageListFolders() {
    return inTurn(WHOLE_STORAGE, true, listFolders);
}

async function listFolders() {
    const folders = [];
    let storageRoot;
    try {
        storageRoot = await getStorageRoot();
    } catch (e) {
        // Nothing has been stored yet.
        if (e && e.name === 'NotFoundError') return folders;
        throw e;
    }
    for await (const [name, handle] of storageRoot.entries()) {
        if (handle.kind === 'directory') {
            folders.push(name);
        }
    }
    folders.sort();
    return folders;
}

// ─── Asset loader bridge (SW → main thread) ─────────────────────────────────
//
// The Rust SwAssetLoader (running inside this SW) calls loadAsset() to ask the
// main thread to fetch + verify + init an external asset (ffmpeg.wasm, etc).
// We postMessage a 'load-asset-request' to the first window client, then wait
// for the matching 'load-asset-response' to arrive at sw.js's message listener.
// sw.js routes the response back here via globalThis.__impresspressCompleteAssetLoad.

const _pendingAssetLoads = new Map(); // correlationId -> resolve fn

/**
 * Load an external asset by id by postMessaging the main thread.
 * @param {string} assetId
 * @param {string} manifestJson - JSON-serialised ExternalAsset {id, loader, version, url, sha256}
 * @returns {Promise<{status: 'ready'|'pending'|'failed', error?: string}>}
 */
export async function loadAsset(assetId, manifestJson) {
    const manifest = JSON.parse(manifestJson);

    // Find any window client. If none, fail fast — no point waiting.
    const clients = await self.clients.matchAll({ type: 'window', includeUncontrolled: false });
    if (clients.length === 0) {
        return { status: 'failed', error: 'no active page — open the app in a tab to load assets' };
    }

    const correlationId = `asset-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
    const replyPromise = new Promise((resolve) => {
        _pendingAssetLoads.set(correlationId, resolve);
        // Bound the wait so a misbehaving page can't block the SW forever.
        setTimeout(() => {
            if (_pendingAssetLoads.has(correlationId)) {
                _pendingAssetLoads.delete(correlationId);
                resolve({ status: 'failed', error: 'load-asset timed out' });
            }
        }, manifest.timeout_ms ?? 120_000);
    });

    clients[0].postMessage({
        type: 'load-asset-request',
        id: correlationId,
        manifest,
    });

    return await replyPromise;
}

/**
 * Resolve a pending loadAsset() call. Called from sw.js's message handler
 * when a 'load-asset-response' arrives from the main thread. Exposed on
 * globalThis so sw.js (a separate top-level script) can reach it without
 * importing this module — wasm-bindgen owns the import path here.
 *
 * @param {string} correlationId
 * @param {{status: 'ready'|'pending'|'failed', error?: string}} reply
 */
export function _completeAssetLoad(correlationId, reply) {
    const resolve = _pendingAssetLoads.get(correlationId);
    if (resolve) {
        _pendingAssetLoads.delete(correlationId);
        resolve(reply);
    }
}

globalThis.__impresspressCompleteAssetLoad = _completeAssetLoad;

// ─── Page-side engines (SW → page postMessage bridge) ───────────────────────
//
// The LLM, image and embedding services run their models in a window, not in
// this worker (WebGPU is window-only). Each request is posted to an open page
// whose engine script — `webllm-engine.js`, `t2i-engine.js`,
// `embed-engine.js` — runs it and posts the answer back; sw.js hands that
// answer to the family's `globalThis.__impresspressComplete*` hook below,
// which routes it by request id.
//
// Which page matters, twice over. A page answers only for the engine scripts
// it loaded — a request posted to a page without that engine's listener is
// never answered at all — and a model lives in ONE page: WebLLM is loaded
// page-direct in the tab that called `loadEngine`, Janus in the tab that took
// the image load, so a chat or a generation sent to another tab that also
// runs the engine finds no model there. So before each request every open
// window is asked (`{type:'engine-probe', id, family}`) whether it runs the
// engine and which models it holds or is loading
// (`{type:'engine-present', id, loaded, loading}`), and the request goes where
// its model is. A page "holds" a model it has loaded or is loading: its
// engine makes every request for a model it is loading wait for that load,
// so a second load shares the first instead of loading the model again in
// another tab, and a chat or a generation sent mid-load runs once it is in.
//
// - `need: 'model'` (a chat, a generation): a page holding the model. None
//   holding it refuses the request — the model has to be loaded first.
// - `need: 'engine'` (a load, an embedding, which loads on demand): a page
//   holding the model, else the first page that runs the engine — once one
//   has answered, a holder among the rest has ENGINE_HOLDER_GRACE_MS to say
//   so, rather than the whole probe bound: a page with no engine script
//   (a site page, a JSON document) never answers at all.
// - `need: 'unload'`: the page holding the model; none holding it means there
//   is nothing to unload, and nothing is sent.
//
// A page that runs the engine answers a probe at once, with nothing to load
// first, so ENGINE_PROBE_TIMEOUT_MS bounds the wait for pages that never will
// (a frozen tab, a page without the script). No page answering at all refuses
// the request.
//
// Every refusal — no page runs the engine, no page holds the model, the page
// running the request went away, the page's engine could not load — is an
// `Error` whose `code` is ENGINE_UNAVAILABLE and whose message is written for
// the person or agent that made the request. The Rust bridges
// (`impresspress-browser`'s `bridge::engine_unavailable`) turn exactly that
// code into the services' `EngineUnavailable` error, which `wafer-core`'s
// service handlers return as `Unavailable` carrying the message as written
// (the vector routes and the chat routes answer it as a 503). A stream
// refused after it started ends with an error frame that carries the same
// `code`.
//
// The last of those is the page's to say: an engine script whose library,
// runtime or model fails to load replies with the same `code` (a one-shot
// `{id, error, code}`, a stream's `{kind:'error', payload, code}`) and a
// message of its own for the caller, and it is passed on as it came. Any
// other error a page replies with is a fault in the work itself.
//
// While a request is in flight its page is watched. A page that is closed or
// navigated away is no longer among the worker's clients and will never
// answer, so the request fails instead of waiting for it. A stream stays on
// the page it started on: its frames and its cancel go there.

/** How long a probe waits for a page that runs the engine. */
export const ENGINE_PROBE_TIMEOUT_MS = 2_000;

/**
 * The `code` of every refusal of an engine request (see above). Matched by
 * `bridge::ENGINE_UNAVAILABLE` on the Rust side.
 */
export const ENGINE_UNAVAILABLE = 'engine-unavailable';

/** A refusal of an engine request: `message` is for the caller. */
function _engineUnavailable(message) {
    return Object.assign(new Error(message), { code: ENGINE_UNAVAILABLE });
}
/**
 * How long a request that may run on any page (`need: 'engine'`) waits, after
 * the first page that runs the engine has answered, for a page holding its
 * model. Pages answer a probe from their message handler, in milliseconds.
 */
const ENGINE_HOLDER_GRACE_MS = 250;
/** How often an in-flight request's page is checked for still being open. */
const ENGINE_WATCH_INTERVAL_MS = 1_000;

/** The engine each request family runs, as messages name it. */
const ENGINE_NAMES = { llm: 'LLM', image: 'image', embed: 'embedding' };

const _pendingProbes = new Map(); // probe id -> (holds: string[]) => void
const _inFlight = new Map();      // request id -> { family, clientId, fail(Error) }
let _watchTimer = null;

function _mkEngineId(prefix) {
    return `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

/**
 * The open window a request for `route` goes to, or `null` for an unload
 * whose model no page holds. Rejects when no page can take the request.
 * @param {{family:'llm'|'image'|'embed', model:string, need:'model'|'engine'|'unload'}} route
 * @returns {Promise<WindowClient|null>}
 */
async function _engineHost({ family, model, need }) {
    const engine = ENGINE_NAMES[family];
    const noEngine = () => _engineUnavailable(
        `no open page runs the ${engine} engine — open the app in a tab and try again`,
    );
    const clients = await self.clients.matchAll({ type: 'window', includeUncontrolled: false });
    if (clients.length === 0) throw noEngine();
    return await new Promise((resolve, reject) => {
        const probeIds = [];
        let firstRunner = null; // the first page that answered, holding the model or not
        let answered = 0;
        let timer = null;
        let grace = null;
        const settle = (finish) => {
            clearTimeout(timer);
            clearTimeout(grace);
            for (const id of probeIds) _pendingProbes.delete(id);
            finish();
        };
        // Every page that will answer has, and none holds the model.
        const decideWithoutHolder = () => {
            if (firstRunner === null) return settle(() => reject(noEngine()));
            if (need === 'engine') return settle(() => resolve(firstRunner));
            if (need === 'unload') return settle(() => resolve(null));
            settle(() => reject(_engineUnavailable(
                `no open page has the ${engine} model '${model}' loaded — load it first`,
            )));
        };
        timer = setTimeout(decideWithoutHolder, ENGINE_PROBE_TIMEOUT_MS);
        for (const client of clients) {
            const id = _mkEngineId('engine-probe');
            probeIds.push(id);
            _pendingProbes.set(id, (holds) => {
                if (holds.includes(model)) return settle(() => resolve(client));
                answered += 1;
                const first = firstRunner === null;
                if (first) firstRunner = client;
                if (answered === clients.length) return decideWithoutHolder();
                if (first && need === 'engine') {
                    grace = setTimeout(decideWithoutHolder, ENGINE_HOLDER_GRACE_MS);
                }
            });
            client.postMessage({ type: 'engine-probe', id, family });
        }
    });
}

/**
 * Called by sw.js when a page answers a probe:
 * `{type:'engine-present', id, loaded: [modelId, …], loading: [modelId, …]}`.
 * The page holds every model in either list. Answers to a probe whose request
 * has already picked its page find nothing pending.
 */
export function _completeEngineProbe(msg) {
    const answer = _pendingProbes.get(msg.id);
    const list = (value) => (Array.isArray(value) ? value : []);
    if (answer) answer([...list(msg.loaded), ...list(msg.loading)]);
}

globalThis.__impresspressCompleteEngineProbe = _completeEngineProbe;

function _watch(id, family, clientId, fail) {
    _inFlight.set(id, { family, clientId, fail });
    if (_watchTimer === null) _watchTimer = setInterval(_checkEngineHosts, ENGINE_WATCH_INTERVAL_MS);
}

function _unwatch(id) {
    _inFlight.delete(id);
    if (_inFlight.size === 0 && _watchTimer !== null) {
        clearInterval(_watchTimer);
        _watchTimer = null;
    }
}

/** Fail every in-flight request whose page is no longer open. */
async function _checkEngineHosts() {
    for (const [id, entry] of [..._inFlight]) {
        if (await self.clients.get(entry.clientId)) continue;
        // Answered while this check awaited: nothing to fail.
        if (!_inFlight.has(id)) continue;
        _unwatch(id);
        entry.fail(_engineUnavailable(
            `the page running the ${ENGINE_NAMES[entry.family]} engine was closed before it answered`,
        ));
    }
}

/**
 * Post a one-shot request to the page `route` picks and await its reply,
 * which the family's completion hook settles through `pending`. An unload no
 * page holds the model for resolves without sending anything.
 */
async function _engineRequest(route, pending, payload) {
    const host = await _engineHost(route);
    if (host === null) return undefined;
    const reply = new Promise((resolve, reject) => {
        pending.set(payload.id, { resolve, reject });
    });
    _watch(payload.id, route.family, host.id, (err) => {
        const p = pending.get(payload.id);
        if (!p) return;
        pending.delete(payload.id);
        p.reject(err);
    });
    host.postMessage(payload);
    try {
        return await reply;
    } finally {
        _unwatch(payload.id);
    }
}

/**
 * Create the queue/waiter pair for a new stream and register it in `streams`.
 * A terminal frame (`closeOk`/`closeErr`) means the page is done with it, so
 * it also stops watching that page.
 */
function _registerStream(streams, id) {
    const queue = [];
    const waiters = [];
    const push = (frame) => {
        if (waiters.length > 0) waiters.shift()(frame);
        else queue.push(frame);
    };
    streams.set(id, {
        push,
        closeOk: (payload) => {
            _unwatch(id);
            push(payload === undefined ? { kind: 'done' } : { kind: 'done', payload });
        },
        closeErr: (err, code) => {
            _unwatch(id);
            push(code === undefined ? { kind: 'error', payload: err } : { kind: 'error', payload: err, code });
        },
        queue,
        waiters,
    });
}

/** Start a stream on the page `route` picks. Returns its id. */
async function _engineStream(route, streams, payload) {
    const host = await _engineHost(route);
    _registerStream(streams, payload.id);
    _watch(payload.id, route.family, host.id, (err) => streams.get(payload.id)?.closeErr(err.message, err.code));
    host.postMessage(payload);
    return payload.id;
}

/**
 * Pull the next frame from a stream. Blocks until a frame arrives. After a
 * terminal frame (done/error) the stream entry is removed.
 */
async function _nextStreamFrame(streams, id, unknown) {
    const stream = streams.get(id);
    if (!stream) {
        return JSON.stringify({ kind: 'error', payload: unknown });
    }
    let frame;
    if (stream.queue.length > 0) {
        frame = stream.queue.shift();
    } else {
        frame = await new Promise((resolve) => stream.waiters.push(resolve));
    }
    if (frame.kind === 'done' || frame.kind === 'error') {
        streams.delete(id);
    }
    return JSON.stringify(frame);
}

/**
 * Cancel an in-flight stream: end it here, and tell the page running it to
 * stop. A stream that has already ended has no page working on it.
 */
async function _cancelStream(streams, id, cancelType) {
    const clientId = _inFlight.get(id)?.clientId;
    const stream = streams.get(id);
    if (stream) {
        // Terminate any pending awaiter with an error frame (no-op if the
        // Rust side has already broken out of its loop), and remove the entry
        // now rather than waiting for the (possibly never called) next pump
        // call to notice the terminal frame — the Rust side breaks its loop
        // immediately after calling cancel.
        stream.closeErr('cancelled');
        streams.delete(id);
    }
    if (clientId === undefined) return;
    const host = await self.clients.get(clientId);
    host?.postMessage({ type: cancelType, id });
}

/** Route a stream frame from the page to its stream. */
function _completeStreamFrame(streams, msg) {
    const stream = streams.get(msg.id);
    if (!stream) return;
    if (msg.kind === 'done') stream.closeOk(msg.payload);
    else if (msg.kind === 'error') {
        stream.closeErr(msg.payload ?? 'unknown error', msg.code === ENGINE_UNAVAILABLE ? ENGINE_UNAVAILABLE : undefined);
    } else stream.push({ kind: msg.kind, payload: msg.payload });
}

/**
 * Settle a one-shot request from the page's `{id, error?, code?}` reply: an
 * `error` with the ENGINE_UNAVAILABLE `code` is the page refusing, anything
 * else with an `error` is a fault.
 */
function _completeOneShot(pending, msg, value) {
    const p = pending.get(msg.id);
    if (!p) return;
    pending.delete(msg.id);
    if (msg.error && msg.code === ENGINE_UNAVAILABLE) p.reject(_engineUnavailable(msg.error));
    else if (msg.error) p.reject(new Error(msg.error));
    else p.resolve(value);
}

// ─── LLM ────────────────────────────────────────────────────────────────────
//
// One-shot operations (currently only `llmUnloadEngine`) use
// `_pendingLlmRequests`. Chat streams use `_activeLlmStreams` and the page→SW
// frame envelope:
//   { type: 'llm-stream-frame', id, kind: 'chunk'|'progress'|'done'|'error', payload? }
// Each stream is a queue + waiter list so Rust can `await` one frame at a
// time while many frames are buffered in flight.

const _pendingLlmRequests = new Map();   // id -> { resolve, reject } (one-shot)
const _activeLlmStreams   = new Map();   // id -> { push, closeOk, closeErr, queue, waiters }

/**
 * Unload `modelId` on the page that holds it; a no-op when none does.
 * @param {string} modelId
 * @returns {Promise<void>}
 */
export async function llmUnloadEngine(modelId) {
    await _engineRequest({ family: 'llm', model: modelId, need: 'unload' }, _pendingLlmRequests, {
        type: 'llm-unload-request',
        id: _mkEngineId('llm-unload'),
        modelId,
    });
}

/**
 * Start a streaming chat completion on the page that holds `modelId` (WebLLM
 * models are loaded page-direct, so that is the tab that loaded it). Returns a
 * stream id; pump with `llmNextStreamFrame`. Frames are `{kind:'chunk',
 * payload:<openai chunk JSON>}` then a terminal `{kind:'done'}` or
 * `{kind:'error', payload}`.
 * @param {string} modelId
 * @param {string} bodyJson - JSON request body as built by Rust
 *   `impresspress_core::llm_wire::openai::encode_chat_body`
 * @returns {Promise<string>} stream id
 */
export async function llmChatStream(modelId, bodyJson) {
    return _engineStream({ family: 'llm', model: modelId, need: 'model' }, _activeLlmStreams, {
        type: 'llm-chat-stream-request',
        id: _mkEngineId('llm-chat'),
        body: bodyJson,
    });
}

/**
 * Pull the next frame from an LLM stream. Blocks until a frame arrives.
 * After a terminal frame (done/error) the stream entry is removed.
 * @param {string} id
 * @returns {Promise<string>} JSON-encoded frame:
 *   {kind:'chunk',payload}|{kind:'progress',payload}|{kind:'done'}|{kind:'error',payload}
 */
export async function llmNextStreamFrame(id) {
    return _nextStreamFrame(_activeLlmStreams, id, 'unknown stream id');
}

/**
 * Cancel an in-flight stream.
 * @param {string} id
 */
export async function llmCancelStream(id) {
    await _cancelStream(_activeLlmStreams, id, 'llm-stream-cancel');
}

/**
 * Called by sw.js when a page reply arrives. Routes to the pending request
 * or active stream by id.
 *
 * Page → SW message shapes:
 *   { type: 'llm-unload-response', id, error? }                         (one-shot)
 *   { type: 'llm-stream-frame', id, kind, payload?, code? }             (streams)
 *     where `kind` is 'chunk' | 'progress' | 'done' | 'error' and
 *     `payload` is the chunk/progress/error string (omitted for 'done');
 *     an error frame's `code` is ENGINE_UNAVAILABLE when the page refuses.
 */
export function _completeLlmMessage(msg) {
    if (msg.type === 'llm-unload-response') _completeOneShot(_pendingLlmRequests, msg, undefined);
    else if (msg.type === 'llm-stream-frame') _completeStreamFrame(_activeLlmStreams, msg);
}

globalThis.__impresspressCompleteLlmMessage = _completeLlmMessage;

// ─── Image ──────────────────────────────────────────────────────────────────
//
// One-shot operations (`imageLoadEngine`, `imageUnloadEngine`) use
// `_pendingImageRequests`. Streamed generation (`imageStartGenerate` +
// `imageNextFrame`) uses `_activeImageStreams` and the page→SW frame envelope:
//   { type: 'image-stream-frame', id, kind: 'progress'|'done'|'error', payload? }

const _pendingImageRequests = new Map(); // id -> { resolve, reject }
const _activeImageStreams   = new Map(); // id -> { push, closeOk, closeErr, queue, waiters }

/**
 * Load the page-side T2I engine for `modelId` — on a page that already holds
 * it, else on the first page that runs the image engine. Resolves when the
 * model is fully loaded onto the WebGPU device. One-shot.
 * @param {string} modelId
 * @returns {Promise<void>}
 */
export async function imageLoadEngine(modelId) {
    await _engineRequest({ family: 'image', model: modelId, need: 'engine' }, _pendingImageRequests, {
        type: 'image-load-request',
        id: _mkEngineId('image-load'),
        modelId,
    });
}

/**
 * Unload `modelId` on the page that holds it; a no-op when none does.
 * One-shot.
 * @param {string} modelId
 * @returns {Promise<void>}
 */
export async function imageUnloadEngine(modelId) {
    await _engineRequest({ family: 'image', model: modelId, need: 'unload' }, _pendingImageRequests, {
        type: 'image-unload-request',
        id: _mkEngineId('image-unload'),
    });
}

/**
 * Start a streamed image generation on the page that holds `modelId` (the
 * one its `imageLoadEngine` loaded it into). Returns a request id; pump with
 * `imageNextFrame`. Frames are `{kind:'progress',payload}` while the page
 * generates (`t2i-engine.js` says what a payload carries) then a terminal
 * `{kind:'done', payload:{data:<base64>, mime_type}}` or
 * `{kind:'error', payload:<string>}`.
 * @param {string} modelId
 * @param {string} bodyJson - JSON-encoded ImageRequest
 * @returns {Promise<string>} request id
 */
export async function imageStartGenerate(modelId, bodyJson) {
    return _engineStream({ family: 'image', model: modelId, need: 'model' }, _activeImageStreams, {
        type: 'image-generate-stream-request',
        id: _mkEngineId('image-gen'),
        body: bodyJson,
    });
}

/**
 * Pull the next frame from an image generation. Blocks until a frame arrives.
 * After a terminal frame the stream entry is removed.
 * @param {string} id
 * @returns {Promise<string>} JSON-encoded frame
 */
export async function imageNextFrame(id) {
    return _nextStreamFrame(_activeImageStreams, id, 'unknown request id');
}

/**
 * Cancel an in-flight image generation.
 * @param {string} id
 */
export async function imageCancelStream(id) {
    await _cancelStream(_activeImageStreams, id, 'image-stream-cancel');
}

/**
 * Called by sw.js when a page image reply arrives. Routes to the pending
 * one-shot or active stream by id.
 *
 * Page → SW message shapes:
 *   { type: 'image-load-response',   id, error?, code? }               (one-shot)
 *   { type: 'image-unload-response', id, error? }                      (one-shot)
 *   { type: 'image-stream-frame',    id, kind, payload?, code? }       (streams)
 *     `kind` ∈ {'progress','done','error'}; payload shape varies by kind.
 *     `code` is ENGINE_UNAVAILABLE when the page refuses.
 */
export function _completeImageMessage(msg) {
    if (msg.type === 'image-load-response' || msg.type === 'image-unload-response') {
        _completeOneShot(_pendingImageRequests, msg, undefined);
    } else if (msg.type === 'image-stream-frame') {
        _completeStreamFrame(_activeImageStreams, msg);
    }
}

globalThis.__impresspressCompleteImageMessage = _completeImageMessage;

// ─── Embed ──────────────────────────────────────────────────────────────────

const _pendingEmbedRequests = new Map(); // id -> { resolve, reject }

/**
 * Embed `texts` using the page-resident Transformers.js pipeline for `modelId`,
 * on a page that already holds it, else on the first page that runs the
 * embedding engine (which loads the pipeline on demand).
 * Resolves to a JSON string `{"vectors":[[...]],"dims":<n>}`.
 * @param {string} modelId
 * @param {string} textsJson - JSON array of strings
 * @returns {Promise<string>}
 */
export async function embedRun(modelId, textsJson) {
    return _engineRequest({ family: 'embed', model: modelId, need: 'engine' }, _pendingEmbedRequests, {
        type: 'embed-run-request',
        id: _mkEngineId('embed-run'),
        modelId,
        texts: textsJson,
    });
}

/**
 * Eagerly load the pipeline for `modelId` so the next `embedRun` is fast.
 * Optional — `embedRun` will lazy-load if needed.
 * @param {string} modelId
 * @returns {Promise<void>}
 */
export async function embedCreatePipeline(modelId) {
    await _engineRequest({ family: 'embed', model: modelId, need: 'engine' }, _pendingEmbedRequests, {
        type: 'embed-create-request',
        id: _mkEngineId('embed-create'),
        modelId,
    });
}

/**
 * Free the page-resident pipeline for `modelId` on the page that holds it; a
 * no-op when none does. Optional.
 * @param {string} modelId
 * @returns {Promise<void>}
 */
export async function embedUnload(modelId) {
    await _engineRequest({ family: 'embed', model: modelId, need: 'unload' }, _pendingEmbedRequests, {
        type: 'embed-unload-request',
        id: _mkEngineId('embed-unload'),
        modelId,
    });
}

/**
 * Called by sw.js when a page embed reply arrives. Routes to the pending
 * request by id.
 *
 * Page → SW message shapes:
 *   { type: 'embed-run-response',    id, result? (JSON string), error?, code? }
 *   { type: 'embed-create-response', id, result?, error?, code? }
 *   { type: 'embed-unload-response', id, result?, error? }
 *   `code` is ENGINE_UNAVAILABLE when the page refuses.
 */
export function _completeEmbedMessage(msg) {
    _completeOneShot(_pendingEmbedRequests, msg, msg.result ?? null);
}

globalThis.__impresspressCompleteEmbedMessage = _completeEmbedMessage;

// ─── Cookies (readable from SW via CookieStore API) ─────────────────────────
//
// The Service-Worker spec filters the `Cookie` header out of
// `FetchEvent.request.headers`: the SW cannot read it back from a Request.
// The cookies ARE sent over the wire for same-origin requests and are
// readable via `self.cookieStore.getAll()` (available in Chromium-based
// browsers; Firefox behind a flag). We surface them to Rust so
// `convert::request_to_message` can inject a synthetic `http.header.cookie`
// meta; downstream consumers (e.g. the `wafer-run/auth` block) then see
// the cookie exactly as they would on a native deployment.

/**
 * Read all cookies from the SW's CookieStore and format as a Cookie header.
 * Returns an empty string if CookieStore isn't available or no cookies exist.
 * @returns {Promise<string>}
 */
export async function readCookieHeader() {
    // `typeof self` first: `self` is a worker/window global, and a bare
    // reference to it throws ReferenceError wherever there is none — a plain
    // Node host, or any main-thread caller. The Rust side already treats
    // "no worker global" as a normal case (see `convert::worker_location`),
    // and the answer is the same one a worker with no CookieStore gets: no
    // cookies.
    if (typeof self === 'undefined' || typeof self.cookieStore === 'undefined' || !self.cookieStore.getAll) {
        return '';
    }
    try {
        const cookies = await self.cookieStore.getAll();
        return cookies.map((c) => `${c.name}=${c.value}`).join('; ');
    } catch (_e) {
        return '';
    }
}

// ─── Network (fetch) ─────────────────────────────────────────────────────────

/**
 * Execute an HTTP fetch request.
 *
 * The caller has already run the URL through the shared SSRF gate
 * (`BrowserNetworkService::do_request`); this function does the transport.
 *
 * @param {string} method
 * @param {string} url
 * @param {string} headersJson - JSON object of header key/value pairs
 * @param {Uint8Array|null} body
 * @param {number} maxResponseBytes - response-body ceiling, from
 *   `impresspress_core::streaming::MAX_NETWORK_RESPONSE_BYTES` (the fixed cap
 *   only this adapter has). Enforced here rather than in Rust
 *   because this is where the bytes are read: an advertised `Content-Length`
 *   over the cap is refused before the body is touched, and the running total
 *   is checked per chunk for a chunked response that advertises nothing.
 *   Reading the whole body first and measuring it afterwards would have
 *   already spent the memory the cap exists to protect — a Service Worker has
 *   one linear memory and shares it with the page's whole runtime.
 * @returns {{status: number, headers: Array<[string, string]>, body: Uint8Array}}
 *   A plain JS object — NOT a JSON string. `network.rs` decodes it directly
 *   with `serde_wasm_bindgen::from_value`, so `body` is a real `Uint8Array`
 *   (deserializes straight into `Vec<u8>`) rather than a JSON number array.
 *
 *   `headers` is an ARRAY OF PAIRS, not an object. Per the Fetch spec a
 *   `Headers` iteration combines repeated names into one comma-joined value
 *   *except* `Set-Cookie`, which it yields once per cookie — so an object
 *   keyed by name kept only the last one, and a response setting a session
 *   cookie and a CSRF cookie silently delivered one of them. Comma-joining
 *   `Set-Cookie` is not an alternative: its own grammar uses commas (in
 *   `Expires` dates, among others), so a joined value cannot be split back.
 */
/**
 * The `init` every outbound request is issued with — buffered (`httpFetch`)
 * and streaming (`httpFetchStream`) alike. One function because
 * `redirect: 'error'` is a security property and two copies of it are two
 * chances to lose one.
 *
 * @param {string} method
 * @param {string} headersJson
 * @param {Uint8Array} body
 * @returns {RequestInit}
 */
function fetchInit(method, headersJson, body) {
    const init = {
        method,
        headers: JSON.parse(headersJson),
        // The SSRF gate in `network.rs` inspects the URL the caller asked for
        // and nothing else. `fetch` defaults to `redirect: 'follow'`, so a
        // `302 Location: http://169.254.169.254/…` from a public-looking host
        // would reach an address that gate never saw and hand its body back to
        // the block. `'error'` fails the request closed instead.
        //
        // `'manual'` is not an alternative here: a cross-origin redirect
        // response is opaque, with no readable `Location`, so there is nothing
        // to revalidate. The native path can revalidate per hop (reqwest's
        // `ssrf_revalidating_redirect_policy`) and does; a Fetch-API caller
        // cannot, so it declines to follow at all. The cost is that a
        // legitimate redirect surfaces to the caller as a request error rather
        // than being followed silently — the right trade against a silent
        // fetch of an internal address.
        redirect: 'error',
    };

    if (body && body.length > 0) {
        init.body = body;
    }
    return init;
}

export async function httpFetch(method, url, headersJson, body, maxResponseBytes) {
    const response = await fetch(url, fetchInit(method, headersJson, body));

    const responseHeaders = [];
    response.headers.forEach((value, name) => {
        responseHeaders.push([name, value]);
    });

    return {
        status: response.status,
        headers: responseHeaders,
        body: await readCappedBody(response, maxResponseBytes),
    };
}

/**
 * Read a fetch response body into a `Uint8Array`, refusing anything over
 * `cap` bytes. Throws (rejecting the `httpFetch` promise, which `network.rs`
 * surfaces as a `NetworkError::RequestError`) rather than truncating: a
 * silently short body is a worse failure than a loud one.
 *
 * @param {Response} response
 * @param {number} cap
 * @returns {Promise<Uint8Array>}
 */
async function readCappedBody(response, cap) {
    const advertised = Number(response.headers.get('content-length'));
    if (Number.isFinite(advertised) && advertised > cap) {
        throw new Error(
            `response body ${advertised} bytes exceeds cap of ${cap} bytes`,
        );
    }

    // A bodyless response (204, HEAD) has `body === null`.
    if (!response.body) {
        return new Uint8Array(0);
    }

    const reader = response.body.getReader();
    const chunks = [];
    let received = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        received += value.byteLength;
        // The only guard for a chunked / unknown-length response.
        if (received > cap) {
            await reader.cancel();
            throw new Error(`response body exceeds cap of ${cap} bytes`);
        }
        chunks.push(value);
    }

    const out = new Uint8Array(received);
    let offset = 0;
    for (const chunk of chunks) {
        out.set(chunk, offset);
        offset += chunk.byteLength;
    }
    return out;
}

// ─── Chunked byte reads ──────────────────────────────────────────────────────
//
// wasm-bindgen cannot hand a live JS `ReadableStreamDefaultReader` to Rust as
// anything it can hold across awaits, so a chunked read is expressed the same
// way the LLM and image streams already are: start the read, get an opaque id
// back, then pull one chunk at a time by id. `storageGetStream` and
// `httpFetchStream` both register here, so there is one reader registry and
// one pull/cancel pair rather than one of each per producer.
//
// EVERY registered reader must be either drained to `null` or cancelled.
// `readerNextChunk` deletes the entry when the source reports `done`, so a
// fully-read stream cleans itself up; a Rust consumer that stops early (a
// dropped response, a cap breach) calls `readerCancel`, which also releases
// the underlying OPFS file handle or HTTP connection.

const _byteReaders = new Map();
let _nextByteReaderId = 1;

/**
 * @param {ReadableStreamDefaultReader<Uint8Array>} reader
 * @returns {string} the id `readerNextChunk`/`readerCancel` take.
 */
function registerByteReader(reader) {
    const id = `bytes-${_nextByteReaderId++}`;
    _byteReaders.set(id, reader);
    return id;
}

/**
 * Pull the next chunk of a registered byte stream.
 *
 * @param {string} id
 * @returns {Promise<Uint8Array|null>} `null` once the source is exhausted —
 *   the one signal Rust treats as end-of-stream. An unknown id THROWS rather
 *   than answering `null`: "this stream is finished" and "you are asking about
 *   a stream that does not exist" are different facts, and reporting the
 *   second as the first would turn a bookkeeping bug into a silently truncated
 *   response body.
 */
export async function readerNextChunk(id) {
    const reader = _byteReaders.get(id);
    if (!reader) {
        throw new Error(`readerNextChunk: unknown stream id ${JSON.stringify(id)}`);
    }
    let result;
    try {
        result = await reader.read();
    } catch (e) {
        _byteReaders.delete(id);
        throw e;
    }
    if (result.done) {
        _byteReaders.delete(id);
        return null;
    }
    return result.value;
}

/**
 * Release a registered byte stream that will not be drained. Idempotent, and
 * never throws — it is called from Rust drop/cancel paths, which have nowhere
 * to report a failure to.
 *
 * @param {string} id
 */
export async function readerCancel(id) {
    const reader = _byteReaders.get(id);
    if (!reader) {
        return;
    }
    _byteReaders.delete(id);
    try {
        await reader.cancel();
    } catch (_e) {
        // The source is already gone; there is nothing left to release.
    }
}

/**
 * Streaming counterpart of `storageGet`: resolve the object's metadata
 * eagerly and hand back a reader id for its body instead of the bytes.
 *
 * OPFS gives a real `ReadableStream` (`File.stream()`), so this is a genuine
 * chunked read — the file is never held whole in the Service Worker's memory,
 * which is the same linear memory the whole runtime is using.
 *
 * `size` comes from the same `File` the body is read from. A write or a removal
 * of the file does not wait for a body that is still being read. That body goes
 * on with the version that was opened, or ends with an error. After a write,
 * WebKit may also go on with the new bytes, or end the body early, and reports
 * no error, so whoever passes the body on holds it to `size`
 * (impresspress-core's `stream_download` does).
 *
 * @param {string} folder
 * @param {string} key
 * @returns {{stream_id: string, meta: {content_type: string, size: number}}}
 */
export function storageGetStream(folder, key) {
    return reading(folder, key, () => openObject(folder, key));
}

async function openObject(folder, key) {
    const storageRoot = await getStorageRoot();
    const folderHandle = await getFolderHandle(storageRoot, folder, false);
    const { dirs, leaf } = splitKey(key);
    const parent = await getKeyParent(folderHandle, dirs, false);

    const fileHandle = await parent.getFileHandle(leaf);
    const file = await fileHandle.getFile();

    // Merged over the defaults, exactly as `storageGet` does and for the same
    // reason: a sidecar missing a field must not erase that field's default.
    let meta = { content_type: 'application/octet-stream', size: file.size };
    try {
        const metaHandle = await parent.getFileHandle(metaName(leaf));
        const metaFile = await metaHandle.getFile();
        meta = { ...meta, ...JSON.parse(await metaFile.text()) };
    } catch (_e) {
        // No metadata sidecar — use defaults, exactly as `storageGet` does.
    }
    // The sidecar's `size` was written at upload time; the file itself is the
    // authority for what is about to stream.
    meta.size = file.size;

    return { stream_id: registerByteReader(file.stream().getReader()), meta };
}

// ─── Chunked object writes ───────────────────────────────────────────────────
//
// The write half of the same pattern. OPFS `createWritable()` accepts
// incremental `write()` calls, so a large upload is never assembled in memory
// first.
//
// In Chromium and Firefox a file cannot be removed while a writer on it is open,
// and a start with no matching finish or abort leaves one open until the Service
// Worker restarts. So Rust's `put_streaming` aborts on every error path.
//
// `createWritable()` needs a file handle, so opening a writer for a key that
// does not exist yet has to CREATE that key first — and an empty file is listed
// by `storageList` and served by both read paths, which fall back to a default
// content type when the sidecar is missing. Discarding a write is routine here
// (any upstream stream error takes that path), so a discarded write of a new
// key removes the file it created; an overwrite keeps the previous object,
// whose bytes the swap file never touched.

const _fileWriters = new Map();
let _nextFileWriterId = 1;

/** Whether an upload of the file at `path` is still arriving. */
function isArriving(path) {
    return [..._fileWriters.values()].some(({ folder, key }) => `${folder}/${key}` === path);
}

/**
 * Open `folder/key` for a chunked write.
 *
 * @param {string} folder
 * @param {string} key
 * @returns {Promise<string>} the id the chunk/finish/abort calls take.
 */
export function storagePutStreamStart(folder, key) {
    return writing(folder, key, () => startUpload(folder, key));
}

async function startUpload(folder, key) {
    const storageRoot = await getStorageRoot(true);
    const folderHandle = await getFolderHandle(storageRoot, folder, true);
    const { dirs, leaf } = splitKey(key);
    const parent = await getKeyParent(folderHandle, dirs, true);

    // Whether this write is what brings the key into existence decides what a
    // discard has to clean up; see `discardWriter`.
    let created = false;
    let fileHandle;
    try {
        fileHandle = await parent.getFileHandle(leaf);
    } catch (e) {
        if (e && e.name !== 'NotFoundError') {
            throw e;
        }
        await removeLeftSidecar(parent, leaf);
        fileHandle = await parent.getFileHandle(leaf, { create: true });
        created = true;
    }
    const writable = await fileHandle.createWritable();
    // WebKit removes a file that is being written.
    const letGo = key.endsWith(SWAP_SUFFIX) ? await holdSwapName(`${folder}/${key}`) : () => {};

    const id = `write-${_nextFileWriterId++}`;
    _fileWriters.set(id, { folder, key, writable, parent, leaf, size: 0, created, letGo });
    return id;
}

/**
 * Remove the sidecar of a file that is gone, which a removal leaves when it is
 * cut short. So a sidecar that is there when the upload ends (`isStored`) is
 * newer than the upload.
 *
 * @param {FileSystemDirectoryHandle} parent
 * @param {string} leaf
 */
async function removeLeftSidecar(parent, leaf) {
    try {
        await parent.removeEntry(metaName(leaf));
    } catch (e) {
        if (e && e.name !== 'NotFoundError') {
            throw e;
        }
    }
}

/**
 * Append one chunk. Throws on an unknown id for the same reason
 * `readerNextChunk` does: silently dropping bytes would produce a short object
 * that reports success.
 *
 * @param {string} id
 * @param {Uint8Array} chunk - with its buffer to itself, as `storagePut`'s data
 */
export async function storagePutStreamChunk(id, chunk) {
    const entry = _fileWriters.get(id);
    if (!entry) {
        throw new Error(`storagePutStreamChunk: unknown writer id ${JSON.stringify(id)}`);
    }
    await entry.writable.write(chunk);
    entry.size += chunk.byteLength;
}

/**
 * Close the file and write its metadata sidecar — the same sidecar
 * `storagePut` writes, with the size counted from the chunks that actually
 * arrived.
 *
 * There is no OPFS transaction across those two files, so this rejects rather
 * than leaving a half-finished object wherever it can: a failed `close()`
 * discards the writer (and, for a key this write created, the file itself), and
 * a failed sidecar write removes a created key's body. The one residual is an
 * OVERWRITE whose sidecar write fails — the previous bytes are already gone by
 * then, so the new body stays under the previous sidecar. `storage.rs`'s
 * `put_streaming` doc states all three cases.
 *
 * @param {string} id
 * @param {string} contentType
 */
export async function storagePutStreamFinish(id, contentType) {
    const entry = _fileWriters.get(id);
    if (!entry) {
        throw new Error(`storagePutStreamFinish: unknown writer id ${JSON.stringify(id)}`);
    }
    await ending(entry, () => finishUpload(id, entry, contentType));
}

async function finishUpload(id, entry, contentType) {
    // `close()` is what commits the swap file, so it is exactly where a quota
    // failure surfaces — and it is the one step here that can fail while the
    // writer is still open. The bookkeeping entry therefore survives until it
    // resolves, and this discards the writer itself rather than relying on the
    // caller's abort: dropping the entry first would leave the writer open for
    // the life of the Service Worker, which is the failure the note above this
    // registry warns about.
    try {
        await entry.writable.close();
    } catch (e) {
        await discardWriter(id);
        throw e;
    }

    // The body is committed and the writer closed; only the two files can still
    // need cleaning up.
    _fileWriters.delete(id);

    const meta = { content_type: contentType, size: entry.size };
    try {
        const metaHandle = await entry.parent.getFileHandle(metaName(entry.leaf), { create: true });
        const metaWritable = await metaHandle.createWritable();
        await metaWritable.write(JSON.stringify(meta));
        await metaWritable.close();
    } catch (e) {
        // A committed body with no sidecar would be listed and served as a
        // valid object while this call reports failure. That is removable for a
        // key this write created; for an overwrite the previous bytes are
        // already gone, so the new body stays under the previous sidecar and
        // `storage.rs::put_streaming` documents that residual.
        await removeCreatedFiles(entry);
        throw e;
    }
}

/**
 * Abandon a chunked write: let go of the file, and remove it if this write is
 * what created it, so an interrupted upload of a NEW key leaves nothing listed
 * or gettable. Idempotent and non-throwing — every Rust error path calls it, and
 * a failure to clean up must not replace the error that caused the abort.
 *
 * @param {string} id
 */
export async function storagePutStreamAbort(id) {
    const entry = _fileWriters.get(id);
    if (entry) {
        await ending(entry, () => discardWriter(id));
    }
}

/**
 * Release a writer and undo whatever it brought into existence: abort the
 * writable (which lets go of the file and discards the swap file), then
 * remove the target file if this write is what created it.
 *
 * Never throws — every caller either has an error to report already or is a
 * Rust cleanup path with nowhere to report one.
 *
 * @param {string} id
 */
async function discardWriter(id) {
    const entry = _fileWriters.get(id);
    if (!entry) {
        return;
    }
    _fileWriters.delete(id);
    try {
        await entry.writable.abort();
    } catch (_e) {
        // Already closed or the handle is gone; the file is let go either way.
    }
    await removeCreatedFiles(entry);
}

/**
 * The turn an upload ends in, one way or the other. Another write may have
 * stored an object under the key since this one created it. Then this one is an
 * overwrite like any other, and cleans nothing up.
 *
 * @param {{folder: string, key: string, created: boolean, letGo: () => void}} entry
 * @param {() => Promise<void>} work
 */
function ending(entry, work) {
    return writing(entry.folder, entry.key, async () => {
        try {
            if (entry.created && (await isStored(entry))) entry.created = false;
            await work();
        } finally {
            entry.letGo();
        }
    });
}

/**
 * Whether an object is stored under the key. Its sidecar says so, and not its
 * size: an empty object has one too, and the file of an upload that is still
 * arriving has none.
 *
 * @param {{parent: FileSystemDirectoryHandle, leaf: string}} entry
 * @returns {Promise<boolean>} `true` also when the browser does not say.
 */
async function isStored({ parent, leaf }) {
    try {
        await parent.getFileHandle(metaName(leaf));
        return true;
    } catch (e) {
        return e?.name !== 'NotFoundError';
    }
}

/**
 * Remove the object and sidecar a discarded write created. A no-op for an
 * overwrite: that key's previous object is still the right answer, and the swap
 * file never touched it.
 *
 * @param {{parent: FileSystemDirectoryHandle, leaf: string, created: boolean}} entry
 */
async function removeCreatedFiles(entry) {
    if (!entry.created) {
        return;
    }
    for (const name of [entry.leaf, metaName(entry.leaf)]) {
        try {
            await entry.parent.removeEntry(name);
        } catch (_e) {
            // Never written, or already gone.
        }
    }
}

/**
 * Streaming counterpart of `httpFetch`: resolve the response head eagerly and
 * hand back a reader id for the body instead of the bytes.
 *
 * The request `init` is `httpFetch`'s, `redirect: 'error'` included — see that
 * function for why refusing a redirect is half of the outbound SSRF gate. The
 * two must not drift, so the init is built once in `fetchInit`.
 *
 * Unlike `httpFetch` this takes no byte cap: the cap on a streamed response is
 * a running total the Rust consumer keeps, because it is the side that decides
 * what to do with the bytes already delivered.
 *
 * @param {string} method
 * @param {string} url
 * @param {string} headersJson
 * @param {Uint8Array} body
 * @returns {{status: number, headers: [string, string][], stream_id: string|null}}
 *   `stream_id` is `null` for a bodyless response (204, HEAD).
 */
export async function httpFetchStream(method, url, headersJson, body) {
    const response = await fetch(url, fetchInit(method, headersJson, body));

    const responseHeaders = [];
    response.headers.forEach((value, name) => {
        responseHeaders.push([name, value]);
    });

    return {
        status: response.status,
        headers: responseHeaders,
        stream_id: response.body ? registerByteReader(response.body.getReader()) : null,
    };
}

// A zip of a site, read in the browser: one that a site made (`download.rs`),
// or that somebody packed on a computer or a phone.
//
// It is somebody else's file, and nothing in it is believed. What it says about
// its sizes only makes them count sooner: a file is unpacked no further than to
// the size it is said to have, and all of them together are no larger than the
// limits of the site. The time all of this takes grows only with the length.
//
// A browser unpacks it, with `DecompressionStream('deflate-raw')`. Safari has
// that from 16.4 on, so whoever uses this asks [`canReadZips`] first.

/** Why a zip is not opened, for whoever chose it, and the file that it is about. */
export class ZipRefused extends Error {
  constructor(sentence, path = '') {
    super(sentence);
    this.path = path;
  }
}

const NO_ZIP = 'This is not a zip file that can be opened here.';
const FOR_LARGE_FILES =
  'This zip is of a kind for very large files. Pack the files again as an ordinary zip.';
const LOCKED = 'This zip is packed with a password. Pack it again without one.';
const DAMAGED = 'This zip is damaged. Make or download it once more, and open that one.';
const NOT_READ = 'This file could not be read. Choose it once more.';
const NO_FILES = 'There are no files of a site in this zip.';
const TOO_MANY_MESSAGES =
  'This zip holds more messages than can be opened here. Download the site without its messages, ' +
  'and open that zip.';
const BAD_NAME =
  'A file in this zip has a name that cannot be used. Rename it, and pack the files again:';

/** What a site puts into its zip beside the pages. */
const ABOUT = 'impresspress-site.json';
const MESSAGES = 'messages.json';
const READ_ME = 'README.txt';

const MB = 1024 * 1024;
const MOST_ABOUT_BYTES = 10_000;
const MOST_MESSAGE_BYTES = 50 * MB;
/** What a zip can have besides, such as files that computers add to a folder. */
const MOST_OTHER_BYTES = 10 * MB;
/** A path that a site takes, with `site/` and one folder around it. */
const MOST_NAME_BYTES = 1024 + 5 + 256;

/** How much is unpacked at once: it can become a thousand times as much. */
const PIECE = 4096;

const END = 0x06054b50;
const END_BYTES = 22;
const LISTED = 0x02014b50;
const LISTED_BYTES = 46;
const LOCAL = 0x04034b50;
const LOCAL_BYTES = 30;
const IS_LOCKED = 1;
const IS_UTF8 = 0x800;

/** Whether this browser can unpack a zip. */
export function canReadZips() {
  try {
    return Boolean(new DecompressionStream('deflate-raw'));
  } catch {
    return false;
  }
}

/**
 * What is in the zip `file`, when it fits a site with these `limits`:
 *
 * - `files`, those of the site, each `{path, bytes}`,
 * - `from`, the `{address, version, published_at}` of the site that made it, or
 *   `null`,
 * - `messages`, those that the site took, or `null`.
 *
 * `takes` says what fits, for whoever chose a zip with more.
 *
 * Throws [`ZipRefused`] for a zip that cannot be opened.
 */
export async function readZip(file, limits, takes = yourSiteTakes) {
  if (file.size > limits.max_site_bytes + MOST_MESSAGE_BYTES + MOST_OTHER_BYTES) {
    throw new ZipRefused(`This file is too large. ${takes(limits)}`);
  }
  let buffer;
  try {
    buffer = await file.arrayBuffer();
  } catch {
    throw new ZipRefused(NOT_READ);
  }
  const listed = entriesOf(buffer);
  // Two that share a part of the zip would be unpacked from it twice.
  const packed = listed.reduce((sum, entry) => sum + entry.packed, 0);
  if (packed > buffer.byteLength) throw new ZipRefused(DAMAGED);
  const all = contentsOf(listed);
  if (all.some((entry) => entry.flags & IS_LOCKED)) throw new ZipRefused(LOCKED);

  const about = await aboutOf(all, buffer);
  const pages = all.filter(({ name }) => {
    if (about?.pages) return name.startsWith(about.pages);
    return !about || (name !== ABOUT && !(about.readme && name === READ_ME));
  });
  const files = pages.map((entry) => ({
    entry,
    path: entry.name.slice(about?.pages.length ?? 0),
  }));
  isWithin(files, limits, takes);
  const taken = [];
  for (const { entry, path } of files) taken.push({ path, bytes: await unpack(entry, buffer) });
  return {
    files: taken,
    from: about?.from ?? null,
    messages: about?.pages ? await messagesOf(all, buffer) : null,
  };
}

/** How much fits, as `100 files with 10 MB together`. */
export function amountOf({ max_files, max_site_bytes }) {
  return `${max_files.toLocaleString()} files with ${max_site_bytes / MB} MB together`;
}

function yourSiteTakes(limits) {
  return `Your site takes up to ${amountOf(limits)}.`;
}

/** Refuse `files` that are none for a site, or more than it takes. */
function isWithin(files, limits, takes) {
  if (files.length === 0) throw new ZipRefused(NO_FILES);
  if (files.length > limits.max_files) {
    const count = files.length.toLocaleString();
    throw new ZipRefused(`There are ${count} files in this zip. ${takes(limits)}`);
  }
  let bytes = 0;
  for (const { entry, path } of files) {
    const isInside = path.split('/').every((part) => part && part !== '.' && part !== '..');
    if (!isInside) throw new ZipRefused(BAD_NAME, path);
    if (entry.size > limits.max_file_bytes) {
      const most = `${Math.floor(limits.max_file_bytes / 1024).toLocaleString()} KB`;
      throw new ZipRefused(
        `A file in this zip is larger than the ${most} that one can have:`,
        path,
      );
    }
    bytes += entry.size;
  }
  if (bytes > limits.max_site_bytes) {
    throw new ZipRefused(`The files in this zip are too large together. ${takes(limits)}`);
  }
}

/** What the zip lists, in its order. */
function entriesOf(buffer) {
  const view = new DataView(buffer);
  const length = buffer.byteLength;
  // A comment of up to 65,535 bytes can be behind the end.
  let end = length - END_BYTES;
  const isEnd = (at) =>
    view.getUint32(at, true) === END && at + END_BYTES + view.getUint16(at + 20, true) === length;
  while (end >= 0 && !isEnd(end)) end = end > length - END_BYTES - 0xffff ? end - 1 : -1;
  if (end < 0) throw new ZipRefused(NO_ZIP);

  const count = view.getUint16(end + 10, true);
  let at = view.getUint32(end + 16, true);
  // These numbers are somewhere else, in a form of zip (ZIP64) for larger ones.
  if (count === 0xffff || at === 0xffffffff) throw new ZipRefused(FOR_LARGE_FILES);
  const entries = [];
  for (let n = 0; n < count; n += 1) {
    if (at + LISTED_BYTES > end || view.getUint32(at, true) !== LISTED) {
      throw new ZipRefused(NO_ZIP);
    }
    const [nameBytes, extraBytes, commentBytes] = [28, 30, 32].map((it) =>
      view.getUint16(at + it, true),
    );
    if (at + LISTED_BYTES + nameBytes > end) throw new ZipRefused(NO_ZIP);
    const flags = view.getUint16(at + 8, true);
    const sizes = [20, 24, 42].map((it) => view.getUint32(at + it, true));
    if (sizes.includes(0xffffffff)) throw new ZipRefused(FOR_LARGE_FILES);
    const [packed, size, offset] = sizes;
    entries.push({
      flags,
      method: view.getUint16(at + 10, true),
      crc: view.getUint32(at + 16, true),
      packed,
      size,
      offset,
      name: nameOf(new Uint8Array(buffer, at + LISTED_BYTES, nameBytes), flags),
    });
    at += LISTED_BYTES + nameBytes + extraBytes + commentBytes;
  }
  return entries;
}

// What Windows writes for these letters in a name when it does not use UTF-8.
// The others differ from country to country.
const OF_WINDOWS = new Map([
  ...Array.from('ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ', (letter, n) => [0x80 + n, letter]),
  ...Array.from('áíóúñÑªº', (letter, n) => [0xa0 + n, letter]),
  [0xe1, 'ß'],
]);

/**
 * The name `bytes`, with a `/` between folders, which some programs on Windows
 * write as a `\`, and with each accent and its letter in one, which a Mac
 * stores as two.
 */
function nameOf(bytes, flags) {
  let name;
  try {
    if (bytes.length > MOST_NAME_BYTES) throw new RangeError();
    // Many write UTF-8 and do not say so.
    name = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    const letters = Array.from(bytes, (byte) =>
      byte < 0x80 ? String.fromCharCode(byte) : (OF_WINDOWS.get(byte) ?? '\ufffd'),
    );
    name = letters.slice(0, 100).join('');
    if (flags & IS_UTF8 || letters.length > 100 || name.includes('\ufffd')) {
      throw new ZipRefused(BAD_NAME, name);
    }
  }
  return name
    .replace(/\\/g, '/')
    .replace(/^(\.\/)+/, '')
    .normalize('NFC');
}

/** What a Mac or Windows adds to a folder. */
const ADDED = /^__MACOSX\/|(^|\/)(\.DS_Store|\._[^/]*|Thumbs\.db|desktop\.ini)$/i;

/**
 * The files among `entries`, without what computers add. When all of them are
 * in one folder that is a site, their names are those in there: so it is packed
 * by whoever presses on the folder.
 */
function contentsOf(entries) {
  const files = entries.filter(({ name }) => !/(^|\/)$/.test(name) && !ADDED.test(name));
  const [folder] = /^[^/]*\//.exec(files[0]?.name) ?? [];
  const isSite =
    folder &&
    files.every(({ name }) => name.startsWith(folder)) &&
    files.some(({ name }) => name === `${folder}index.html` || name === folder + ABOUT);
  if (!isSite) return files;
  return files.map((entry) => ({ ...entry, name: entry.name.slice(folder.length) }));
}

/** The JSON in the file `name`, or `undefined` without one. */
async function jsonOf(entries, buffer, name) {
  const entry = entries.find((it) => it.name === name);
  if (!entry) return undefined;
  const bytes = await unpack(entry, buffer);
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new ZipRefused(DAMAGED);
  }
}

/** What the zip says about itself, or `null` when no site made it. */
async function aboutOf(entries, buffer) {
  const entry = entries.find((it) => it.name === ABOUT);
  if (!entry) return null;
  if (entry.size > MOST_ABOUT_BYTES) throw new ZipRefused(NO_ZIP);
  const says = await jsonOf(entries, buffer, ABOUT);
  if (says?.format !== 1 || !['', 'site/'].includes(says.pages)) throw new ZipRefused(NO_ZIP);
  const { address, version, published_at } = says;
  const isKnown =
    typeof address === 'string' &&
    Number.isSafeInteger(version) &&
    version > 0 &&
    typeof published_at === 'string' &&
    !Number.isNaN(Date.parse(published_at));
  return {
    pages: says.pages,
    readme: says.readme === true,
    from: isKnown ? { address, version, published_at } : null,
  };
}

async function messagesOf(entries, buffer) {
  const entry = entries.find((it) => it.name === MESSAGES);
  if (entry?.size > MOST_MESSAGE_BYTES) throw new ZipRefused(TOO_MANY_MESSAGES);
  const says = await jsonOf(entries, buffer, MESSAGES);
  if (says === undefined) return null;
  if (!Array.isArray(says?.messages)) throw new ZipRefused(DAMAGED);
  return says.messages.map((it) => {
    const { name, email, message, created_at } = it ?? {};
    if ([name, email, message, created_at].some((text) => typeof text !== 'string')) {
      throw new ZipRefused(DAMAGED);
    }
    return { name, email, message, created_at };
  });
}

/** The content of `entry`, which has the size and the checksum that it says. */
async function unpack({ offset, packed, size, method, crc }, buffer) {
  const length = buffer.byteLength;
  const view = new DataView(buffer);
  if (offset + LOCAL_BYTES > length || view.getUint32(offset, true) !== LOCAL) {
    throw new ZipRefused(DAMAGED);
  }
  const names = view.getUint16(offset + 26, true) + view.getUint16(offset + 28, true);
  const start = offset + LOCAL_BYTES + names;
  if (start + packed > length) throw new ZipRefused(DAMAGED);
  if (method !== 0 && method !== 8) throw new ZipRefused(NO_ZIP);
  const from = new Uint8Array(buffer, start, packed);
  const bytes = method === 0 ? from.slice() : await inflated(from, size);
  if (bytes?.length !== size || checksum(bytes) !== crc) throw new ZipRefused(DAMAGED);
  return bytes.buffer;
}

/** `packed` as it was, or `null` when that is not `size` bytes. */
async function inflated(packed, size) {
  const bytes = new Uint8Array(size);
  let at = 0;
  let filled = 0;
  const pieces = new ReadableStream({
    pull(to) {
      if (at >= packed.length) return to.close();
      to.enqueue(packed.slice(at, at + PIECE));
      at += PIECE;
    },
  });
  const reader = pieces.pipeThrough(new DecompressionStream('deflate-raw')).getReader();
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return filled === size ? bytes : null;
      // Throws at the first piece that has no room, and nothing more is unpacked.
      bytes.set(value, filled);
      filled += value.length;
    }
  } catch {
    // What becomes of the rest is nobody's concern.
    reader.cancel().catch(() => {});
    return null;
  }
}

const CRC = Uint32Array.from({ length: 256 }, (_, n) => {
  for (let bit = 0; bit < 8; bit += 1) n = n & 1 ? (n >>> 1) ^ 0xedb88320 : n >>> 1;
  return n;
});

/** The CRC-32 of `bytes`. */
function checksum(bytes) {
  let crc = 0xffffffff;
  for (const byte of bytes) crc = (crc >>> 8) ^ CRC[(crc ^ byte) & 0xff];
  return (crc ^ 0xffffffff) >>> 0;
}

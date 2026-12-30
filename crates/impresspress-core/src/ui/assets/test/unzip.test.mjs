// Reading a zip of a site in the browser (`unzip.js`). Run with
// `node --test crates/impresspress-core/src/ui/assets/test/*.test.mjs`.
//
// `fixtures/ours*.zip` are what a site makes: `tests/site_download.rs` compares
// them. `command-line.zip` was made by `zip -r` on Linux. What a Mac and
// Windows write is put together here from what is known of their zips.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { pack } from './pack.mjs';

const source = fs.readFileSync(new URL('../unzip.js', import.meta.url), 'utf8');
const { canReadZips, readZip, ZipRefused } = await import(
  `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`
);

const LIMITS = {
  max_files: 100,
  max_site_bytes: 10 * 1024 * 1024,
  max_file_bytes: 512 * 1024,
};
const fixture = (name) => fs.readFileSync(new URL(`fixtures/${name}`, import.meta.url));
const read = (bytes, limits = LIMITS) => readZip(new Blob([bytes]), limits);
const text = (bytes) => new TextDecoder().decode(bytes);
/** The files of a zip, by their paths. */
const filesOf = ({ files }) =>
  Object.fromEntries(
    files.map(({ path, bytes }) => {
      assert.ok(bytes instanceof ArrayBuffer);
      return [path, text(bytes)];
    }),
  );
const refused = (bytes, sentence, path = '', limits = LIMITS) =>
  assert.rejects(read(bytes, limits), (error) => {
    assert.ok(error instanceof ZipRefused, error.stack);
    assert.match(error.message, sentence);
    assert.equal(error.path, path);
    return true;
  });
const about = (more) => ({
  name: 'impresspress-site.json',
  content: JSON.stringify({ format: 1, pages: '', readme: true, ...more }),
});
const page = { name: 'index.html', content: 'start' };

test('our own zip comes back as it was', async () => {
  const pages = {
    'café & more.html': '<h1>Café</h1>',
    'images/dot.png': text(new Uint8Array([0, 159, 146, 150, 13, 10])),
    'index.html': '<h1>Bakery</h1>\r\n'.repeat(3),
  };
  const from = { address: 'https://bakery.example', version: 1 };
  const without = await read(fixture('ours.zip'));
  assert.deepEqual(filesOf(without), pages);
  assert.deepEqual([without.from, without.messages], [from, null]);

  const whole = await read(fixture('ours-with-messages.zip'));
  assert.deepEqual(filesOf(whole), pages);
  assert.deepEqual(whole.from, from);
  assert.deepEqual(whole.messages[1], {
    name: 'Visitor 1',
    email: 'ann@example.test',
    message: 'Text 1\n<b>\u{1f370}</b>',
    created_at: '2026-05-01T00:01:00+00:00',
  });
  assert.equal(whole.messages.length, 2);
});

const SITE = {
  'index.html': 'start',
  'images/a.png': 'a picture',
  'café.html': 'coffee',
};

test('zips of the Mac, Windows and the command line open', async () => {
  // A Mac puts the folder that was pressed on into the zip, and beside it what
  // it keeps about each file. It says neither that names are UTF-8 nor, ahead
  // of a file, how large it is, and stores an accent as a letter of its own.
  const ofMac = pack(
    [
      ['bakery/'],
      ['bakery/index.html', 'start'],
      ['__MACOSX/bakery/._index.html', 'about it'],
      ['bakery/.DS_Store', 'the window'],
      ['bakery/images/'],
      ['bakery/images/a.png', 'a picture'],
      ['bakery/images/.DS_Store', 'the window'],
      ['bakery/cafe\u0301.html', 'coffee'],
    ].map(([name, content]) => ({
      name,
      content,
      isDeflated: Boolean(content),
      isStreamed: Boolean(content),
      extra: 'UX\x04\x00time',
    })),
  );
  assert.deepEqual(filesOf(await read(ofMac)), SITE);

  // Windows writes an é as one byte of its own, and older programs a \.
  const ofWindows = pack([
    { ...page, isDeflated: true },
    { name: 'images\\', content: '' },
    { name: 'images\\a.png', content: 'a picture' },
    { name: Buffer.from('caf\x82.html', 'latin1'), content: 'coffee' },
    { name: 'images/Thumbs.db', content: 'small pictures' },
  ]);
  assert.deepEqual(filesOf(await read(ofWindows)), SITE);

  const { files, from, messages } = await read(fixture('command-line.zip'));
  assert.deepEqual([from, messages], [null, null]);
  const paths = files.map(({ path }) => path).sort();
  assert.deepEqual(paths, ['café.html', 'images/dot.png', 'index.html', 'style.css']);
  assert.equal(filesOf({ files })['index.html'], '<h1>Bakery</h1>\n'.repeat(20));
});

test('a zip that was unpacked and packed again opens too', async () => {
  // As a folder, after a phone or a computer made one of the zip.
  const messages = {
    name: 'bakery (1)/messages.json',
    content: '{"messages":[]}',
  };
  const again = pack([
    { name: 'bakery (1)/README.txt', content: 'ours' },
    { name: 'bakery (1)/site/index.html', content: 'start' },
    { name: 'bakery (1)/site/README.txt', content: 'mine' },
    messages,
    { ...about({ pages: 'site/' }), name: 'bakery (1)/impresspress-site.json' },
  ]);
  const zip = await read(again);
  assert.deepEqual(filesOf(zip), {
    'index.html': 'start',
    'README.txt': 'mine',
  });
  assert.deepEqual(zip.messages, []);

  for (const [entries, paths] of [
    // The pages alone, from a folder.
    [
      ['site/index.html', 'site/a/b.html', 'notes.txt'],
      ['index.html', 'a/b.html'],
    ],
    // This is no folder of a site: everything is as it is.
    [
      ['index.html', 'a/index.html'],
      ['index.html', 'a/index.html'],
    ],
    [
      ['a/index.html', 'b/index.html'],
      ['a/index.html', 'b/index.html'],
    ],
    [['a/start.html'], ['a/start.html']],
    [
      ['./index.html', './a.css'],
      ['index.html', 'a.css'],
    ],
  ]) {
    const { files } = await read(pack(entries.map((name) => ({ name }))));
    assert.deepEqual(
      files.map(({ path }) => path),
      paths,
    );
  }
});

test('only a read-me of ours is left out', async () => {
  const readMe = { name: 'README.txt', content: 'read me' };
  const paths = async (...entries) => Object.keys(filesOf(await read(pack(entries))));
  assert.deepEqual(await paths(page, readMe), ['index.html', 'README.txt']);
  assert.deepEqual(await paths(page, readMe, about({ readme: false })), [
    'index.html',
    'README.txt',
  ]);
  assert.deepEqual(await paths(page, readMe, about()), ['index.html']);
});

/** How many bytes `work` unpacks, whether or not they are used. */
async function unpackedBy(work) {
  const Real = globalThis.DecompressionStream;
  let bytes = 0;
  globalThis.DecompressionStream = class {
    constructor(format) {
      const { readable, writable } = new Real(format);
      const count = new TransformStream({
        transform(piece, to) {
          bytes += piece.length;
          to.enqueue(piece);
        },
      });
      return { writable, readable: readable.pipeThrough(count) };
    }
  };
  try {
    await work();
  } finally {
    globalThis.DecompressionStream = Real;
  }
  return bytes;
}

test('a zip that grows past the limits is stopped', async () => {
  const zeros = Buffer.alloc(10 * 1024 * 1024);
  const large = { name: 'a.png', content: zeros, isDeflated: true };
  // It says how large it is, and then nothing is unpacked.
  const honest = () => refused(pack([large]), /larger than the 512 KB/, 'a.png');
  assert.equal(await unpackedBy(honest), 0);
  // It says less, and is unpacked as far as it says. One piece becomes 4 MB.
  const lies = { ...large, says: { size: 1000 } };
  const bytes = await unpackedBy(() => refused(pack([lies]), /damaged/));
  assert.ok(bytes < 6 * 1024 * 1024, `${bytes}`);

  const many = (count, size) =>
    pack(
      Array.from({ length: count }, (_, n) => ({
        name: `${n}.png`,
        content: Buffer.alloc(size),
        isDeflated: true,
      })),
    );
  assert.equal((await read(many(20, 512 * 1024))).files.length, 20);
  await refused(
    many(21, 512 * 1024),
    /too large together\. Your site takes up to 100 files with 10 MB/,
  );
  await refused(many(101, 0), /There are 101 files in this zip/);
  assert.equal((await read(many(101, 0), { ...LIMITS, max_files: 101 })).files.length, 101);

  // One piece of the zip as the content of many files.
  const [first, ...others] = Array.from({ length: 100 }, (_, n) => ({
    name: `${n}.png`,
    content: Buffer.alloc(512 * 1024),
    isDeflated: true,
    says: { offset: 0 },
  }));
  await refused(pack([first, ...others]), /too large together/);
});

test('what is no file of a site does not count', async () => {
  const more = Array.from({ length: 300 }, (_, n) => ({
    name: `__MACOSX/${n}`,
    content: 'x',
  }));
  assert.deepEqual(filesOf(await read(pack([page, ...more]))), {
    'index.html': 'start',
  });
});

test('a path out of the zip is refused', async () => {
  for (const [name, path] of [
    ['../index.html'],
    ['a/../../index.html'],
    ['/index.html'],
    ['a//b.html'],
    ['a/./b.html'],
    ['..\\index.html', '../index.html'],
  ]) {
    await refused(pack([page, { name }]), /name that cannot be used/, path ?? name);
  }
  const long = 'a'.repeat(1100);
  await refused(pack([{ name: long }]), /name that cannot be used/, long.slice(0, 100));
  const unknown = Buffer.from('\x8f\xe0.html', 'latin1');
  await refused(pack([{ name: unknown }]), /name that cannot be used/, 'Å\ufffd.html');
  // One like those of every object is a name like any other.
  const { files } = await read(pack([page, { name: '__proto__' }, { name: 'constructor' }]));
  assert.deepEqual(
    files.map(({ path }) => path),
    ['index.html', '__proto__', 'constructor'],
  );
});

test('a cut or locked zip says so', async () => {
  const good = pack([{ ...page, isDeflated: true }], {
    comment: 'a comment PK\x05\x06 of it',
  });
  assert.deepEqual(filesOf(await read(good)), { 'index.html': 'start' });
  const NO_ZIP = /^This is not a zip file that can be opened here\.$/;
  for (const length of [0, 1, 21, 22, 40, good.length - 1]) {
    await refused(good.subarray(0, length), NO_ZIP);
  }
  await refused(Buffer.from('<h1>A page</h1>'.repeat(100)), NO_ZIP);
  await refused(good.subarray(3), NO_ZIP);
  await refused(pack([page], { count: 2 }), NO_ZIP);
  await refused(pack([page], { count: 0xffff }), NO_ZIP);
  await refused(pack([{ ...page, says: { size: 0xffffffff } }]), NO_ZIP);
  await refused(pack([{ ...page, says: { method: 14 } }]), NO_ZIP);
  await refused(pack([]), /There are no files of a site/);
  await refused(pack([{ ...page, says: { flags: 1 } }]), /^This zip is packed with a password/);

  const packed = { ...page, isDeflated: true };
  for (const says of [
    ...[{ crc: 1 }, { size: 4 }, { size: 6 }, { packed: 3 }, { packed: 60_000 }],
    ...[{ offset: 1 }, { offset: 60_000 }, { method: 0 }],
  ]) {
    await refused(pack([{ ...packed, says }]), /^This zip is damaged/);
  }
  await refused(pack([{ ...page, says: { method: 8 } }]), /damaged/);
});

test('what the zip says about itself is not believed', async () => {
  const from = async (more) => (await read(pack([page, about(more)]))).from;
  const good = { address: 'https://a.example', version: 3 };
  assert.deepEqual(await from({ ...good, more: 1 }), good);
  for (const wrong of [
    ...[{ address: null }, { address: ['https://a.example'] }, { version: '3' }],
    ...[{ version: 0 }, { version: 1.5 }, { version: 1e300 }, { version: undefined }],
  ]) {
    assert.equal(await from({ ...good, ...wrong }), null, JSON.stringify(wrong));
  }
  for (const wrong of [{ format: 2 }, { pages: '../' }, { pages: 'images/' }, { pages: null }]) {
    await refused(pack([page, about(wrong)]), /not a zip file that can be opened here/);
  }
  const name = 'impresspress-site.json';
  await refused(pack([page, { name, content: 'null' }]), /not a zip file/);
  await refused(pack([page, { name, content: '{' }]), /damaged/);
  await refused(pack([page, { name, content: ' '.repeat(10_001) }]), /not a zip file/);
});

test('messages are four texts each, or the zip is refused', async () => {
  const one = {
    name: 'Ann',
    email: 'a@b.example',
    message: '<b>',
    created_at: '2026-05-01',
  };
  const zip = (content) =>
    pack([
      { name: 'site/index.html' },
      about({ pages: 'site/' }),
      { name: 'messages.json', content, isDeflated: true },
    ]);
  const list = (...messages) => zip(JSON.stringify({ messages }));
  assert.deepEqual((await read(list({ ...one, id: 'x', more: {} }))).messages, [one]);
  assert.deepEqual((await read(list())).messages, []);
  for (const wrong of [null, 'text', { ...one, name: 1 }, { ...one, message: undefined }]) {
    await refused(list(one, wrong), /damaged/);
  }
  for (const wrong of ['', '[]', 'null', '{"messages":{"length":1}}']) {
    await refused(zip(wrong), /damaged/);
  }
  const large = { name: 'messages.json', says: { size: 50 * 1024 * 1024 + 1 } };
  await refused(
    pack([{ name: 'site/index.html' }, about({ pages: 'site/' }), large]),
    /more messages than can be opened here\. Download the site without its messages/,
  );
});

test('a file that is too large or cannot be read is not opened', async () => {
  let isRead = false;
  const file = {
    size: 200 * 1024 * 1024,
    arrayBuffer() {
      isRead = true;
      throw new Error('gone');
    },
  };
  await assert.rejects(readZip(file, LIMITS), /too large/);
  assert.equal(isRead, false);
  await assert.rejects(readZip({ ...file, size: 10 }, LIMITS), /Choose it once more/);
});

test('the time that a zip takes grows only with its length', async () => {
  const time = async (bytes) => {
    const began = performance.now();
    await read(bytes).catch(() => {});
    return performance.now() - began;
  };
  const folders = Array.from({ length: 60_000 }, (_, n) => ({
    name: `${n}/a/`,
  }));
  const files = Array.from({ length: 60_000 }, (_, n) => ({ name: `${n}/a` }));
  const ends = Buffer.alloc(8 * 1024 * 1024, 'PK\x05\x06');
  for (const bytes of [pack(folders), pack(files), pack([{ name: 'a' }]), ends]) {
    assert.ok((await time(bytes)) < 5000);
  }
});

test('a browser that cannot unpack is known before', (t) => {
  assert.equal(canReadZips(), true);
  const { DecompressionStream } = globalThis;
  t.after(() => (globalThis.DecompressionStream = DecompressionStream));
  // Safari before 16.4 has none, and others knew only other formats at first.
  delete globalThis.DecompressionStream;
  assert.equal(canReadZips(), false);
  globalThis.DecompressionStream = class {
    constructor() {
      throw new TypeError('Unsupported compression format');
    }
  };
  assert.equal(canReadZips(), false);
});

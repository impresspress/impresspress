// What a new page takes of the site's files to be seen (`preview.js`), and which
// file an address means (`markup.js`). What a browser makes of the whole page,
// and that the frame loads nothing, is in the browser test.
import test from 'node:test';
import assert from 'node:assert/strict';
import {
  addressOf,
  choices,
  closed,
  filesOf,
  fileNames,
  namesBeside,
  pageForFrame,
  scripts,
  textOf,
  withNames,
  withPictures,
} from './load.mjs';

const ORIGIN = 'https://bakery.example';
const bytes = (text) => new TextEncoder().encode(text).buffer;

test('an address means the files that the site looks for', () => {
  for (const [address, names] of [
    ['/', ['index.html']],
    ['/about', ['about', 'about.html', 'about/index.html']],
    ['/about.html', ['about.html']],
    ['/cakes/', ['cakes', 'cakes.html', 'cakes/index.html']],
    ['/v1.2/notes', ['v1.2/notes', 'v1.2/notes.html', 'v1.2/notes/index.html']],
    ['/v1.2', ['v1.2']],
    ['/My%20Photo.png', ['My Photo.png']],
    ['/My Photo.png', ['My Photo.png']],
    ['/a%2520b.png', ['a%20b.png']],
    ['/100%.png', ['100%.png']],
    ['/caf%C3%A9.png', ['café.png']],
    ['/caf%c3%a9.png', ['café.png']],
    ['/café.png', ['café.png']],
    ['/%61.css', ['a.css']],
    ['/x/../a.css', ['a.css']],
    ['/x//a.css', ['x/a.css']],
    ['/.well-known/x.txt', ['.well-known/x.txt']],
    ['/.git/config', []],
    ['/docs/.hidden.html', []],
    ['/a%2Fb', []],
    ['/a%5Cb', []],
    ['/%FF', []],
    ['/a%00', []],
  ]) {
    assert.deepEqual(fileNames(new URL(address, ORIGIN)), names, address);
  }
  for (const path of ['a/My Photo.png', 'café.png', 'a%20b.png', '100%.png', 'a?b#c.png']) {
    assert.deepEqual(fileNames(addressOf(path, ORIGIN)), [path]);
  }
});

test('a text is read as it is served, or by the mark at its start', () => {
  const marked = Buffer.from('\ufeffcafé', 'utf16le');
  for (const it of [bytes('café'), bytes('\ufeffcafé'), Uint8Array.from(marked).buffer]) {
    assert.equal(textOf(it), 'café');
  }
  assert.equal(textOf(Uint8Array.from(marked.swap16()).buffer), 'café');
  assert.equal(textOf(new ArrayBuffer(0)), '');
});

test('a list of pictures keeps its sizes', () => {
  const picture = (address) => (address === 'gone.png' ? null : `data:${address},x`);
  assert.equal(
    withPictures('a.png 1x, b.png 2x,gone.png 3x', picture),
    'data:a.png,x 1x, data:b.png,x 2x',
  );
  assert.equal(withPictures('a.png, b.png 640w', picture), 'data:a.png,x, data:b.png,x 640w');
  assert.equal(withPictures(' a.png ', picture), 'data:a.png,x ');
  assert.equal(withPictures('gone.png 1x, gone.png', picture), null);
  assert.equal(withPictures('a.png,, b.png,', picture), 'data:a.png,x, data:b.png,x');
  assert.equal(withPictures('a,b.png 2x', picture), 'data:a,b.png,x 2x');
  assert.equal(withPictures('data:b,x 1x, a.png 2x', picture), 'data:b,x 1x, data:a.png,x 2x');
});

test('a stylesheet is closed where it ends', () => {
  for (const [css, whole] of [
    ['a { color: red }', 'a { color: red }'],
    ['a { color: red', 'a { color: red}'],
    ['@media print { a[b="}"] { c: d(e', '@media print { a[b="}"] { c: d(e)}}'],
    ['a { b: "c }', 'a { b: "c }"}'],
    ["a { b: 'c\\", "a { b: 'c\\\n'}"],
    ['a { b: "c\n} d { e: f', 'a { b: "c\n} d { e: f}'],
    ['a {} /* b { "', 'a {} /* b { "*/'],
    ['/*/', '/*/*/'],
    ['a { b: url(c"d', 'a { b: url(c"d)}'],
    ['a { b: url( "c', 'a { b: url( "c")}'],
    ['a { b: ( } ) }', 'a { b: ( } ) }'],
    // One more end than there are starts is no end of what is around it.
    ['a {} } b {}', 'a {} ! b {}'],
  ]) {
    assert.equal(closed(css), whole, css);
  }
});

/** What reads a style or an attribute, with how a text for it can begin. */
const READERS = [
  // This one closes the stylesheet, and then looks for what it names.
  [
    (text) =>
      filesOf([{ path: 'a.css', bytes: bytes(text) }], ORIGIN).imported('/a.css', '', ORIGIN, []),
    ['', '"', 'url(', 'image-set(', '@import "b.css" supports(', '@import url('],
  ],
  [
    (text) =>
      filesOf([{ path: 'a.css', bytes: bytes('') }], ORIGIN).imported('/a.css', text, ORIGIN, []),
    ['', 'supports(', 'layer('],
  ],
  [(text) => withPictures(text, () => null), ['', 'a']],
  [(text) => withNames(text, () => 'x'), ['', 'url(#a']],
  [(text) => namesBeside(text)(), ['', 'drawing']],
];

test('the time for a style or an attribute grows only with its length', () => {
  const over = [];
  for (const [reader, starts] of READERS) {
    for (const start of starts) {
      for (const part of [
        ...['\\', '"', "'", '\\"', '(', '[', '{', '}', ')', ',', ' ', '\n', '-', '1', '/*'],
        ...['url(', 'url(#', 'url(#a ', 'image-set(', '@import ', '@import "b"', 'drawing'],
      ]) {
        const text = `${start}${part.repeat(2 ** 19 / part.length)}x`;
        const began = performance.now();
        reader(text);
        const took = Math.round(performance.now() - began);
        // Each takes less than a second, and one that is not in step with the
        // length of the text takes a minute.
        if (took > 5000) over.push([String(reader), start, part, took]);
      }
    }
  }
  assert.deepEqual(over, []);
});

test('stylesheets that import each other end somewhere', () => {
  const files = Array.from({ length: 2000 }, (_, n) => ({
    path: `${n}.css`,
    bytes: bytes(`@import "${n + 1}.css"; a { top: ${n}px }`),
  }));
  const site = filesOf(files, ORIGIN);
  assert.match(site.imported('/1.css', '', ORIGIN, []), /top: 40px/);
  assert.equal(site.isWhole(), false);
});

test('a drawing gets names that the page does not have', () => {
  const next = namesBeside('<i id="drawing0"></i><i id="drawing2"></i>');
  assert.deepEqual([next(), next(), next()], ['drawing1', 'drawing3', 'drawing4']);
  assert.equal(
    withNames(`url(#a) url( "#b" ) url('#c')`, (hash) => (hash === '#c' ? null : `${hash[1]}1`)),
    `url(#a1) url(#b1) url('#c')`,
  );
});

test('the scripts have nothing that Safari 15.4 does not know', () => {
  const generators = Object.values(scripts).flatMap((source) =>
    [...source.matchAll(/function\*\s*(\w+)/g)].map(([, name]) => name),
  );
  // What gives an iterator, and its arguments.
  const iterator = String.raw`(?:(?<!\bObject)\.(?:values|keys|entries|matchAll)|\b(?:${generators.join('|')}))\((?:[^()]|\([^()]*\))*\)`;
  const newer = new RegExp(
    [
      String.raw`\(\?<[=!]`,
      String.raw`\(\?(?=[a-z-])[a-z]*-?[a-z]*:`,
      String.raw`\.(toSorted|toReversed|toSpliced|with|isWellFormed|toWellFormed|checkVisibility|setHTML\w*|toBase64|toHex)\(`,
      String.raw`\.(union|difference|intersection|symmetricDifference|isSubsetOf|isSupersetOf|isDisjointFrom)\(`,
      String.raw`\b(AbortSignal\.(timeout|any)|URL\.(canParse|parse)|Promise\.(withResolvers|try)|Array\.fromAsync|(Object|Map)\.groupBy|Iterator\.\w+)\b`,
      String.raw`\b(requestIdleCallback|scheduler\.|new CSSStyleSheet|showPopover|static \{)`,
      String.raw`/[dgimsuy]*v[dgimsuy]*[;,)]`,
      String.raw`\b(with|assert):?\s*\{\s*['"]?type`,
      String.raw`\.toArray\(`,
      String.raw`${iterator}\s*\.\w+\(`,
    ].join('|'),
  );
  for (const example of [
    ...['/(?<=a)b/', 'a.toSorted()', 'AbortSignal.timeout(1)', '/a/v;'],
    ...['map.values().map(f)', 'a.entries().toArray()', 'Iterator.from(a)', 'it.toArray()'],
    ...['a.keys()\n    .filter(f)', 'text.matchAll(f(a)).map(g)', 'elementsOf(page).some(f)'],
    ...['a.isSubsetOf(b)', 'a.isSupersetOf(b)', 'a.isDisjointFrom(b)', 'a.union(b)'],
    ...['a.intersection(b)', 'a.difference(b)', 'a.symmetricDifference(b)'],
    ...['/(?i:a)/', '/(?-i:a)/', '/(?i-s:a)/'],
    ...[
      'import a from "./a.json" with { type: "json" }',
      "import('./a', { with: { type: 'json' } })",
    ],
  ]) {
    assert.match(example, newer);
  }
  for (const known of [
    ...['Object.values(a).map(f)', 'Object.entries(f(a)).map(g)', '[...a.values()].map(f)'],
    ...['/(?:a)(?=b)(?!c)(?<d>e)/', 'for (const a of b.values()) f(a)'],
  ]) {
    assert.doesNotMatch(known, newer);
  }
  for (const [name, source] of Object.entries(scripts)) {
    assert.equal(newer.exec(source)?.[0], undefined, name);
  }
  // Safari has it from 16.4 on. The page asks before it opens a zip (`zip.js`).
  const unpacking = Object.keys(scripts).filter((name) =>
    /\bDecompressionStream\b/.test(scripts[name].replace(/^\s*(\/\/|\/?\*).*$/gm, '')),
  );
  assert.deepEqual(unpacking, ['unzip.js']);
});

test('a file is found in either form of an accent', () => {
  const files = [{ path: 'cafe\u0301.png', bytes: bytes('coffee') }];
  const { picture } = filesOf(files, ORIGIN);
  const found = 'data:image/png;base64,Y29mZmVl';
  for (const written of ['caf\u00e9.png', 'cafe\u0301.png', '/caf%C3%A9.png']) {
    assert.equal(picture(written, `${ORIGIN}/`), found, written);
  }
  assert.equal(picture('cafe.png', `${ORIGIN}/`), null);
});

test('changed pages come first, and the start page ahead of its like', () => {
  const files = ['a.html', 'b.HTM', 'index.html', 'style.css', 'z.html'].map((path) => ({ path }));
  assert.deepEqual(choices(files, { added: ['a.html', 'index.html'], changed: ['z.html'] }), [
    { label: 'Changed', paths: ['z.html'] },
    { label: 'New', paths: ['index.html', 'a.html'] },
    { label: 'As they are online', paths: ['b.HTM'] },
  ]);
  assert.deepEqual(choices([{ path: 'a.pdf' }], { added: ['a.pdf'], changed: [] }), []);
});

test('the policy is ahead of everything of the page', () => {
  const { html } = pageForFrame('a.html', [{ path: 'a.html', bytes: bytes('hello') }], ORIGIN);
  assert.match(
    html,
    /^<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">hello$/,
  );
});

test('a page that the frame would read otherwise is not shown', (t) => {
  const files = [{ path: 'a.html', bytes: bytes('<a href="https://a.example">a</a>') }];
  assert.ok(pageForFrame('a.html', files, ORIGIN).html);
  const read = DOMParser.prototype.parseFromString;
  t.mock.method(DOMParser.prototype, 'parseFromString', function (text, type) {
    const more = text.includes('Content-Security-Policy') ? '<a href="https://a.example">' : '';
    return read.call(this, text + more, type);
  });
  assert.equal(pageForFrame('a.html', files, ORIGIN).html, null);
});

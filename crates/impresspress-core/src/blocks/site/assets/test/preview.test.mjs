// What a new page takes of the site's files to be seen (`preview.js`), and which
// file an address means (`markup.js`). What a browser makes of the whole page,
// and that the frame loads nothing, is in the browser test.
import test from 'node:test';
import assert from 'node:assert/strict';
import { addressOf, choices, fileNames, pageForFrame, textOf, withPictures } from './load.mjs';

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
  assert.equal(withPictures('data:b,x 1x, a.png 2x', picture), 'data:b,x 1x, data:a.png,x 2x');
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

// What the scripts of the page put into their sentences (`words.js`).
import test from 'node:test';
import assert from 'node:assert/strict';
import { dateOf, describe, isolated } from './load.mjs';

test('a date does not move the words around it', () => {
  const date = dateOf('2026-12-30T14:05:00Z');
  assert.match(date, /^\u2068[^\u2068\u2069]*2026[^\u2068\u2069]*\u2069$/);
  const live = {
    published_at: '2026-12-30T14:05:00Z',
    files: [{ size: 1 }, { size: 1 }],
  };
  assert.equal(describe(live), `Online since ${date}: 2 files, 1 KB.`);
});

test('nor does the name of a file', () => {
  assert.equal(isolated('שלום.html'), '\u2068שלום.html\u2069');
  assert.equal(isolated('a\u2069\u202egpj.html'), '\u2068a\ufffd\ufffdgpj.html\u2069');
});

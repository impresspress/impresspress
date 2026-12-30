// The secrets that the owner's browser makes (`secrets.js`). Run with
// `node --test crates/impresspress-core/src/blocks/site/assets/test/*.test.mjs`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { fingerprint, make } from './load.mjs';

test('a key has the shape the server demands', () => {
  const made = new Set();
  const digits = new Set();
  for (let n = 0; n < 500; n += 1) {
    const key = make('site_');
    assert.match(key, /^site_[0-9a-hjkmnp-tv-z]{32}$/);
    made.add(key);
    for (const digit of key.slice(5)) digits.add(digit);
  }
  assert.equal(made.size, 500, 'no two are the same');
  assert.equal(digits.size, 32, 'every digit is used');
  assert.match(make('code_'), /^code_[0-9a-hjkmnp-tv-z]{32}$/);
});

test('a fingerprint is the SHA-256 in hex', async () => {
  assert.equal(
    await fingerprint('abc'),
    'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
  );
});

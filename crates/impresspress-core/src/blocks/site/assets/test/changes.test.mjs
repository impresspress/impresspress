// The files of a new version (`changes.js`): what names them, and the way to
// the site.
import test from 'node:test';
import assert from 'node:assert/strict';
import { listOf, sendMissing } from './load.mjs';

const bytes = (text) => new TextEncoder().encode(text).buffer;
const of = (count) =>
  listOf(Array.from({ length: count }, (_, n) => ({ path: `${n}.html`, bytes: bytes(`${n}`) })));
const missingOf = (files) => new Set(files.map((file) => file.sha256));

test('a file is named by its content', async () => {
  const content = bytes('abc');
  assert.deepEqual(await listOf([{ path: 'a b.txt', bytes: content }]), [
    {
      path: 'a b.txt',
      sha256: 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
      size: 3,
      bytes: content,
    },
  ]);
});

test('what is missing is sent once, three at a time', async () => {
  const files = await of(8);
  const twin = { ...files[7], path: 'twin.html' };
  const missing = missingOf(files.slice(1));
  const sent = [];
  let [atOnce, most, told] = [0, 0, 0];
  const put = async (file) => {
    sent.push(file.path);
    most = Math.max(most, (atOnce += 1));
    await new Promise((resolve) => setImmediate(resolve));
    atOnce -= 1;
    return 204;
  };
  assert.equal(await sendMissing([...files, twin], missing, put, () => (told += 1)), null);
  assert.deepEqual(
    sent,
    files.slice(1).map((file) => file.path),
  );
  assert.deepEqual([most, told, missing.size], [3, 7, 0]);
});

test('sent again, it goes on with what is missing', async () => {
  const files = await of(9);
  const missing = missingOf(files);
  let isBroken = true;
  const sent = [];
  const put = async (file) => {
    sent.push(file.path);
    return isBroken && file === files[4] ? 0 : 204;
  };
  const stopped = await sendMissing(files, missing, put, () => {});
  assert.deepEqual(stopped, { status: 0, file: files[4] });
  assert.ok(sent.length < files.length, 'the rest is not tried');
  assert.equal(missing.size, files.length - sent.length + 1);

  isBroken = false;
  const before = sent.length;
  assert.equal(await sendMissing(files, missing, put, () => {}), null);
  assert.equal(sent.length, before + files.length - before + 1);
});

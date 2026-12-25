// Run with: node --test crates/impresspress-core/src/blocks/dev/assets/test/dev_damaged_file.test.mjs
//
// A file whose stored content is damaged cannot be read. The answer names it
// and says what helps, to write it again or to delete it, and the editor is
// where a human does either. See `harness.mjs` for how the tail is loaded
// without adding a test hook to the shipped file.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { instantiate } from './harness.mjs';

const DAMAGED = { path: 'site/index.html', sha256: 'aa', size: 12, content: '', damaged: true };
const GOOD = { path: 'site/style.css', sha256: 'bb', content: 'h1 {}' };

/** What the page sent to `endpoint`, once per request. */
const sentTo = (fetchCalls, endpoint) =>
  fetchCalls.filter(([url]) => url === endpoint).map(([, init]) => JSON.parse(init.body));

/** An instance that answers a write and a delete, with the good file open. */
const withFiles = async () => {
  const instance = instantiate({
    workspace: [DAMAGED, GOOD],
    endpoint: (url, init) => {
      const { path } = JSON.parse(init.body);
      if (url === '/b/dev/api/files/write') {
        return { body: { path, sha256: 'cc', size: 3, generation: null, progress: [] } };
      }
      if (url === '/b/dev/api/files/delete') {
        return { body: { path, generation: null, progress: [] } };
      }
      return undefined;
    },
    confirm: () => true
  });
  await instance.handle.openFile(GOOD);
  assert.deepEqual(instance.alerts, []);
  return instance;
};

test('a damaged file opens empty, with the reason, and is written again from there', async () => {
  const { handle, elements, alerts, fetchCalls } = await withFiles();
  const box = elements.get('dev-editor-text');
  assert.equal(box.value, 'h1 {}');

  await handle.openFile(DAMAGED);
  assert.deepEqual(alerts, [
    'the stored content of site/index.html is damaged. Write the file again, or delete it.'
  ]);
  assert.equal(elements.get('dev-editor-title').textContent, 'site/index.html');
  // Nothing of the file that was open before, which Save would write here.
  assert.equal(box.value, '');
  assert.equal(box.disabled, false);
  assert.equal(elements.get('dev-save').disabled, false);

  box.value = 'new';
  await handle.save();
  assert.deepEqual(sentTo(fetchCalls, '/b/dev/api/files/write'), [
    { path: 'site/index.html', content: 'new', expected_sha256: 'aa' }
  ]);
});

test('and it can be deleted from there', async () => {
  const { handle, fetchCalls } = await withFiles();
  await handle.openFile(DAMAGED);
  await handle.remove();
  assert.deepEqual(sentTo(fetchCalls, '/b/dev/api/files/delete'), [
    { path: 'site/index.html', expected_sha256: 'aa' }
  ]);
});

test('any other refusal opens nothing, and says why', async () => {
  const { handle, elements, alerts } = await withFiles();
  await assert.rejects(
    () => handle.openFile({ path: 'site/gone.html', sha256: 'dd' }),
    /no file at site\/gone\.html/
  );
  assert.deepEqual(alerts, []);
  assert.equal(elements.get('dev-editor-title').textContent, 'site/style.css');
  assert.equal(elements.get('dev-editor-text').value, 'h1 {}');
});

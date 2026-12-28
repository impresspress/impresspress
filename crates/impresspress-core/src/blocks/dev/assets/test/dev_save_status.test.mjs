// Run with: node --test crates/impresspress-core/src/blocks/dev/assets/test/dev_save_status.test.mjs
//
// What the editor says beside Save, where whoever pressed it looks.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { instantiate } from './harness.mjs';

const FILE = { path: 'site/index.html', sha256: 'aa', content: 'old' };
const SAVED = { body: { path: FILE.path, sha256: 'bb', size: 3, generation: null, progress: [] } };

/** The page with the file open and typed in; `answer` is what a write gets. */
const typed = async (answer) => {
  const page = instantiate({
    workspace: [FILE],
    endpoint: (url) => (url === '/b/dev/api/files/write' ? answer() : undefined)
  });
  await page.handle.openFile(FILE);
  const [box, status] = ['dev-editor-text', 'dev-save-status'].map((id) => page.elements.get(id));
  const type = (value) => {
    box.value = value;
    box.listeners.input();
  };
  type('new');
  const said = () => [status.textContent, status.getAttribute('data-is-error')];
  return { ...page, type, said };
};

test('a save says so until the text changes again', async () => {
  const { handle, type, said, fetchCalls } = await typed(() => SAVED);
  const saved = handle.save();
  assert.deepEqual(said(), ['Saving…', 'false']);
  // A second click meanwhile sends nothing: it would be refused for its hash.
  await Promise.all([saved, handle.save()]);
  assert.equal(fetchCalls.filter(([url]) => url === '/b/dev/api/files/write').length, 1);
  assert.deepEqual(said(), ['Saved.', 'false']);
  type('newer');
  assert.deepEqual(said(), ['', 'false']);
  await handle.save();
  assert.deepEqual(said(), ['Saved.', 'false']);
  await handle.openFile(FILE);
  assert.deepEqual(said(), ['', 'false']);
});

test('what was typed during a save is not called saved', async () => {
  const { handle, type, said } = await typed(() => SAVED);
  const saved = handle.save();
  type('newer');
  await saved;
  assert.deepEqual(said(), ['Saved, without what you typed since.', 'false']);
});

test('a save that failed says why, without a dialog, and can be tried again', async () => {
  let answer;
  const { handle, type, said, alerts } = await typed(() => answer());
  for (const [given, why] of [
    [
      () => ({ status: 409, body: { path: FILE.path, current_sha256: 'cc', current_size: 1 } }),
      'it was changed elsewhere. Copy your text and open the file again.'
    ],
    [() => ({ status: 413, body: { error: 'x', message: 'the file is too large' } }), 'the file is too large'],
    [() => ({ status: 500, body: {} }), 'the answer was 500.']
  ]) {
    answer = given;
    await handle.save();
    assert.deepEqual(said(), [`site/index.html was not saved: ${why}`, 'true']);
  }
  answer = () => {
    throw new Error('Failed to fetch');
  };
  await assert.rejects(handle.save());
  assert.deepEqual(said(), ['site/index.html was not saved: Failed to fetch', 'true']);
  type('newer');
  assert.deepEqual(said(), ['', 'false']);
  answer = () => SAVED;
  await handle.save();
  assert.deepEqual(said(), ['Saved.', 'false']);
  assert.deepEqual(alerts, []);
});

test('Save without an open file says what to do', async () => {
  const { handle, elements } = instantiate();
  await handle.save();
  assert.equal(
    elements.get('dev-save-status').textContent,
    'Nothing was saved: no file is open. Choose one from the list.'
  );
});

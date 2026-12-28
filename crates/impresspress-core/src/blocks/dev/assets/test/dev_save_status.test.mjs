// Run with: node --test crates/impresspress-core/src/blocks/dev/assets/test/dev_save_status.test.mjs
//
// What the editor says beside Save, and that no typed text goes without a word.
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { instantiate } from './harness.mjs';

const A = { path: 'site/a.html', sha256: 'aa', content: 'old a' };
const B = { path: 'site/b.html', sha256: 'bb', content: 'old b' };
const hashOf = (content) => createHash('sha256').update(content).digest('hex');
const saved = ({ path, content = '' }) => ({
  body: { path, sha256: hashOf(content), size: 3, generation: null, progress: [] }
});
const conflict = (hash) => ({
  status: 409,
  body: { path: A.path, current_sha256: hash, current_size: hash && 1 }
});
const lost = () => {
  throw new Error('Failed to fetch');
};
/** Until what was clicked has started, and before it has an answer. */
const tick = async () => {
  await null;
  await null;
};

/** The page with A open and typed in; `answer` is what a write or a delete gets. */
const typed = async (answer = saved, confirm) => {
  const page = instantiate({
    workspace: [A, B],
    confirm,
    endpoint: (url, init) =>
      /files\/(write|delete)$/.test(url) ? page.answer(JSON.parse(init.body)) : undefined
  });
  page.answer = answer;
  const { handle, elements } = page;
  const [box, status] = ['dev-editor-text', 'dev-save-status'].map((id) => elements.get(id));
  page.box = box;
  page.type = (value) => {
    box.value = value;
    box.listeners.input();
  };
  page.said = () => [status.textContent, status.getAttribute('data-is-error')];
  page.sent = () =>
    page.fetchCalls
      .filter(([url]) => url === '/b/dev/api/files/write')
      .map(([, init]) => JSON.parse(init.body));
  await handle.openFile(A);
  page.type('new');
  return page;
};

test('a save says so until the text changes again', async () => {
  const { handle, type, said } = await typed();
  const done = handle.save();
  await tick();
  assert.deepEqual(said(), ['Saving…', 'false']);
  await done;
  assert.deepEqual(said(), ['Saved.', 'false']);
  type('newer');
  assert.deepEqual(said(), ['', 'false']);
});

test('a second save sends what was typed since, from the hash of the first', async () => {
  const { handle, type, said, sent } = await typed();
  const first = handle.save();
  await tick();
  type('newer');
  const second = handle.save();
  await first;
  await second;
  assert.deepEqual(
    sent().map(({ content, expected_sha256 }) => [content, expected_sha256]),
    [['new', 'aa'], ['newer', hashOf('new')]]
  );
  assert.deepEqual(said(), ['Saved.', 'false']);
});

test('what was typed during a save is not called saved', async () => {
  const { handle, type, said } = await typed();
  const done = handle.save();
  await tick();
  type('newer');
  await done;
  assert.deepEqual(said(), ['Saved, without what you typed since.', 'false']);
});

test('a save that failed says why until the next one, in the log too', async () => {
  const page = await typed();
  const { handle, type, said, alerts, elements } = page;
  for (const [answer, words] of [
    [conflict('cc'), 'Saving site/a.html failed: it was changed elsewhere. Copy your text and open the file again.'],
    [
      conflict(null),
      'Saving site/a.html failed: it was deleted elsewhere. Copy your text and make the file again with New file.'
    ],
    [{ status: 413, body: { error: 'x', message: 'too large' } }, 'Saving site/a.html failed: too large'],
    [{ status: 500, body: {} }, 'Saving site/a.html failed: the answer was 500.']
  ]) {
    page.answer = () => answer;
    const done = handle.save();
    await tick();
    type('typed on');
    await done;
    type('and on');
    assert.deepEqual(said(), [words, 'true']);
    assert.ok(elements.get('dev-log').textContent.includes(words));
  }
  page.answer = saved;
  await handle.save();
  assert.deepEqual(said(), ['Saved.', 'false']);
  assert.deepEqual(alerts, []);
});

test('a save whose answer was lost is not called failed, and the next one goes on from it', async () => {
  const page = await typed(lost);
  const { handle, type, said, sent } = page;
  await handle.save();
  assert.deepEqual(said(), [
    'It is not known whether site/a.html was saved (Failed to fetch). Press Save again.',
    'true'
  ]);
  // It was stored. More was typed since.
  type('newer');
  let stored = hashOf('new');
  page.answer = (request) => {
    if (request.expected_sha256 !== stored) return conflict(stored);
    stored = hashOf(request.content);
    return saved(request);
  };
  await handle.save();
  assert.deepEqual(said(), ['Saved.', 'false']);
  assert.equal(stored, hashOf('newer'));
  assert.equal(sent().length, 3);

  // Somebody going back to a text that was saved here before is another's change.
  stored = hashOf('new');
  await handle.save();
  assert.match(said()[0], /changed elsewhere/);
});

test('another file waits for the save, and asks when that failed', async () => {
  const asked = [];
  let answer = false;
  const page = await typed(() => conflict('cc'), ({ question }) => {
    asked.push(question);
    return answer;
  });
  const { handle, box, said, sent, elements } = page;
  const title = elements.get('dev-editor-title');
  const done = handle.save();
  await handle.openFile(B);
  await done;
  assert.deepEqual(asked, ['What you typed in site/a.html is not saved. Open site/b.html without it?']);
  assert.deepEqual([title.textContent, box.value, box.disabled], [A.path, 'new', false]);
  assert.equal(said()[1], 'true');

  answer = true;
  await handle.openFile(B);
  assert.deepEqual([title.textContent, box.value], [B.path, B.content]);
  // Still there: it is about the other file, and says so.
  assert.match(said()[0], /^Saving site\/a\.html failed/);
  await handle.openFile(A);
  assert.deepEqual(said(), ['', 'false']);

  // A save clicked while another file is on its way is not a save of that one.
  page.answer = saved;
  const before = sent().length;
  await Promise.all([handle.openFile(B), handle.save()]);
  assert.equal(title.textContent, B.path);
  assert.equal(sent().length, before);
});

test('nothing is typed without a file: the box and Save wait for one', async () => {
  const { handle, elements, box, said } = await typed(saved, () => true);
  const save = elements.get('dev-save');
  await handle.save();
  await handle.remove();
  assert.deepEqual([box.value, box.disabled, save.disabled], ['', true, true]);
  assert.deepEqual(said(), ['', 'false']);
  await handle.openFile(B);
  assert.deepEqual([box.disabled, save.disabled], [false, false]);
});

test('a file opened after Delete was clicked stays open', async () => {
  const { handle, elements, box } = await typed(saved, () => true);
  await handle.save();
  const opened = handle.openFile(B);
  await handle.remove();
  await opened;
  assert.deepEqual([elements.get('dev-editor-title').textContent, box.value], [B.path, B.content]);
});

test('leaving the page asks only when something is not saved', async () => {
  const { handle, fireWindow } = await typed();
  const asks = () => {
    let prevented = false;
    fireWindow('beforeunload', { preventDefault: () => (prevented = true) });
    return prevented;
  };
  assert.equal(asks(), true);
  await handle.save();
  assert.equal(asks(), false);
});
